//! The thread that owns the engine and the model.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender};

use ldict_core::matcher::Matched;
use ldict_core::session::{Input, LoadId, RunId, SegmentId};
use ldict_engine::{DecodeOptions, Engine, Model, TranscribeError};
use ldict_proto::CloseReason;

use super::run::RunData;
use super::{Message, Panicked, contain};

pub enum EngineCommand {
    Load {
        load: LoadId,
        model: PathBuf,
    },
    Decode {
        run: RunId,
        segment: SegmentId,
        close_reason: CloseReason,
        data: Arc<RunData>,
    },
    Unload,
}

pub struct EngineWorker {
    engine: Box<dyn Engine>,
    options: DecodeOptions,
    inbox: Sender<Message>,
    loaded: Option<Loaded>,
}

/// The model requested by the last load, which succeeded.
struct Loaded {
    path: PathBuf,
    /// Dropped after a failure. If the failure was reported, an `Unload`
    /// follows. If it was not, because the run had been released, whoever
    /// needs the model next loads it again.
    model: Option<Box<dyn Model>>,
}

impl EngineWorker {
    pub fn new(engine: Box<dyn Engine>, options: DecodeOptions, inbox: Sender<Message>) -> Self {
        Self {
            engine,
            options,
            inbox,
            loaded: None,
        }
    }

    pub fn run(mut self, commands: &Receiver<EngineCommand>) {
        for command in commands {
            let outcome = match command {
                EngineCommand::Load { load, model } => Some(self.load(load, model)),
                EngineCommand::Decode {
                    run,
                    segment,
                    close_reason,
                    data,
                } => self
                    .decode(segment, close_reason, &data)
                    .map(|outcome| match outcome {
                        Ok(Matched { text, keyword }) => Input::SegmentDecoded {
                            run,
                            segment,
                            text,
                            keyword,
                        },
                        Err(message) => Input::DecodeFailed {
                            run,
                            segment,
                            message,
                        },
                    }),
                EngineCommand::Unload => {
                    self.unload();
                    None
                }
            };
            if let Some(outcome) = outcome {
                let _ = self.inbox.send(Message::Input(outcome));
            }
        }
        self.unload();
    }

    fn unload(&mut self) {
        if let Some(loaded) = self.loaded.take() {
            log::info!("unloading {}", loaded.path.display());
            drop_model(loaded.model);
        }
    }

    fn load(&mut self, load: LoadId, path: PathBuf) -> Input {
        // Never two models in memory.
        self.unload();
        log::info!("loading {}", path.display());
        match load_model(&mut *self.engine, &path) {
            Ok(model) => {
                log::info!("loaded {}", path.display());
                self.loaded = Some(Loaded {
                    path,
                    model: Some(model),
                });
                Input::ModelLoaded { load }
            }
            Err(message) => {
                log::error!("{message}");
                Input::ModelLoadFailed { load, message }
            }
        }
    }

    /// Returns `None` if the run was released: nobody wants the outcome.
    fn decode(
        &mut self,
        segment: SegmentId,
        close_reason: CloseReason,
        data: &RunData,
    ) -> Option<Result<Matched, String>> {
        let samples = data.take(segment)?;
        let outcome = self.transcribe(&samples, data);
        if data.is_released() {
            return None;
        }
        Some(outcome.map(|text| data.matcher().apply(&text, close_reason)))
    }

    fn transcribe(&mut self, samples: &[f32], data: &RunData) -> Result<String, String> {
        let Some(loaded) = &mut self.loaded else {
            return Err("no model in memory".into());
        };
        let mut model = match loaded.model.take() {
            Some(model) => model,
            None => load_model(&mut *self.engine, &loaded.path)?,
        };
        let message = match contain(|| model.transcribe(samples, &self.options, data.cancel())) {
            Ok(Ok(text)) => {
                loaded.model = Some(model);
                return Ok(text);
            }
            Ok(Err(TranscribeError::Cancelled)) => {
                loaded.model = Some(model);
                return Err(TranscribeError::Cancelled.to_string());
            }
            Ok(Err(error @ TranscribeError::Failed(_))) => error.to_string(),
            Err(Panicked) => "the engine failed unexpectedly".into(),
        };
        log::error!("{message}");
        drop_model(Some(model));
        Err(message)
    }
}

fn load_model(engine: &mut dyn Engine, path: &Path) -> Result<Box<dyn Model>, String> {
    match contain(|| engine.load(path)) {
        Ok(loaded) => loaded.map_err(|error| error.to_string()),
        Err(Panicked) => Err(format!(
            "cannot load the model {}: the engine failed unexpectedly",
            path.display()
        )),
    }
}

fn drop_model(model: Option<Box<dyn Model>>) {
    // Logged by the panic hook; there is nothing left to save.
    let _ = contain(|| drop(model));
}
