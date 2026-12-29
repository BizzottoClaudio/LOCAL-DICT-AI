//! The thread that owns the engine and the model.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender};

use ldict_core::matcher::Matched;
use ldict_core::session::{ClientId, Input, LoadId, RunId, SegmentId};
use ldict_engine::{DecodeOptions, Engine, Model, TranscribeError};
use ldict_models::Store;
use ldict_proto::CloseReason;

use super::run::RunData;
use super::{Message, Panicked, contain, models};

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
    /// On this thread, because here it comes after the loads and unloads
    /// requested before it: nobody can be reading the file.
    Remove {
        client: ClientId,
        model: &'static ldict_models::Model,
    },
}

pub struct EngineWorker {
    engine: Box<dyn Engine>,
    options: DecodeOptions,
    store: Store,
    inbox: Sender<Message>,
    /// `None` also after a failure, until the next load.
    loaded: Option<Loaded>,
}

/// The model in memory.
struct Loaded {
    /// The request that loaded it.
    load: LoadId,
    path: PathBuf,
    model: Box<dyn Model>,
}

impl EngineWorker {
    pub fn new(
        engine: Box<dyn Engine>,
        options: DecodeOptions,
        store: Store,
        inbox: Sender<Message>,
    ) -> Self {
        Self {
            engine,
            options,
            store,
            inbox,
            loaded: None,
        }
    }

    pub fn run(mut self, commands: &Receiver<EngineCommand>) {
        for command in commands {
            let outcome = match command {
                EngineCommand::Load { load, model } => Some(Message::Input(self.load(load, model))),
                EngineCommand::Decode {
                    run,
                    segment,
                    close_reason,
                    data,
                } => self
                    .decode(run, segment, close_reason, &data)
                    .map(Message::Input),
                EngineCommand::Unload => {
                    self.unload();
                    None
                }
                EngineCommand::Remove { client, model } => Some(Message::Answer {
                    client,
                    reply: models::remove(&self.store, model),
                }),
            };
            if let Some(outcome) = outcome {
                let _ = self.inbox.send(outcome);
            }
        }
        self.unload();
    }

    fn unload(&mut self) {
        if let Some(loaded) = self.loaded.take() {
            log::info!("unloading {}", loaded.path.display());
            // Logged by the panic hook; there is nothing left to save.
            let _ = contain(|| drop(loaded.model));
        }
    }

    fn load(&mut self, load: LoadId, path: PathBuf) -> Input {
        // Never two models in memory.
        self.unload();
        log::info!("loading {}", path.display());
        match load_model(&mut *self.engine, &path) {
            Ok(model) => {
                log::info!("loaded {}", path.display());
                self.loaded = Some(Loaded { load, path, model });
                Input::ModelLoaded { load }
            }
            Err(message) => {
                log::error!("{message}");
                Input::ModelLoadFailed { load, message }
            }
        }
    }

    /// Returns `None` if there is nothing to say: the run was released, or the
    /// model failed on a previous segment and this one has no future.
    fn decode(
        &mut self,
        run: RunId,
        segment: SegmentId,
        close_reason: CloseReason,
        data: &RunData,
    ) -> Option<Input> {
        let samples = data.take(segment)?;
        let Loaded { load, model, .. } = self.loaded.as_mut()?;
        let load = *load;
        let message = match contain(|| model.transcribe(&samples, &self.options, data.cancel())) {
            Ok(Ok(text)) => {
                let Matched { text, keyword } = data.matcher().apply(&text, close_reason);
                return Some(Input::SegmentDecoded {
                    run,
                    segment,
                    text,
                    keyword,
                });
            }
            Ok(Err(TranscribeError::Cancelled)) if data.is_released() => return None,
            // Also a cancellation that nobody asked for: without an answer the
            // session would wait forever.
            Ok(Err(error)) => error.to_string(),
            Err(Panicked) => "the engine failed unexpectedly".into(),
        };
        // Reported even if the run was released, because the model is broken
        // for everybody.
        log::error!("{message}");
        self.unload();
        Some(Input::DecodeFailed {
            load,
            run,
            segment,
            message,
        })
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
