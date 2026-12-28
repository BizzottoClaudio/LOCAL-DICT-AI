/// Voice activity detector: how likely each frame of audio is to be speech.
pub trait Vad: Send {
    /// Samples covered by one probability. Constant.
    fn frame_samples(&self) -> u32;

    /// Appends audio to the stream and returns the probabilities, in
    /// `0.0..=1.0`, of the frames it completes. A partial frame waits for the
    /// next call, so the result does not depend on how the audio is split.
    ///
    /// # Errors
    ///
    /// [`VadError`]; the stream must then be [`reset`](Self::reset).
    fn feed(&mut self, samples: &[f32]) -> Result<Vec<f32>, VadError>;

    /// Forgets everything and starts a new stream. Called at the start of
    /// every session.
    fn reset(&mut self);
}

/// The detector failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("voice detection failed: {0}")]
pub struct VadError(pub String);
