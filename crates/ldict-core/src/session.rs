//! The state machine of the daemon: `input -> new state + effects`.
//!
//! [`Machine`] is the single owner of two facts: which session is in progress
//! and what the state of the model is. Everything that happens is an
//! [`Input`]; everything the daemon must do is an [`Effect`]. Whoever drives
//! the machine feeds it one input at a time, from one thread, and executes
//! the effects in order, without waiting for their completion: the outcome of
//! an effect comes back as another input.
//!
//! # Life of a session
//!
//! ```text
//!                 Listen
//!   idle ───────────────────────> listening ── stop, max duration, audio fault
//!    ^                               │                    │
//!    │   cancel, client gone,        │                    v
//!    │   keyword, no speech, silence,│                draining: capture closed,
//!    │   open/load/decode failure    │                segments still to decode
//!    │                               │                    │
//!    └────────── End, Release <──────┴────────────────────┘
//! ```
//!
//! - `Listen` while a session exists, draining included, is refused with
//!   [`ErrorKind::Busy`]; after `Shutdown`, with
//!   [`ErrorKind::DaemonUnreachable`].
//! - Capture and model load start together; `Decode` effects are held back
//!   until the model is loaded.
//! - The first cause of a stop is the reported one, with two exceptions. A
//!   keyword found while draining replaces it, because the dictation was
//!   already complete. A failure of the model while draining, to load or to
//!   decode, replaces it too, and ends the session at once.
//! - `Cancel`, `ClientGone` and `Shutdown` end the session at once, in any
//!   phase, without waiting for the engine. `ClientGone` counts as a
//!   cancellation: its `End` is still produced, for a recipient that is gone.
//! - A keyword ends the session at its segment: later segments are dropped.
//! - The text of `End` is the emitted segments joined by one space; it is
//!   empty for a cancelled session.
//! - After a decode failure the model is considered unusable: it is unloaded,
//!   and the session that uses it, if any, ends at once.
//!
//! # Session time
//!
//! Session timeouts are measured in captured samples, reported by
//! [`Input::AudioAdvanced`], never by a clock.
//!
//! Only a segment with text is speech: anything else is noise. Until there is
//! one the no-speech timeout counts, from the start of the capture; from then
//! on the silence timeout does, from the end of the last speech, however much
//! noise follows. So at most one of the two is running.
//!
//! When it expires while a segment is open or waiting to be decoded, the
//! decision waits for that text, which can be more speech or the keyword. For
//! this reason a silence timeout shorter than the pause that closes a segment
//! lasts as long as the pause. If the maximum duration is reached meanwhile,
//! the session drains and the reason is the timeout that had expired, if the
//! text confirms it, the maximum duration otherwise. A stop or an audio fault
//! that comes meanwhile is reported as such.
//!
//! If the maximum duration is reached in the same block of audio as one of the
//! other two, the earlier one counts, and the other one if they are equal.
//!
//! # Late inputs
//!
//! Effects are executed elsewhere, so their outcome can arrive when nobody
//! needs it any more. Runs, loads and idle timers are numbered: an input that
//! names one that is not current is ignored. So is the outcome of a segment
//! that is not being decoded, and the closing of one already closed.
//!
//! `DecodeFailed` is different, because it speaks of the model more than of the
//! segment: it counts as long as the model it names is in memory, even if the
//! session of the segment is over and even if another one is in progress. For
//! this reason a decode that was cancelled must not be reported as failed.
//!
//! An `AudioOpenFailed` while draining counts as `AudioClosed`. An
//! `AudioClosed` that nobody asked for counts as `AudioFailed`.
//!
//! # Removal of a model
//!
//! The machine knows which file is in use, so it decides whether it can be
//! deleted: not if it is the model of the session, whatever its phase. The
//! model that a session left behind is unloaded first; if it is still loading,
//! the load goes on for nobody and the model is dropped as soon as it is over.
//!
//! # Invariants
//!
//! For any sequence of inputs:
//!
//! - at most one session exists;
//! - capture is open only while a session exists;
//! - every `Listen` gets exactly one `End`, and nothing after it;
//! - every run that got `OpenAudio` gets exactly one `Release`, as its last
//!   effect;
//! - `UnloadModel` is never requested while a session exists;
//! - `RemoveModel` is never requested for the model of the session, nor before
//!   `UnloadModel` for one that is in memory or being loaded;
//! - `Decode` is never requested without a loaded model.

