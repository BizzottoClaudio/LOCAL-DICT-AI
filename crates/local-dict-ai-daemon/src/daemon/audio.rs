//! The thread that captures and segments the audio.

use std::ops::Range;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender};

use ldict_core::segmenter::{Segment, Segmenter, SegmenterConfig, SegmenterEvent};
use ldict_core::session::{ClientId, Input, RunId, SegmentId};
use ldict_engine::{AudioEvent, AudioFault, AudioSource, Capture, DeviceList, OpenError, Vad};
use ldict_proto::{ErrorKind, Reply};

use super::devices;
use super::models::Refusal;
use super::run::{RunData, TooFarBehind};
use super::{Message, Panicked, contain};

/// The microphone and the control thread share one queue: a command is
/// executed after the audio captured before it.
pub enum AudioCommand {
    Open {
        run: RunId,
        data: Arc<RunData>,
        /// This same queue, for the audio. The worker does not keep it, so
        /// that the queue closes together with the daemon.
        queue: Sender<AudioCommand>,
    },
    Stop {
        run: RunId,
    },
    Release {
        run: RunId,
    },
    Captured {
        run: RunId,
        samples: Vec<f32>,
    },
    Broken {
        run: RunId,
        fault: AudioFault,
    },
}

pub struct AudioWorker {
    source: Box<dyn AudioSource>,
    devices: Arc<dyn DeviceList>,
    vad: Box<dyn Vad>,
    segmenter: SegmenterConfig,
    report: Report,
    recording: Option<Recording>,
}

/// An open microphone and its audio.
struct Recording {
    run: RunId,
    data: Arc<RunData>,
    capture: Box<dyn Capture>,
    segmenter: Segmenter,
    audio: Audio,
    next_segment: u64,
}

struct Report(Sender<Message>);

impl Report {
    fn send(&self, input: Input) {
        let _ = self.0.send(Message::Input(input));
    }

    fn warn(&self, client: ClientId, message: String) {
        let reply = Reply::Warning { message };
        let _ = self.0.send(Message::Answer { client, reply });
    }
}

impl AudioWorker {
    /// # Panics
    ///
    /// If the segmenter does not accept its configuration.
    pub fn new(
        source: Box<dyn AudioSource>,
        vad: Box<dyn Vad>,
        segmenter: SegmenterConfig,
        inbox: Sender<Message>,
    ) -> Self {
        assert_eq!(segmenter.frame_samples, vad.frame_samples());
        Segmenter::new(segmenter.clone()).expect("the configuration was validated");
        Self {
            devices: source.devices(),
            source,
            vad,
            segmenter,
            report: Report(inbox),
            recording: None,
        }
    }

    pub fn run(mut self, commands: &Receiver<AudioCommand>) {
        for command in commands {
            match command {
                AudioCommand::Open { run, data, queue } => self.open(run, data, queue),
                AudioCommand::Captured { run, samples } => self.captured(run, &samples),
                AudioCommand::Broken { run, fault } => {
                    if self.is_recording(run) {
                        self.fail(fault.to_string());
                    }
                }
                AudioCommand::Stop { run } => self.stop(run),
                AudioCommand::Release { run } => {
                    if self.is_recording(run)
                        && let Some(recording) = self.recording.take()
                    {
                        recording.close_device();
                    }
                }
            }
        }
    }

    fn is_recording(&self, run: RunId) -> bool {
        matches!(&self.recording, Some(recording) if recording.run == run)
    }

    fn open(&mut self, run: RunId, data: Arc<RunData>, queue: Sender<AudioCommand>) {
        // Released while this thread was busy with the previous run.
        if data.is_released() {
            return;
        }
        let Refusal {
            error_kind,
            message,
        } = match contain(|| self.open_device(run, &data, &queue)) {
            Ok(Ok(None)) => return,
            Ok(Ok(Some(capture))) => {
                self.recording = Some(Recording {
                    run,
                    data,
                    capture,
                    segmenter: Segmenter::new(self.segmenter.clone())
                        .expect("validated by the constructor"),
                    audio: Audio::default(),
                    next_segment: 0,
                });
                return;
            }
            Ok(Err(refusal)) => refusal,
            Err(Panicked) => Refusal::new(
                ErrorKind::MicUnavailable,
                "opening the microphone failed unexpectedly",
            ),
        };
        self.report.send(Input::AudioOpenFailed {
            run,
            error_kind,
            message,
        });
    }

