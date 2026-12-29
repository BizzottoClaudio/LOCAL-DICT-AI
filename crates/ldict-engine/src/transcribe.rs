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

use transcribe_cpp::{
    Backend, Device, DeviceType, Error, Feature, ModelOptions, RunOptions, Session,
};

use crate::{
    CPU, CancelToken, DecodeOptions, Engine, Gpu, LoadError, Model, ModelTraits, TranscribeError,
};

pub use silero::SileroVad;

/// Runs GGUF speech models on a device that this build supports.
#[derive(Debug, Default)]
pub struct TranscribeEngine {
    gpu: Gpu,
}

impl TranscribeEngine {
    /// An engine that uses this GPU.
    pub fn new(gpu: Gpu) -> Self {
        Self { gpu }
    }

    /// What the library has to be asked for.
    fn options(&self) -> Result<ModelOptions, LoadError> {
        let mut options = ModelOptions::default();
        match self.gpu {
            Gpu::Auto => {}
            // The same that the automatic choice falls back to.
            Gpu::Off => options.backend = Backend::CpuAccel,
            Gpu::Named(_) => {
                let mut gpus = gpus();
                let names: Vec<String> = gpus.iter().map(name).collect();
                options.device = self.gpu.find(&names)?.map(|index| gpus.swap_remove(index));
            }
        }
        Ok(options)
    }
}

/// Those that this build can use.
fn gpus() -> Vec<Device> {
    silence();
    let mut devices = transcribe_cpp::devices();
    devices.retain(is_gpu);
    devices
}

fn is_gpu(device: &Device) -> bool {
    matches!(device.device_type, DeviceType::Gpu | DeviceType::Igpu)
}

/// The name that a person knows the device by.
fn name(device: &Device) -> String {
    if is_gpu(device) {
        device.description.trim().into()
    } else {
        CPU.into()
    }
}

impl Engine for TranscribeEngine {
    fn load(&mut self, path: &Path) -> Result<Box<dyn Model>, LoadError> {
        let options = self.options()?;
        read_ahead(path).map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => LoadError::NotFound(path.into()),
            _ => failed(path, error),
        })?;
        let model = match open(path, &options) {
            // The library falls back to the CPU only if the GPU does not work
            // at all, not if it has no room for the model.
            Err(Error::OutOfMemory(_) | Error::Backend(_)) if self.gpu == Gpu::Auto => {
                let options = ModelOptions {
                    backend: Backend::CpuAccel,
                    ..options
                };
                open(path, &options)
            }
            model => model,
        };
        Ok(Box::new(model.map_err(|error| failed(path, error))?))
    }

    fn device(&self) -> Result<String, LoadError> {
        let chosen = match self.gpu {
            Gpu::Off => None,
            Gpu::Named(_) => self.options()?.device,
            // The library tries the integrated ones after all the others.
            Gpu::Auto => gpus()
                .into_iter()
                .min_by_key(|gpu| gpu.device_type == DeviceType::Igpu),
        };
        Ok(chosen.as_ref().map_or_else(|| CPU.into(), name))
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

/// Loads a model and makes it ready.
fn open(path: &Path, options: &ModelOptions) -> transcribe_cpp::Result<TranscribeModel> {
    silence();
    let model = transcribe_cpp::Model::load_with(path, options)?;
    let languages = model.capabilities()?.languages;
    // Parakeet always detects the language, but refuses one that it does not
    // know. A model without a list accepts anything.
    let ignores_language = model.arch() == "parakeet" || languages.is_empty();
    let device = model.device()?;
    let mut opened = TranscribeModel {
        session: model.session()?,
        traits: ModelTraits {
            device: name(&device),
            languages: (!ignores_language).then_some(languages),
            vocabulary: model.supports(Feature::Vocabulary),
        },
    };
    if device.kind == "vulkan" {
        opened.warm_up()?;
    }
    Ok(opened)
}

struct TranscribeModel {
    /// Keeps the model in memory.
    session: Session,
    traits: ModelTraits,
}

impl TranscribeModel {
    /// On Vulkan the first decode compiles the shaders: up to 18 seconds if the
    /// driver does not have them in its cache. It is better spent here, while
    /// the user is still speaking. Metal compiles them when the voice detector
    /// starts the library, and its first decode is only 0.3 seconds slower.
    fn warm_up(&mut self) -> transcribe_cpp::Result<()> {
        // Parakeet and Qwen3-ASR use other shaders for a short segment than
        // for a long one. After these two any other length finds its own, or
        // takes half a second more, once.
        for seconds in [1, 15] {
            let silence = vec![0.0; seconds * ldict_proto::SAMPLE_RATE_HZ as usize];
            match self.session.run(&silence, &RunOptions::default()) {
                Ok(_) | Err(Error::OutputTruncated { .. } | Error::OutputRepetition { .. }) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
}

impl Model for TranscribeModel {
    fn traits(&self) -> ModelTraits {
        self.traits.clone()
    }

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
        if self.traits.languages.is_some() {
            run.language.clone_from(&options.language);
        }
        if self.traits.vocabulary {
            run.vocabulary.clone_from(&options.vocabulary);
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
