//! Engine and voice detector on top of transcribe.cpp.

#![expect(
    unused_variables,
    reason = "stub: remove when implementing the real engine"
)]

use std::path::Path;

use crate::{Engine, LoadError, Model, Vad, VadError};

/// Runs GGUF speech models.
#[derive(Debug, Default)]
pub struct TranscribeEngine {}

impl Engine for TranscribeEngine {
    fn load(&mut self, path: &Path) -> Result<Box<dyn Model>, LoadError> {
        todo!("transcribe.cpp engine")
    }
}

/// Silero VAD.
#[derive(Debug)]
pub struct SileroVad {}

impl SileroVad {
    /// Loads the detector from a GGUF file.
    ///
    /// # Errors
    ///
    /// See [`LoadError`].
    pub fn load(path: &Path) -> Result<Self, LoadError> {
        todo!("Silero VAD")
    }
}

impl Vad for SileroVad {
    fn frame_samples(&self) -> u32 {
        todo!("Silero VAD")
    }

    fn feed(&mut self, samples: &[f32]) -> Result<Vec<f32>, VadError> {
        todo!("Silero VAD")
    }

    fn reset(&mut self) {
        todo!("Silero VAD")
    }
}