    /// Opens the microphone chosen for the run. `None` if the run is released
    /// before.
    fn open_device(
        &mut self,
        run: RunId,
        data: &RunData,
        queue: &Sender<AudioCommand>,
    ) -> Result<Option<Box<dyn Capture>>, Refusal> {
        let mut open = |device: Option<&str>| {
            let queue = queue.clone();
            let sink = Box::new(move |event: AudioEvent<'_>| {
                let _ = queue.send(match event {
                    AudioEvent::Samples(samples) => AudioCommand::Captured {
                        run,
                        samples: samples.to_vec(),
                    },
                    AudioEvent::Failed(fault) => AudioCommand::Broken { run, fault },
                });
            });
            self.vad.reset();
            self.source.open(device, sink)
        };
        let Some(choice) = data.microphone() else {
            return Ok(Some(open(None)?));
        };

        let connected = devices::list(&*self.devices)?;
        // The list, like an opening, can take long.
        if data.is_released() {
            return Ok(None);
        }
        let found = choice.find(&connected)?;
        if let Some(device) = found {
            match open(Some(&device.id)) {
                // It was there a moment ago.
                Err(OpenError::NotConnected) => {}
                outcome => return Ok(Some(outcome?)),
            }
        }
        if choice.required {
            let gone = |other: &&_| found != Some(*other);
            return Err(choice.missing(connected.iter().filter(gone)));
        }
        if data.is_released() {
            return Ok(None);
        }
        let message = format!(
            "the configured microphone {:?} is not connected: using the default one of the system",
            choice.wanted
        );
        log::warn!("run {}: {message}", run.0);
        self.report.warn(data.client(), message);
        Ok(Some(open(None)?))
    }

    fn captured(&mut self, run: RunId, samples: &[f32]) {
        let Some(recording) = &mut self.recording else {
            return;
        };
        if recording.run != run || recording.data.is_released() {
            return;
        }
        let processed = contain(|| recording.push(samples, &mut *self.vad, &self.report));
        match processed {
            Ok(Ok(())) => {}
            Ok(Err(message)) => self.fail(message),
            Err(Panicked) => self.fail("voice detection failed unexpectedly".into()),
        }
    }

    /// The capture cannot go on. Reported before closing the device, which may
    /// block if it is broken.
    fn fail(&mut self, message: String) {
        if let Some(mut recording) = self.recording.take() {
            log::warn!("run {}: {message}", recording.run.0);
            recording.finish(&self.report);
            let run = recording.run;
            self.report.send(Input::AudioFailed { run, message });
            recording.close_device();
        }
    }

    /// Without a recording there is nothing to do: whatever ended it has
    /// already been reported. Here too the device is closed last: the text
    /// must not wait for it.
    fn stop(&mut self, run: RunId) {
        if self.is_recording(run)
            && let Some(mut recording) = self.recording.take()
        {
            recording.finish(&self.report);
            self.report.send(Input::AudioClosed { run });
            recording.close_device();
        }
    }
}

impl Recording {
    /// Processes the next block. Fails if the recording cannot go on.
    fn push(&mut self, samples: &[f32], vad: &mut dyn Vad, report: &Report) -> Result<(), String> {
        let run = self.run;
        if self.audio.end() == 0 {
            let device = self.capture.device().clone();
            report.send(Input::AudioStarted { run, device });
        }
        self.audio.push(samples);

        let probabilities = vad.feed(samples).map_err(|error| error.to_string())?;
        for event in self.segmenter.push(&probabilities) {
            match event {
                SegmenterEvent::Opened => report.send(Input::SegmentOpened { run }),
                SegmenterEvent::Closed(segment) => {
                    self.close(segment, report).map_err(|TooFarBehind| {
                        "too much audio is waiting to be transcribed".to_owned()
                    })?;
                }
            }
        }
        self.audio.free_before(self.segmenter.retained_from());

        report.send(Input::AudioAdvanced {
            run,
            captured_samples: self.audio.end(),
        });
        Ok(())
    }

    /// Until it returns this thread opens no other microphone. A panic must
    /// not end the thread: every later session would wait for it forever.
    fn close_device(self) {
        // Logged by the panic hook; there is nothing left to save.
        let _ = contain(|| drop(self));
    }

    /// Closes the segment left open by the end of the audio.
    fn finish(&mut self, report: &Report) {
        if let Some(segment) = self.segmenter.clone().finish() {
            // Whether there is room for more does not matter any longer.
            let _ = self.close(segment, report);
        }
    }

