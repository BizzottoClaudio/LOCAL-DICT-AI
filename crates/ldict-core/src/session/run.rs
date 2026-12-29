//! One accepted session, from `OpenAudio` to `Release`.

use std::mem;
use std::ops::ControlFlow;
use std::path::PathBuf;
use std::time::Duration;

use ldict_proto::{CloseReason, DeviceInfo, ErrorKind, ListenEvent, SAMPLE_RATE_HZ, StopReason};

use super::{ActiveSession, ClientId, Effect, Listen, LoadId, RunId, SegmentId, end, error};

/// Whether the session goes on, or why it is over.
type Flow = ControlFlow<StopReason>;

#[derive(Debug)]
pub(super) struct Run {
    pub(super) id: RunId,
    pub(super) client: ClientId,
    pub(super) info: ActiveSession,
    pub(super) model: RunModel,
    pub(super) model_path: PathBuf,
    // In samples.
    max_duration: u64,
    no_speech_timeout: Option<u64>,
    silence_timeout: Option<u64>,
    pub(super) phase: Phase,
    /// `Ready` was sent.
    pub(super) ready: bool,
    /// Number of the last closed segment.
    last_closed: Option<u64>,
    /// Closed segments without a text yet. Their `Decode` has been requested
    /// if and only if the model is loaded.
    pub(super) undecoded: Vec<ClosedSegment>,
    /// The emitted segments, joined.
    pub(super) text: String,
    /// Where the speech of the last emitted segment ends, in samples. `None`
    /// until there is one.
    speech_end: Option<u64>,
}

/// The model of a session. If it is lost, the session is over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RunModel {
    Loading(LoadId),
    Loaded(LoadId),
}

#[derive(Debug)]
pub(super) enum Phase {
    Listening {
        captured_samples: u64,
        /// A segment is open.
        speaking: bool,
    },
    Draining {
        /// Why the session is ending, unless something replaces it.
        reason: StopReason,
        /// Whether more segments can still come.
        capture_closed: bool,
    },
}

#[derive(Debug)]
pub(super) struct ClosedSegment {
    pub(super) id: SegmentId,
    pub(super) close_reason: CloseReason,
    pub(super) gap_ms: u64,
    /// In samples.
    pub(super) speech_end: u64,
}

impl Run {
    pub(super) fn new(
        id: RunId,
        listen: Listen,
        model: RunModel,
        default_max_duration: Duration,
    ) -> Self {
        Self {
            id,
            client: listen.client,
            info: ActiveSession {
                session_id: listen.session_id,
                client_pid: listen.client_pid,
                started_at: listen.started_at,
            },
            model,
            model_path: listen.model,
            max_duration: samples(listen.max_duration.unwrap_or(default_max_duration)),
            no_speech_timeout: listen.no_speech_timeout.map(samples),
            silence_timeout: listen.silence_timeout.map(samples),
            phase: Phase::Listening {
                captured_samples: 0,
                speaking: false,
            },
            ready: false,
            last_closed: None,
            undecoded: Vec::new(),
            text: String::new(),
            speech_end: None,
        }
    }

    /// Stops the capture and starts draining, unless it is draining already.
    pub(super) fn stop(&mut self, reason: StopReason, fx: &mut Vec<Effect>) {
        if let Phase::Listening { .. } = self.phase {
            self.phase = Phase::Draining {
                reason,
                capture_closed: false,
            };
            fx.push(Effect::StopCapture { run: self.id });
        }
    }

    /// Produces the last effects. Returns the model and its file.
    pub(super) fn end(&mut self, reason: StopReason, fx: &mut Vec<Effect>) -> (RunModel, PathBuf) {
        let mut text = mem::take(&mut self.text);
        if let StopReason::Error {
            error_kind: ErrorKind::Cancelled,
            ..
        } = reason
        {
            text.clear();
        }
        fx.push(end(self.client, text, reason));
        fx.push(Effect::Release { run: self.id });
        (self.model, mem::take(&mut self.model_path))
    }

    pub(super) fn audio_started(&mut self, device: DeviceInfo, fx: &mut Vec<Effect>) {
        if !mem::replace(&mut self.ready, true) {
            let session_id = self.info.session_id.clone();
            self.send(ListenEvent::Ready { session_id, device }, fx);
        }
    }

    pub(super) fn audio_open_failed(&mut self, error_kind: ErrorKind, message: String) -> Flow {
        match self.phase {
            Phase::Listening { .. } => Flow::Break(error(error_kind, message)),
            Phase::Draining { .. } => self.audio_closed(message),
        }
    }

    /// No more segments will come. `message` explains why, in case nobody
    /// asked for it.
    pub(super) fn audio_closed(&mut self, message: String) -> Flow {
        match &mut self.phase {
            Phase::Listening { .. } => {
                self.phase = Phase::Draining {
                    reason: error(ErrorKind::AudioFault, message),
                    capture_closed: true,
                };
            }
            Phase::Draining { capture_closed, .. } => *capture_closed = true,
        }
        self.settle()
    }