mod run;

#[cfg(test)]
mod properties;
#[cfg(test)]
mod tests;

use std::mem;
use std::ops::ControlFlow;
use std::path::PathBuf;
use std::time::Duration;

use ldict_proto::{
    CloseReason, DeviceInfo, End, ErrorKind, ListenEvent, ModelState, SessionId, StopReason,
};

use run::{ClosedSegment, Run, RunModel};

/// A connection to a client, numbered by the daemon and never reused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ClientId(pub u64);

/// An accepted session, numbered by the machine. Unlike [`SessionId`], which
/// the callers choose, it is never reused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RunId(pub u64);

/// A segment within its run, numbered by the daemon from 0 in closing order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SegmentId(pub u64);

/// A request to load a model, numbered by the machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LoadId(pub u64);

/// An arming of the idle timer, numbered by the machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct IdleId(pub u64);

/// Settings of the machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionConfig {
    /// Maximum duration of the sessions that do not ask for one.
    pub default_max_duration: Duration,
    /// How long an unused model stays in memory. `None` or zero keep it
    /// forever.
    pub idle_unload_after: Option<Duration>,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            default_max_duration: Duration::from_secs(5 * 60),
            idle_unload_after: Some(Duration::from_secs(60 * 60)),
        }
    }
}

/// A `listen` whose arguments have already been validated: keywords compiled,
/// model resolved to a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listen {
    /// Who receives the events.
    pub client: ClientId,
    /// PID of the client, for `status`.
    pub client_pid: u32,
    /// Id chosen by the caller, matched by `stop` and `cancel`.
    pub session_id: SessionId,
    /// Current time of the daemon's clock, for the age shown by `status`.
    pub started_at: Duration,
    /// GGUF file to use.
    pub model: PathBuf,
    /// Overrides [`SessionConfig::default_max_duration`].
    pub max_duration: Option<Duration>,
    /// `None` disables the check.
    pub no_speech_timeout: Option<Duration>,
    /// How long the silence after some speech can last. `None` disables the
    /// check.
    pub silence_timeout: Option<Duration>,
}

/// Something that happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    /// A client asks for a session.
    Listen(Listen),
    /// A client asks to end the session and return the text.
    Stop {
        /// Who gets the [`Effect::Reply`].
        client: ClientId,
        /// Only this session, or whichever is in progress.
        session_id: Option<SessionId>,
    },
    /// A client asks to end the session and discard the text.
    Cancel {
        /// Who gets the [`Effect::Reply`].
        client: ClientId,
        /// Only this session, or whichever is in progress.
        session_id: Option<SessionId>,
    },
    /// A client asks to delete the file of a model.
    RemoveModel {
        /// Who gets the refusal, if any.
        client: ClientId,
        /// The file, written as in [`Listen::model`].
        model: PathBuf,
    },
    /// A client disconnected or stopped reading. Cancels its session, if any.
    ClientGone {
        /// The connection that is gone.
        client: ClientId,
    },

    /// The first block of audio arrived.
    AudioStarted {
        /// Run it belongs to.
        run: RunId,
        /// Device in use.
        device: DeviceInfo,
    },
    /// The microphone could not be opened.
    AudioOpenFailed {
        /// Run it belongs to.
        run: RunId,
        /// One of the `Mic*` kinds.
        error_kind: ErrorKind,
        /// Explanation for a person.
        message: String,
    },
    /// More audio was captured. Sent after the segment inputs produced by the
    /// same audio, so that speech is known before the timeouts are evaluated.
    AudioAdvanced {
        /// Run it belongs to.
        run: RunId,
        /// Samples captured since the start of the run.
        captured_samples: u64,
    },
    /// The segmenter opened a segment.
    SegmentOpened {
        /// Run it belongs to.
        run: RunId,
    },
    /// The segmenter closed a segment, whose audio is ready to be decoded.
    SegmentClosed {
        /// Run it belongs to.
        run: RunId,
        /// Its number.
        segment: SegmentId,
        /// Why it was closed.
        close_reason: CloseReason,
        /// Silence before it, copied into the event.
        gap_ms: u64,
        /// Where its speech ends, in samples captured since the start of the
        /// run.
        speech_end: u64,
    },
    /// Capture ended after [`Effect::StopCapture`]: no more audio will be
    /// used, although the device may still be closing. Sent after the last
    /// `SegmentClosed`.
    AudioClosed {
        /// Run it belongs to.
        run: RunId,
    },
    /// Capture broke. Like `AudioClosed`, it follows the last
    /// `SegmentClosed`: the audio captured before the fault is not lost. While
    /// already draining it counts as `AudioClosed`.
    AudioFailed {
        /// Run it belongs to.
        run: RunId,
        /// Explanation for a person.
        message: String,
    },

    /// A segment was transcribed and examined by the keyword matcher.
    SegmentDecoded {
        /// Run it belongs to.
        run: RunId,
        /// Its number.
        segment: SegmentId,
        /// Text to emit; may be empty.
        text: String,
        /// The stop keyword found at its end.
        keyword: Option<String>,
    },
    /// The engine failed on a segment, or panicked: the model is unusable.
    ///
    /// Must be sent even if the run is over, but never for a decode that was
    /// cancelled (`TranscribeError::Cancelled` in `ldict-engine`), which says
    /// nothing about the model and has no answer.
    DecodeFailed {
        /// The load of the model that failed. Decides whether this input
        /// counts; the run and the segment only tell where it happened.
        load: LoadId,
        /// Run it belongs to.
        run: RunId,
        /// Its number.
        segment: SegmentId,
        /// Explanation for a person.
        message: String,
    },

    /// A load completed.
    ModelLoaded {
        /// The request it answers.
        load: LoadId,
    },
    /// A load failed; no model is in memory.
    ModelLoadFailed {
        /// The request it answers.
        load: LoadId,
        /// Explanation for a person; names the model.
        message: String,
    },
    /// The idle timer expired.
    IdleElapsed {
        /// The arming it answers.
        idle: IdleId,
    },

    /// The daemon is shutting down. Ends the session with
    /// [`ErrorKind::Internal`] and its partial text. Later `Listen` inputs are
    /// refused with [`ErrorKind::DaemonUnreachable`]: for them nothing was
    /// started, and the caller can try again.
    Shutdown,
}

