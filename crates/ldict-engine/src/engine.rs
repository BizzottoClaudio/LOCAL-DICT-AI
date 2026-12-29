use std::path::{Path, PathBuf};

use crate::CancelToken;

/// Loads speech models. Used by one thread, which also runs them.
pub trait Engine: Send {
    /// Loads a GGUF file and makes it ready to transcribe. Blocks, possibly
    /// for seconds.
    ///
    /// Dropping the returned model frees its memory. The caller drops the old
    /// one before loading another.
    ///
    /// # Errors
    ///
    /// See [`LoadError`].
    fn load(&mut self, path: &Path) -> Result<Box<dyn Model>, LoadError>;
}

/// A model in memory.
pub trait Model: Send {
    /// Transcribes one segment on its own, without context from the previous
    /// ones. Blocks. The text is returned as the model wrote it, and is empty
    /// if it heard nothing.
    ///
    /// After `cancel` is triggered, or if it already was, it returns
    /// [`TranscribeError::Cancelled`] as soon as the model allows. That can be
    /// at the end of the decode: Parakeet and Qwen3-ASR do not stop halfway,
    /// Whisper only after its encoder. Whoever cancels must not wait for it.
    ///
    /// # Errors
    ///
    /// See [`TranscribeError`].
    fn transcribe(
        &mut self,
        samples: &[f32],
        options: &DecodeOptions,
        cancel: &CancelToken,
    ) -> Result<String, TranscribeError>;
}

/// Options of a transcription.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DecodeOptions {
    /// ISO 639-1 code of the spoken language. Models that detect it on their
    /// own ignore it; `None` asks for detection.
    pub language: Option<String>,
}

/// Why a model cannot be loaded.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LoadError {
    /// The file does not exist.
    #[error("model not found: {}", .0.display())]
    NotFound(PathBuf),
    /// The file exists but is not usable.
    #[error("cannot load the model {}: {reason}", path.display())]
    Failed {
        /// The file.
        path: PathBuf,
        /// Message of the runtime.
        reason: String,
    },
}

/// Why there is no transcription.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TranscribeError {
    /// The [`CancelToken`] was triggered.
    #[error("transcription cancelled")]
    Cancelled,
    /// The runtime failed. The model should be dropped.
    #[error("transcription failed: {0}")]
    Failed(String),
}