    pub(super) fn audio_advanced(&mut self, samples: u64, fx: &mut Vec<Effect>) -> Flow {
        if let Phase::Listening {
            captured_samples, ..
        } = &mut self.phase
        {
            let captured = samples.max(*captured_samples);
            *captured_samples = captured;
            self.settle()?;
            if captured >= self.max_duration {
                self.stop(StopReason::Timeout, fx);
            }
        }
        Flow::Continue(())
    }

    pub(super) fn segment_opened(&mut self) {
        if let Phase::Listening { speaking, .. } = &mut self.phase {
            *speaking = true;
        }
    }

    pub(super) fn segment_closed(&mut self, segment: ClosedSegment, fx: &mut Vec<Effect>) {
        if self.last_closed >= Some(segment.id.0) {
            return;
        }
        self.last_closed = Some(segment.id.0);
        if let Phase::Listening { speaking, .. } = &mut self.phase {
            *speaking = false;
        }
        if let RunModel::Loaded(_) = self.model {
            fx.push(self.decode(&segment));
        }
        self.undecoded.push(segment);
    }

    pub(super) fn model_loaded(&mut self, load: LoadId, fx: &mut Vec<Effect>) {
        if self.model == RunModel::Loading(load) {
            self.model = RunModel::Loaded(load);
            self.send(ListenEvent::ModelReady, fx);
            fx.extend(self.undecoded.iter().map(|segment| self.decode(segment)));
        }
    }

    /// Position in `undecoded` of a segment whose `Decode` was requested.
    fn decoding(&self, id: SegmentId) -> Option<usize> {
        match self.model {
            RunModel::Loading(_) => None,
            RunModel::Loaded(_) => self.undecoded.iter().position(|segment| segment.id == id),
        }
    }

    pub(super) fn segment_decoded(
        &mut self,
        id: SegmentId,
        text: &str,
        keyword: Option<String>,
        fx: &mut Vec<Effect>,
    ) -> Flow {
        let Some(index) = self.decoding(id) else {
            return Flow::Continue(());
        };
        let segment = self.undecoded.remove(index);
        if !text.is_empty() {
            if !self.text.is_empty() {
                self.text.push(' ');
            }
            self.text.push_str(text);
            self.speech_end = Some(segment.speech_end);
            let event = ListenEvent::Segment {
                text: text.into(),
                close_reason: segment.close_reason,
                gap_ms: segment.gap_ms,
            };
            self.send(event, fx);
        }
        match keyword {
            Some(keyword) => Flow::Break(StopReason::Keyword { keyword }),
            None => self.settle(),
        }
    }

    /// Ends the session if it was only waiting for what has just arrived: the
    /// last segment while draining, the lack of more speech while listening.
    fn settle(&self) -> Flow {
        if !self.undecoded.is_empty() {
            return Flow::Continue(());
        }
        match &self.phase {
            Phase::Listening {
                captured_samples,
                speaking: false,
            } => self
                .expired(*captured_samples)
                .map_or(Flow::Continue(()), Flow::Break),
            Phase::Draining {
                reason,
                capture_closed: true,
            } => Flow::Break(match reason {
                // Another timeout may have expired before, and be waiting for
                // a text.
                StopReason::Timeout => self
                    .expired(self.max_duration)
                    .unwrap_or(StopReason::Timeout),
                reason => reason.clone(),
            }),
            _ => Flow::Continue(()),
        }
    }

    /// The timeout, other than the maximum duration and not later than it, that
    /// has expired after this much audio if no more speech is found in it.
    fn expired(&self, captured: u64) -> Option<StopReason> {
        let (start, timeout, reason) = match self.speech_end {
            None => (0, self.no_speech_timeout, StopReason::NoSpeech),
            Some(end) => (end, self.silence_timeout, StopReason::Silence),
        };
        let deadline = start.saturating_add(timeout?);
        (deadline <= captured.min(self.max_duration)).then_some(reason)
    }

    fn decode(&self, segment: &ClosedSegment) -> Effect {
        Effect::Decode {
            run: self.id,
            segment: segment.id,
            close_reason: segment.close_reason,
        }
    }

    fn send(&self, event: ListenEvent, fx: &mut Vec<Effect>) {
        fx.push(Effect::Send {
            client: self.client,
            event,
        });
    }
}

/// The least number of samples that lasts as long as `duration`.
fn samples(duration: Duration) -> u64 {
    (duration.as_nanos() * u128::from(SAMPLE_RATE_HZ))
        .div_ceil(Duration::from_secs(1).as_nanos())
        .try_into()
        .unwrap_or(u64::MAX)
}