/// Something to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Send an event to the client of a `listen`. After [`ListenEvent::End`]
    /// the connection is closed.
    Send {
        /// The recipient. It may be gone already.
        client: ClientId,
        /// The event.
        event: ListenEvent,
    },
    /// Answer a `stop` or a `cancel`, or refuse the removal of a model.
    Reply {
        /// The recipient. It may be gone already.
        client: ClientId,
        /// `Err` carries [`ErrorKind::NoSession`]; for a removal,
        /// [`ErrorKind::Busy`] or [`ErrorKind::DaemonUnreachable`].
        result: Result<(), ErrorKind>,
    },

    /// Open the microphone and start a new segmentation. Answered by
    /// `AudioStarted` or `AudioOpenFailed`.
    OpenAudio {
        /// The new run.
        run: RunId,
    },
    /// End the capture, close the open segment and report `AudioClosed`; only
    /// then close the microphone, because that may block. The next `OpenAudio`
    /// waits for it.
    StopCapture {
        /// The current run.
        run: RunId,
    },
    /// The run is over: close the microphone if it is still open, cancel the
    /// decodes in progress or queued, free all its audio.
    Release {
        /// The run that ended.
        run: RunId,
    },

    /// Transcribe a segment and apply the keyword matcher. Requested in
    /// segment order. Answered by `SegmentDecoded` or `DecodeFailed`, or by
    /// nothing if `Release` cancelled it.
    Decode {
        /// The current run.
        run: RunId,
        /// The segment.
        segment: SegmentId,
        /// Why it was closed, for the matcher.
        close_reason: CloseReason,
    },

    /// Load a model, dropping the one in memory first. Loads are executed one
    /// at a time, in order. Answered by `ModelLoaded` or `ModelLoadFailed`.
    LoadModel {
        /// Identifies the answer.
        load: LoadId,
        /// GGUF file.
        model: PathBuf,
    },
    /// Drop the model in memory, or the one being loaded as soon as its load is
    /// over.
    UnloadModel,
    /// Delete the file of a model and answer the client. To be executed after
    /// the loads and unloads requested before it, and before the later ones.
    RemoveModel {
        /// Who gets the answer.
        client: ClientId,
        /// The file.
        model: PathBuf,
    },
    /// Report `IdleElapsed` after this time, replacing the previous timer.
    /// Requested whenever a loaded model becomes unused.
    ArmIdleTimer {
        /// Identifies the answer.
        idle: IdleId,
        /// The delay.
        after: Duration,
    },
}

