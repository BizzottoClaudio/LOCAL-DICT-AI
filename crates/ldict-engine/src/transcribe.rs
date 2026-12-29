//! Engine and voice detector on top of transcribe.cpp.
//!
//! The native library is silenced: by default it writes to stderr, and what it
//! says may quote what was dictated. What goes wrong is in the errors, which
//! carry its description of the failure and never a transcript.

mod silero;

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;
use std::sync::Once;

use transcribe_cpp::{Error, RunOptions, Session};

use crate::{CancelToken, DecodeOptions, Engine, LoadError, Model, TranscribeError};

pub use silero::SileroVad;

/// Runs GGUF speech models on the best device that this build supports.
#[derive(Debug, Default)]
pub struct TranscribeEngine {}

impl Engine for TranscribeEngine {
    fn load(&mut self, path: &Path) -> Result<Box<dyn Model>, LoadError> {
        read_ahead(path).map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => LoadError::NotFound(path.into()),
            _ => failed(path, error),
        })?;
        let mut model = open(path).map_err(|error| failed(path, error))?;
        if model.on_vulkan {
            model.warm_up().map_err(|error| failed(path, error))?;
        }
        Ok(Box::new(model))
    }
}

fn failed(path: &Path, error: impl ToString) -> LoadError {
    LoadError::Failed {
        path: path.into(),
        reason: error.to_string(),
    }
}

/// Before the first use of the library.
fn silence() {
    static SILENCED: Once = Once::new();
    SILENCED.call_once(transcribe_cpp::disable_logging);
}

/// Reads a file from start to end, to have it in the cache of the system. The
/// library reads it in small blocks, or as they are touched: from the disk
/// that can take minutes instead of seconds.
fn read_ahead(path: &Path) -> io::Result<()> {
    let mut file = File::open(path)?;
    let mut block = vec![0; 4 << 20];
    while file.read(&mut block)? > 0 {}
    Ok(())
}

fn open(path: &Path) -> transcribe_cpp::Result<TranscribeModel> {
    silence();
    let model = transcribe_cpp::Model::load(path)?;
    Ok(TranscribeModel {
        session: model.session()?,
        detects_language: model.arch() == "parakeet",
        on_vulkan: model.device()?.kind == "vulkan",
    })
}

struct TranscribeModel {
    /// Keeps the model in memory.
    session: Session,
    /// Always, whatever the options say. These models still refuse a language
    /// that they do not know.
    detects_language: bool,
    on_vulkan: bool,
}

impl TranscribeModel {
    /// On Vulkan the first decode compiles the shaders: up to 18 seconds if the
    /// driver does not have them in its cache. It is better spent here, while
    /// the user is still speaking. Metal compiles them when the voice detector
    /// starts the library, and its first decode is only 0.3 seconds slower.
    fn warm_up(&mut self) -> transcribe_cpp::Result<()> {
        let second = [0.0; ldict_proto::SAMPLE_RATE_HZ as usize];
        match self.session.run(&second, &RunOptions::default()) {
            Err(Error::OutputTruncated { .. } | Error::OutputRepetition { .. }) => Ok(()),
            outcome => outcome.map(drop),
        }
    }
}

impl Model for TranscribeModel {
    fn transcribe(
        &mut self,
        samples: &[f32],
        options: &DecodeOptions,
        cancel: &CancelToken,
    ) -> Result<String, TranscribeError> {
        let native = transcribe_cpp::CancelToken::new();
        self.session.set_cancel_token(&native);
        cancel.on_cancel(move || native.cancel());

        let mut run = RunOptions::default();
        if !self.detects_language {
            run.language.clone_from(&options.language);
        }
        let text = match self.session.run(samples, &run) {
            Ok(transcript) => transcript.text,
            Err(Error::Aborted { .. }) => return Err(TranscribeError::Cancelled),
            // The model went on for too long, or began to repeat itself, and
            // was stopped: the text up to there is all there is to have.
            Err(
                Error::OutputTruncated {
                    partial: Some(transcript),
                    ..
                }
                | Error::OutputRepetition {
                    partial: Some(transcript),
                    ..
                },
            ) => transcript.text,
            // The only thing in the options that a model can refuse.
            Err(Error::Unsupported(_)) if run.language.is_some() => {
                let language = run.language.unwrap_or_default();
                return Err(TranscribeError::Failed(format!(
                    "the model does not support the language {language:?}"
                )));
            }
            // `Display`, because `Debug` includes partial transcripts.
            Err(error) => return Err(TranscribeError::Failed(error.to_string())),
        };
        if cancel.is_cancelled() {
            return Err(TranscribeError::Cancelled);
        }
        Ok(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load_error(path: &Path) -> LoadError {
        match TranscribeEngine::default().load(path) {
            Ok(_) => panic!("{} was loaded", path.display()),
            Err(error) => error,
        }
    }

    #[test]
    fn missing_model_is_not_found() {
        let path = Path::new("/no/such/model.gguf");
        assert_eq!(load_error(path), LoadError::NotFound(path.into()));
    }

    #[test]
    fn unusable_model_is_an_error_that_names_it() {
        let directory = tempfile::tempdir().unwrap();
        let garbage = directory.path().join("garbage.gguf");
        std::fs::write(&garbage, "not a model").unwrap();
        // A voice detector is a valid model, but it does not transcribe.
        SileroVad::install(directory.path()).unwrap();
        let detector = directory.path().join(silero::FILE_NAME);

        for path in [&garbage, &detector, &directory.path().to_owned()] {
            let error = load_error(path);
            assert!(matches!(error, LoadError::Failed { .. }), "{error:?}");
            assert!(error.to_string().contains(&*path.to_string_lossy()));
        }
    }
}
