//! The thread that captures and segments the audio.

use std::ops::Range;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender};

use ldict_core::segmenter::{Segment, Segmenter, SegmenterConfig, SegmenterEvent};
use ldict_core::session::{Input, RunId, SegmentId};
use ldict_engine::{AudioEvent, AudioFault, AudioSource, Capture, Vad};
use ldict_proto::ErrorKind;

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
                    if self.is_recording(run) {
                        self.recording = None;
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
        let sink = Box::new(move |event: AudioEvent<'_>| {
            let _ = queue.send(match event {
                AudioEvent::Samples(samples) => AudioCommand::Captured {
                    run,
                    samples: samples.to_vec(),
                },
                AudioEvent::Failed(fault) => AudioCommand::Broken { run, fault },
            });
        });
        let opened = contain(|| {
            self.vad.reset();
            self.source.open(sink)
        });
        let (error_kind, message) = match opened {
            Ok(Ok(capture)) => {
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
            Ok(Err(error)) => (ErrorKind::from(&error), error.to_string()),
            Err(Panicked) => (
                ErrorKind::MicUnavailable,
                "opening the microphone failed unexpectedly".into(),
            ),
        };
        self.report.send(Input::AudioOpenFailed {
            run,
            error_kind,
            message,
        });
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
        }
    }

    /// Without a recording there is nothing to do: whatever ended it has
    /// already been reported.
    fn stop(&mut self, run: RunId) {
        if self.is_recording(run)
            && let Some(mut recording) = self.recording.take()
        {
            recording.finish(&self.report);
            drop(recording);
            self.report.send(Input::AudioClosed { run });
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
    use super::*;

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