/// The current state, as shown by `status`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    /// The session in progress, draining included.
    pub session: Option<ActiveSession>,
    /// State of the model.
    pub model: ModelState,
}

/// The session in progress.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveSession {
    /// From [`Listen::session_id`].
    pub session_id: SessionId,
    /// From [`Listen::client_pid`].
    pub client_pid: u32,
    /// From [`Listen::started_at`].
    pub started_at: Duration,
}

/// The state machine. See the [module documentation](self).
#[derive(Debug)]
pub struct Machine {
    default_max_duration: Duration,
    state: State,
    idle_timer: IdleTimer,
    next_run: u64,
    next_load: u64,
}

/// The session and the model are one state, so that a session without a model
/// on its way, or an idle timer during a session, cannot be represented.
#[derive(Debug)]
enum State {
    Idle(RestingModel),
    Active(Box<Run>),
    /// Final: no session will ever start again.
    ShuttingDown(RestingModel),
}

/// The model while no session exists.
#[derive(Debug, Default)]
enum RestingModel {
    #[default]
    Unloaded,
    /// Requested by a session that ended before the answer.
    Loading { load: LoadId, path: PathBuf },
    Loaded {
        load: LoadId,
        path: PathBuf,
        /// The timer that will unload it. `None` if it stays forever.
        timer: Option<IdleId>,
    },
}

impl RestingModel {
    fn path(&self) -> Option<&PathBuf> {
        match self {
            Self::Unloaded => None,
            Self::Loading { path, .. } | Self::Loaded { path, .. } => Some(path),
        }
    }
}

/// Numbers the idle timers.
#[derive(Debug)]
struct IdleTimer {
    after: Option<Duration>,
    next: u64,
}

impl IdleTimer {
    fn arm(&mut self, effects: &mut Vec<Effect>) -> Option<IdleId> {
        let after = self.after?;
        let idle = IdleId(take_number(&mut self.next));
        effects.push(Effect::ArmIdleTimer { idle, after });
        Some(idle)
    }
}

impl Machine {
    /// No session, no model.
    pub fn new(config: SessionConfig) -> Self {
        Self {
            default_max_duration: config.default_max_duration,
            state: State::Idle(RestingModel::Unloaded),
            idle_timer: IdleTimer {
                after: config.idle_unload_after.filter(|after| !after.is_zero()),
                next: 0,
            },
            next_run: 0,
            next_load: 0,
        }
    }

    /// Applies an input and returns the effects to execute, in order.
    pub fn handle(&mut self, input: Input) -> Vec<Effect> {
        let mut effects = Vec::new();
        let fx = &mut effects;
        match input {
            Input::Listen(listen) => self.listen(listen, fx),
            Input::Stop { client, session_id } => {
                let run = self.selected(session_id.as_ref());
                fx.push(reply(client, run.is_some()));
                if let Some(run) = run {
                    run.stop(StopReason::Stop, fx);
                }
            }
            Input::Cancel { client, session_id } => {
                let found = self.selected(session_id.as_ref()).is_some();
                fx.push(reply(client, found));
                if found {
                    self.finish(cancelled("cancelled on request"), fx);
                }
            }
            Input::ClientGone { client } => {
                if matches!(&self.state, State::Active(run) if run.client == client) {
                    self.finish(cancelled("the client disconnected"), fx);
                }
            }

            Input::RemoveModel { client, model } => self.remove_model(client, model, fx),

            Input::AudioStarted { run, device } => {
                if let Some(run) = self.current(run) {
                    run.audio_started(device, fx);
                }
            }
            Input::AudioOpenFailed {
                run,
                error_kind,
                message,
            } => self.advance(run, fx, |run, _| run.audio_open_failed(error_kind, message)),
            Input::AudioAdvanced {
                run,
                captured_samples,
            } => self.advance(run, fx, |run, fx| run.audio_advanced(captured_samples, fx)),
            Input::SegmentOpened { run } => {
                if let Some(run) = self.current(run) {
                    run.segment_opened();
                }
            }
            Input::SegmentClosed {
                run,
                segment,
                close_reason,
                gap_ms,
                speech_end,
            } => {
                if let Some(run) = self.current(run) {
                    let segment = ClosedSegment {
                        id: segment,
                        close_reason,
                        gap_ms,
                        speech_end,
                    };
                    run.segment_closed(segment, fx);
                }
            }
            Input::AudioClosed { run } => self.advance(run, fx, |run, _| {
                run.audio_closed("the capture ended by itself".into())
            }),
            Input::AudioFailed { run, message } => {
                self.advance(run, fx, |run, _| run.audio_closed(message));
            }

            Input::SegmentDecoded {
                run,
                segment,
                text,
                keyword,
            } => self.advance(run, fx, |run, fx| {
                run.segment_decoded(segment, &text, keyword, fx)
            }),
            Input::DecodeFailed { load, message, .. } => self.decode_failed(load, message, fx),

            Input::ModelLoaded { load } => self.model_loaded(load, fx),
            Input::ModelLoadFailed { load, message } => self.model_load_failed(load, message, fx),
            Input::IdleElapsed { idle } => {
                if let State::Idle(model) | State::ShuttingDown(model) = &mut self.state
                    && matches!(model, RestingModel::Loaded { timer, .. } if *timer == Some(idle))
                {
                    *model = RestingModel::Unloaded;
                    fx.push(Effect::UnloadModel);
                }
            }

            Input::Shutdown => {
                self.finish(shutting_down(ErrorKind::Internal), fx);
                if let State::Idle(model) = &mut self.state {
                    self.state = State::ShuttingDown(mem::take(model));
                }
            }
        }
        effects
    }

