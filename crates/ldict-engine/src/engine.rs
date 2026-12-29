use std::fmt;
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

    /// Where the next model would run, unless it turns out not to fit there:
    /// see [`ModelTraits::device`]. Loads nothing.
    ///
    /// # Errors
    ///
    /// [`LoadError::NoSuchGpu`] or [`LoadError::NoEngine`].
    fn device(&self) -> Result<String, LoadError>;
}

/// A model in memory.
pub trait Model: Send {
    /// What it is able to do, and where it runs. It never changes.
    fn traits(&self) -> ModelTraits;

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

/// What a model is able to do, and where it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelTraits {
    /// [`CPU`], or the name of a GPU as [`Gpu::Named`] wants it.
    pub device: String,
    /// The codes accepted as [`DecodeOptions::language`]. `None` if any will
    /// do, because the model ignores it.
    pub languages: Option<Vec<String>>,
    /// Whether [`DecodeOptions::vocabulary`] has an effect.
    pub vocabulary: bool,
}

/// The [`ModelTraits::device`] of a model that runs on no GPU.
pub const CPU: &str = "CPU";

/// Options of a transcription.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct DecodeOptions {
    /// ISO 639 code of the spoken language, one of [`ModelTraits::languages`].
    /// Models that detect it on their own ignore it; `None` asks for detection.
    pub language: Option<String>,
    /// Terms to prefer, the most important first: a model with little room
    /// drops the last ones. Ignored by the models that do not support it.
    pub vocabulary: Vec<String>,
}

/// Does not print the terms, which must not reach the log.
impl fmt::Debug for DecodeOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DecodeOptions")
            .field("language", &self.language)
            .field("vocabulary_terms", &self.vocabulary.len())
            .finish()
    }
}

/// Which GPU runs the models.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Gpu {
    /// The best one, or the CPU if none is usable.
    #[default]
    Auto,
    /// None: the CPU.
    Off,
    /// The one with this name, whatever the case, or an error.
    Named(String),
}

impl Gpu {
    /// Finds a [`Gpu::Named`] by its position among the `available` ones. There
    /// is nothing to find for the others.
    ///
    /// # Errors
    ///
    /// [`LoadError::NoSuchGpu`].
    pub fn find(&self, available: &[String]) -> Result<Option<usize>, LoadError> {
        let Self::Named(name) = self else {
            return Ok(None);
        };
        let same = |other: &String| other.to_lowercase() == name.to_lowercase();
        match available.iter().position(same) {
            Some(index) => Ok(Some(index)),
            None => Err(LoadError::NoSuchGpu {
                name: name.clone(),
                available: available.to_vec(),
            }),
        }
    }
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
    /// This build has no engine.
    #[error("this build has no speech engine")]
    NoEngine,
    /// The [`Gpu`] to use is not there.
    #[error("there is no GPU named {name:?}; {}", list(available))]
    NoSuchGpu {
        /// What was asked for.
        name: String,
        /// The names of those that this build can use.
        available: Vec<String>,
    },
}

fn list(gpus: &[String]) -> String {
    if gpus.is_empty() {
        return "none is available to this build".into();
    }
    let names: Vec<String> = gpus.iter().map(|name| format!("{name:?}")).collect();
    format!("available: {}", names.join(", "))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_is_found_by_name_or_the_available_ones_are_listed() {
        let gpus = ["Alpha 1".to_owned(), "Beta 2".to_owned()];
        let named = |name: &str| Gpu::Named(name.into());
        assert_eq!(named("beta 2").find(&gpus), Ok(Some(1)));
        assert_eq!(Gpu::Auto.find(&gpus), Ok(None));
        assert_eq!(Gpu::Off.find(&[]), Ok(None));

        let error = named("Beta").find(&gpus).unwrap_err().to_string();
        assert_eq!(
            error,
            "there is no GPU named \"Beta\"; available: \"Alpha 1\", \"Beta 2\""
        );
        let error = named("Beta").find(&[]).unwrap_err().to_string();
        assert!(
            error.ends_with("none is available to this build"),
            "{error}"
        );
    }

    #[test]
    fn printed_options_do_not_contain_the_terms() {
        let options = DecodeOptions {
            language: Some("it".into()),
            vocabulary: vec!["segretissimo".into()],
        };
        assert!(!format!("{options:?}").contains("segretissimo"));
    }
}
