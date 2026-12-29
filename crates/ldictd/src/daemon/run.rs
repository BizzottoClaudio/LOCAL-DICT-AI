use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use ldict_core::matcher::StopMatcher;
use ldict_core::session::{ClientId, SegmentId};
use ldict_engine::{CancelToken, DecodeOptions};
use ldict_proto::SAMPLE_RATE_HZ;

use super::devices::Choice;

/// Cap on the audio of a session that waits for the engine: ten minutes, 38
/// MB. With the default maximum duration it is never reached.
pub const MAX_WAITING_SAMPLES: usize = 10 * 60 * SAMPLE_RATE_HZ as usize;

/// What the threads share about a run. It is created before the microphone is
/// opened and emptied, once and for all, when the run is released.
pub struct RunData {
    client: ClientId,
    matcher: StopMatcher,
    options: DecodeOptions,
    microphone: Option<Choice>,
    /// Triggered by the release.
    cancel: CancelToken,
    /// The closed segments that wait for the engine. `None` after the release.
    waiting: Mutex<Option<HashMap<SegmentId, Vec<f32>>>>,
}

/// The engine is more than [`MAX_WAITING_SAMPLES`] behind.
#[derive(Debug, PartialEq, Eq)]
pub struct TooFarBehind;

impl RunData {
    /// Without a choice, the microphone is the default one of the system.
    pub fn new(
        client: ClientId,
        matcher: StopMatcher,
        options: DecodeOptions,
        microphone: Option<Choice>,
    ) -> Self {
        Self {
            client,
            matcher,
            options,
            microphone,
            cancel: CancelToken::new(),
            waiting: Mutex::new(Some(HashMap::new())),
        }
    }

    pub fn client(&self) -> ClientId {
        self.client
    }

    pub fn microphone(&self) -> Option<&Choice> {
        self.microphone.as_ref()
    }

    pub fn matcher(&self) -> &StopMatcher {
        &self.matcher
    }

    pub fn options(&self) -> &DecodeOptions {
        &self.options
    }

    pub fn cancel(&self) -> &CancelToken {
        &self.cancel
    }

    pub fn is_released(&self) -> bool {
        self.cancel.is_cancelled()
    }

    /// Frees the audio and cancels the decode in progress.
    pub fn release(&self) {
        self.lock().take();
        self.cancel.cancel();
    }

    /// Keeps the audio of a segment until [`take`](Self::take), or drops it if
    /// the run was released. On error the segment is kept anyway, but the
    /// capture must end.
    pub fn store(&self, segment: SegmentId, samples: Vec<f32>) -> Result<(), TooFarBehind> {
        let mut waiting = self.lock();
        let Some(waiting) = &mut *waiting else {
            return Ok(());
        };
        waiting.insert(segment, samples);
        if waiting.values().map(Vec::len).sum::<usize>() > MAX_WAITING_SAMPLES {
            return Err(TooFarBehind);
        }
        Ok(())
    }

    /// The audio of a segment, unless the run was released.
    pub fn take(&self, segment: SegmentId) -> Option<Vec<f32>> {
        self.lock().as_mut()?.remove(&segment)
    }

    fn lock(&self) -> MutexGuard<'_, Option<HashMap<SegmentId, Vec<f32>>>> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data() -> RunData {
        let matcher = StopMatcher::new(&[], false).unwrap();
        RunData::new(ClientId(0), matcher, DecodeOptions::default(), None)
    }

    #[test]
    fn nothing_is_kept_after_the_release() {
        let data = data();
        data.store(SegmentId(0), vec![0.5]).unwrap();
        data.store(SegmentId(1), vec![0.7]).unwrap();
        assert_eq!(data.take(SegmentId(0)), Some(vec![0.5]));

        data.release();
        assert!(data.is_released());
        assert_eq!(data.take(SegmentId(1)), None);
        data.store(SegmentId(2), vec![0.9]).unwrap();
        assert_eq!(data.take(SegmentId(2)), None);
    }

    #[test]
    fn waiting_audio_has_a_cap() {
        let data = data();
        let half = MAX_WAITING_SAMPLES / 2;
        assert_eq!(data.store(SegmentId(0), vec![0.0; half]), Ok(()));
        assert_eq!(data.store(SegmentId(1), vec![0.0; half]), Ok(()));
        assert_eq!(data.store(SegmentId(2), vec![0.0; 1]), Err(TooFarBehind));
        // What was decoded does not count.
        data.take(SegmentId(0));
        assert_eq!(data.store(SegmentId(3), vec![0.0; 1]), Ok(()));
    }
}