    /// Whether `Shutdown` arrived: nothing new can start.
    pub fn is_shutting_down(&self) -> bool {
        matches!(self.state, State::ShuttingDown(_))
    }

    /// The current state.
    pub fn snapshot(&self) -> Snapshot {
        let (session, model) = match &self.state {
            State::Active(run) => (
                Some(run.info.clone()),
                match run.model {
                    RunModel::Loading(_) => ModelState::Loading,
                    RunModel::Loaded(_) => ModelState::Loaded,
                },
            ),
            State::Idle(model) | State::ShuttingDown(model) => (
                None,
                match model {
                    RestingModel::Unloaded => ModelState::Unloaded,
                    RestingModel::Loading { .. } => ModelState::Loading,
                    RestingModel::Loaded { .. } => ModelState::Loaded,
                },
            ),
        };
        Snapshot { session, model }
    }

    fn listen(&mut self, listen: Listen, fx: &mut Vec<Effect>) {
        let refusal = match &mut self.state {
            State::Idle(model) => {
                let model = mem::take(model);
                self.start(listen, model, fx);
                return;
            }
            State::Active(_) => error(ErrorKind::Busy, "another session is in progress".into()),
            State::ShuttingDown(_) => shutting_down(ErrorKind::DaemonUnreachable),
        };
        fx.push(end(listen.client, String::new(), refusal));
    }

    fn start(&mut self, listen: Listen, model: RestingModel, fx: &mut Vec<Effect>) {
        let id = RunId(take_number(&mut self.next_run));
        fx.push(Effect::OpenAudio { run: id });
        let model = match model {
            RestingModel::Loaded { load, path, .. } if path == listen.model => {
                fx.push(Effect::Send {
                    client: listen.client,
                    event: ListenEvent::ModelReady,
                });
                RunModel::Loaded(load)
            }
            RestingModel::Loading { load, path } if path == listen.model => RunModel::Loading(load),
            _ => {
                let load = LoadId(take_number(&mut self.next_load));
                fx.push(Effect::LoadModel {
                    load,
                    model: listen.model.clone(),
                });
                RunModel::Loading(load)
            }
        };
        let run = Run::new(id, listen, model, self.default_max_duration);
        self.state = State::Active(Box::new(run));
    }

    fn remove_model(&mut self, client: ClientId, path: PathBuf, fx: &mut Vec<Effect>) {
        let refusal = match &mut self.state {
            State::Active(run) if run.model_path == path => Some(ErrorKind::Busy),
            State::ShuttingDown(_) => Some(ErrorKind::DaemonUnreachable),
            State::Idle(model) if model.path() == Some(&path) => {
                *model = RestingModel::Unloaded;
                fx.push(Effect::UnloadModel);
                None
            }
            State::Active(_) | State::Idle(_) => None,
        };
        fx.push(match refusal {
            Some(error_kind) => Effect::Reply {
                client,
                result: Err(error_kind),
            },
            None => Effect::RemoveModel {
                client,
                model: path,
            },
        });
    }