    fn close(&mut self, segment: Segment, report: &Report) -> Result<(), TooFarBehind> {
        let id = SegmentId(self.next_segment);
        self.next_segment += 1;
        let stored = self.data.store(id, self.audio.copy(&segment.samples));
        report.send(Input::SegmentClosed {
            run: self.run,
            segment: id,
            close_reason: segment.close_reason,
            gap_ms: segment.gap_ms,
            speech_end: segment.speech_end,
        });
        stored
    }
}

/// The recent audio, addressed by position from the start of the capture.
#[derive(Default)]
struct Audio {
    samples: Vec<f32>,
    /// Position of `samples[0]`.
    start: u64,
}

impl Audio {
    fn push(&mut self, samples: &[f32]) {
        self.samples.extend_from_slice(samples);
    }

    /// Samples captured so far, freed ones included.
    fn end(&self) -> u64 {
        self.start + self.samples.len() as u64
    }

    /// Index of a position, limited to what is in memory.
    fn index(&self, position: u64) -> usize {
        usize::try_from(position.saturating_sub(self.start))
            .map_or(self.samples.len(), |index| index.min(self.samples.len()))
    }

    fn copy(&self, positions: &Range<u64>) -> Vec<f32> {
        self.samples[self.index(positions.start)..self.index(positions.end)].to_vec()
    }

    fn free_before(&mut self, position: u64) {
        let freed = self.index(position);
        self.samples.drain(..freed);
        self.start += freed as u64;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use ldict_core::matcher::StopMatcher;
    use ldict_engine::DecodeOptions;
    use ldict_engine::scripted::{ScriptedSource, ScriptedVad};

    use super::*;

    #[test]
    fn audio_is_freed_as_soon_as_no_segment_can_need_it() {
        const BLOCK: usize = 480;
        /// The segment after a minute of silence: three seconds, in frames.
        const SPEECH: usize = 300;
        let silence = 60 * 100;
        let vad = ScriptedVad::new(160, &[(0.0, silence), (1.0, SPEECH)]);
        let (inbox, _messages) = mpsc::channel();
        let (queue, _commands) = mpsc::channel();
        let mut worker = AudioWorker::new(
            Box::new(ScriptedSource::new([])),
            Box::new(vad),
            SegmenterConfig::new(160),
            inbox,
        );
        let matcher = StopMatcher::new(&[], false).unwrap();
        let (run, data) = (
            RunId(0),
            Arc::new(RunData::new(
                ClientId(0),
                matcher,
                DecodeOptions::default(),
                None,
            )),
        );
        worker.open(run, data.clone(), queue);

        // Every sample tells its own position.
        let mut captured = 0;
        let mut capture = |worker: &mut AudioWorker, frames: usize| {
            for _ in 0..frames * 160 / BLOCK {
                let block: Vec<f32> = (captured..captured + BLOCK).map(|n| n as f32).collect();
                captured += BLOCK;
                worker.captured(run, &block);
                let kept = worker.recording.as_ref().unwrap().audio.samples.len();
                // The pre-roll, or the open segment with its pre-roll and
                // closing silence.
                let needed = if captured <= silence * 160 {
                    30
                } else {
                    30 + SPEECH + 60
                };
                assert!(kept <= needed * 160 + BLOCK, "{kept} at {captured}");
            }
        };
        capture(&mut worker, silence);
        capture(&mut worker, SPEECH + 90);
        let segment = data.take(SegmentId(0)).unwrap();
        assert_eq!(segment.len(), (30 + SPEECH + 60) * 160);
        assert_eq!(segment[0], ((silence - 30) * 160) as f32);
        assert!(segment.is_sorted());

        // Another minute: also what was in the segment is gone.
        capture(&mut worker, silence);
        let kept = worker.recording.as_ref().unwrap().audio.samples.len();
        assert!(kept <= 30 * 160 + BLOCK, "{kept}");
    }

    #[test]
    fn audio_keeps_its_positions_while_it_is_freed() {
        let mut audio = Audio::default();
        audio.push(&[0.0, 1.0, 2.0]);
        audio.free_before(2);
        audio.push(&[3.0, 4.0]);
        assert_eq!(audio.end(), 5);
        assert_eq!(audio.samples, [2.0, 3.0, 4.0]);
        assert_eq!(audio.copy(&(3..5)), [3.0, 4.0]);
        audio.free_before(1);
        assert_eq!(audio.samples.len(), 3);
        audio.free_before(5);
        assert_eq!((audio.samples.len(), audio.end()), (0, 5));
    }
}