    fn model_loaded(&mut self, loaded: LoadId, fx: &mut Vec<Effect>) {
        match &mut self.state {
            State::Active(run) => run.model_loaded(loaded, fx),
            State::Idle(model) | State::ShuttingDown(model) => {
                if let RestingModel::Loading { load, path } = model
                    && *load == loaded
                {
                    *model = RestingModel::Loaded {
                        load: loaded,
                        path: mem::take(path),
                        timer: self.idle_timer.arm(fx),
                    };
                }
            }
        }
    }

    fn model_load_failed(&mut self, failed: LoadId, message: String, fx: &mut Vec<Effect>) {
        match &mut self.state {
            State::Active(run) => {
                if run.model == RunModel::Loading(failed) {
                    self.end_run(error(ErrorKind::ModelUnavailable, message), fx);
                }
            }
            State::Idle(model) | State::ShuttingDown(model) => {
                if matches!(model, RestingModel::Loading { load, .. } if *load == failed) {
                    *model = RestingModel::Unloaded;
                }
            }
        }
    }

    fn decode_failed(&mut self, failed: LoadId, message: String, fx: &mut Vec<Effect>) {
        match &mut self.state {
            State::Active(run) => {
                if run.model == RunModel::Loaded(failed) {
                    self.end_run(error(ErrorKind::Engine, message), fx);
                    fx.push(Effect::UnloadModel);
                }
            }
            State::Idle(model) | State::ShuttingDown(model) => {
                if matches!(model, RestingModel::Loaded { load, .. } if *load == failed) {
                    *model = RestingModel::Unloaded;
                    fx.push(Effect::UnloadModel);
                }
            }
        }
    }

    /// The session with this number, if it is the one in progress.
    fn current(&mut self, id: RunId) -> Option<&mut Run> {
        match &mut self.state {
            State::Active(run) if run.id == id => Some(run),
            _ => None,
        }
    }

    /// The session that a `stop` or a `cancel` refers to.
    fn selected(&mut self, session_id: Option<&SessionId>) -> Option<&mut Run> {
        match &mut self.state {
            State::Active(run) if session_id.is_none_or(|id| *id == run.info.session_id) => {
                Some(run)
            }
            _ => None,
        }
    }

    /// Applies `step` to the session, if current, and finishes it when `step`
    /// breaks.
    fn advance(
        &mut self,
        id: RunId,
        fx: &mut Vec<Effect>,
        step: impl FnOnce(&mut Run, &mut Vec<Effect>) -> ControlFlow<StopReason>,
    ) {
        if let Some(run) = self.current(id)
            && let ControlFlow::Break(reason) = step(run, fx)
        {
            self.finish(reason, fx);
        }
    }

    /// Ends the session, if any, and keeps its model for the next one.
    fn finish(&mut self, reason: StopReason, fx: &mut Vec<Effect>) {
        if let Some((model, path)) = self.end_run(reason, fx) {
            self.state = State::Idle(match model {
                RunModel::Loading(load) => RestingModel::Loading { load, path },
                RunModel::Loaded(load) => RestingModel::Loaded {
                    load,
                    path,
                    timer: self.idle_timer.arm(fx),
                },
            });
        }
    }

    /// Ends the session, if any, and hands over its model: unless the caller
    /// stores it back, the machine has none.
    fn end_run(&mut self, reason: StopReason, fx: &mut Vec<Effect>) -> Option<(RunModel, PathBuf)> {
        let State::Active(run) = &mut self.state else {
            return None;
        };
        let left = run.end(reason, fx);
        self.state = State::Idle(RestingModel::Unloaded);
        Some(left)
    }
}

/// Returns the next number of a sequence.
fn take_number(next: &mut u64) -> u64 {
    let number = *next;
    *next += 1;
    number
}

fn reply(client: ClientId, found: bool) -> Effect {
    Effect::Reply {
        client,
        result: if found {
            Ok(())
        } else {
            Err(ErrorKind::NoSession)
        },
    }
}

fn end(client: ClientId, text: String, reason: StopReason) -> Effect {
    Effect::Send {
        client,
        event: ListenEvent::End(End { text, reason }),
    }
}

fn error(error_kind: ErrorKind, message: String) -> StopReason {
    StopReason::Error {
        error_kind,
        message,
    }
}

fn cancelled(message: &str) -> StopReason {
    error(ErrorKind::Cancelled, message.into())
}

/// The kind tells a session that was interrupted from one that never started.
fn shutting_down(error_kind: ErrorKind) -> StopReason {
    error(error_kind, "the daemon is shutting down".into())
}
