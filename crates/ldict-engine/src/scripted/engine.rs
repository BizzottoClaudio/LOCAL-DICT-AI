use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use super::Gate;
use crate::{
    CPU, CancelToken, DecodeOptions, Engine, LoadError, Model, ModelTraits, TranscribeError, lock,
};

/// An engine that recites texts instead of transcribing.
///
/// Each transcription consumes one [`DecodeStep`]; the script continues across
/// reloads. Each load consumes one [`LoadStep`], and succeeds when there are
/// none left.
#[derive(Debug)]
pub struct ScriptedEngine {
    loads: VecDeque<LoadStep>,
    shared: Arc<Shared>,
}

#[derive(Debug)]
struct Shared {
    traits: ModelTraits,
    decodes: Mutex<VecDeque<DecodeStep>>,
    log: EngineLog,
}

/// Outcome of one load.
#[derive(Debug, Clone)]
pub struct LoadStep {
    gate: Option<Gate>,
    error: Option<LoadError>,
}

impl LoadStep {
    /// The load succeeds.
    pub fn succeed() -> Self {
        Self {
            gate: None,
            error: None,
        }
    }

    /// The load fails.
    pub fn fail(error: LoadError) -> Self {
        Self {
            gate: None,
            error: Some(error),
        }
    }

    /// Holds the outcome until the gate opens.
    pub fn after(mut self, gate: &Gate) -> Self {
        self.gate = Some(gate.clone());
        self
    }
}

/// Outcome of one transcription.
#[derive(Debug, Clone)]
pub struct DecodeStep {
    gate: Option<Gate>,
    outcome: DecodeOutcome,
}

#[derive(Debug, Clone)]
enum DecodeOutcome {
    Text(String),
    Fail(String),
    Panic(String),
}

impl DecodeStep {
    /// The segment contains this text; empty if nothing was heard.
    pub fn text(text: impl Into<String>) -> Self {
        Self::from(DecodeOutcome::Text(text.into()))
    }

    /// The runtime reports an error.
    pub fn fail(message: impl Into<String>) -> Self {
        Self::from(DecodeOutcome::Fail(message.into()))
    }

    /// The runtime panics.
    pub fn panic(message: impl Into<String>) -> Self {
        Self::from(DecodeOutcome::Panic(message.into()))
    }

    /// The runtime hangs until it is cancelled.
    pub fn hang() -> Self {
        Self::text("").after(&Gate::new())
    }

    /// Holds the outcome until the gate opens. Cancellation still works.
    pub fn after(mut self, gate: &Gate) -> Self {
        self.gate = Some(gate.clone());
        self
    }
}

impl From<DecodeOutcome> for DecodeStep {
    fn from(outcome: DecodeOutcome) -> Self {
        Self {
            gate: None,
            outcome,
        }
    }
}

/// What the engine was asked to do, in order. Clones share the log.
#[derive(Debug, Clone, Default)]
pub struct EngineLog(Arc<Mutex<Vec<EngineCall>>>);

impl EngineLog {
    /// The calls so far, each recorded when it starts.
    pub fn calls(&self) -> Vec<EngineCall> {
        lock(&self.0).clone()
    }

    fn push(&self, call: EngineCall) {
        lock(&self.0).push(call);
    }
}

/// One call to the engine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineCall {
    /// [`Engine::load`].
    Load(PathBuf),
    /// [`Model::transcribe`].
    Transcribe {
        /// Length of the segment.
        samples: usize,
        /// Options received.
        options: DecodeOptions,
    },
    /// A model was dropped.
    Unload,
}

impl ScriptedEngine {
    /// An engine whose loads all succeed, with models that run on the CPU and
    /// accept any option.
    pub fn new(decodes: impl IntoIterator<Item = DecodeStep>) -> Self {
        Self {
            loads: VecDeque::new(),
            shared: Arc::new(Shared {
                traits: ModelTraits {
                    device: CPU.into(),
                    languages: None,
                    vocabulary: true,
                },
                decodes: Mutex::new(decodes.into_iter().collect()),
                log: EngineLog::default(),
            }),
        }
    }

    /// Describes the models.
    ///
    /// # Panics
    ///
    /// If a model is already loaded.
    pub fn with_traits(mut self, traits: ModelTraits) -> Self {
        let shared = Arc::get_mut(&mut self.shared).expect("an engine not in use yet");
        shared.traits = traits;
        self
    }

    /// Scripts the first loads.
    pub fn with_loads(mut self, loads: impl IntoIterator<Item = LoadStep>) -> Self {
        self.loads = loads.into_iter().collect();
        self
    }

    /// The log, to be read after the engine has been given away.
    pub fn log(&self) -> EngineLog {
        self.shared.log.clone()
    }
}

impl Engine for ScriptedEngine {
    fn load(&mut self, path: &Path) -> Result<Box<dyn Model>, LoadError> {
        self.shared.log.push(EngineCall::Load(path.into()));
        let step = self.loads.pop_front().unwrap_or_else(LoadStep::succeed);
        if let Some(gate) = step.gate {
            gate.wait(&CancelToken::new());
        }
        match step.error {
            Some(error) => Err(error),
            None => Ok(Box::new(ScriptedModel(self.shared.clone()))),
        }
    }

    fn device(&self) -> Result<String, LoadError> {
        Ok(self.shared.traits.device.clone())
    }
}

struct ScriptedModel(Arc<Shared>);

impl Model for ScriptedModel {
    fn traits(&self) -> ModelTraits {
        self.0.traits.clone()
    }

    /// # Panics
    ///
    /// If the script says so.
    fn transcribe(
        &mut self,
        samples: &[f32],
        options: &DecodeOptions,
        cancel: &CancelToken,
    ) -> Result<String, TranscribeError> {
        self.0.log.push(EngineCall::Transcribe {
            samples: samples.len(),
            options: options.clone(),
        });
        let step = lock(&self.0.decodes)
            .pop_front()
            .unwrap_or_else(|| DecodeStep::fail("the script has no text for this segment"));
        if let Some(gate) = step.gate {
            gate.wait(cancel);
        }
        if cancel.is_cancelled() {
            return Err(TranscribeError::Cancelled);
        }
        match step.outcome {
            DecodeOutcome::Text(text) => Ok(text),
            DecodeOutcome::Fail(message) => Err(TranscribeError::Failed(message)),
            DecodeOutcome::Panic(message) => panic!("{message}"),
        }
    }
}

impl Drop for ScriptedModel {
    fn drop(&mut self) {
        self.0.log.push(EngineCall::Unload);
    }
}

#[cfg(test)]
mod tests {
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::thread;

    use super::*;

    fn transcribe(model: &mut dyn Model) -> Result<String, TranscribeError> {
        model.transcribe(&[0.0; 3], &DecodeOptions::default(), &CancelToken::new())
    }

    #[test]
    fn recites_the_script_across_reloads_and_logs_the_calls() {
        let mut engine = ScriptedEngine::new([DecodeStep::text("uno"), DecodeStep::text("due")]);
        let log = engine.log();
        let italian = DecodeOptions {
            language: Some("it".into()),
            vocabulary: vec!["Rust".into()],
        };

        let mut model = engine.load(Path::new("a.gguf")).unwrap();
        let text = model.transcribe(&[0.0; 5], &italian, &CancelToken::new());
        assert_eq!(text, Ok("uno".into()));
        drop(model);

        let mut model = engine.load(Path::new("b.gguf")).unwrap();
        assert_eq!(transcribe(&mut *model), Ok("due".into()));
        assert!(matches!(
            transcribe(&mut *model),
            Err(TranscribeError::Failed(_))
        ));

        assert_eq!(
            log.calls()[..4],
            [
                EngineCall::Load("a.gguf".into()),
                EngineCall::Transcribe {
                    samples: 5,
                    options: italian
                },
                EngineCall::Unload,
                EngineCall::Load("b.gguf".into()),
            ]
        );
    }

    #[test]
    fn load_fails_as_scripted_then_succeeds() {
        let error = LoadError::NotFound("a.gguf".into());
        let mut engine = ScriptedEngine::new([]).with_loads([LoadStep::fail(error.clone())]);
        assert_eq!(engine.load(Path::new("a.gguf")).err(), Some(error));
        assert!(engine.load(Path::new("a.gguf")).is_ok());
    }

    #[test]
    fn held_load_completes_when_the_gate_opens() {
        let gate = Gate::new();
        let mut engine = ScriptedEngine::new([]).with_loads([LoadStep::succeed().after(&gate)]);
        let loading = thread::spawn(move || engine.load(Path::new("a.gguf")).is_ok());
        gate.open();
        assert!(loading.join().unwrap());
    }

    #[test]
    fn fails_and_panics_as_scripted() {
        let mut engine = ScriptedEngine::new([
            DecodeStep::fail("out of memory"),
            DecodeStep::panic("scripted panic"),
            DecodeStep::text("still here"),
        ]);
        let mut model = engine.load(Path::new("a.gguf")).unwrap();
        assert_eq!(
            transcribe(&mut *model),
            Err(TranscribeError::Failed("out of memory".into()))
        );
        let panic = catch_unwind(AssertUnwindSafe(|| transcribe(&mut *model))).unwrap_err();
        assert_eq!(
            panic.downcast_ref::<String>().map(String::as_str),
            Some("scripted panic")
        );
        assert_eq!(transcribe(&mut *model), Ok("still here".into()));
    }

    #[test]
    fn hang_ends_with_the_cancellation() {
        let mut engine = ScriptedEngine::new([DecodeStep::hang(), DecodeStep::text("next")]);
        let mut model = engine.load(Path::new("a.gguf")).unwrap();
        let cancel = CancelToken::new();
        let hanging = {
            let cancel = cancel.clone();
            thread::spawn(move || {
                let result = model.transcribe(&[], &DecodeOptions::default(), &cancel);
                (result, model)
            })
        };
        cancel.cancel();
        let (result, mut model) = hanging.join().unwrap();
        assert_eq!(result, Err(TranscribeError::Cancelled));
        assert_eq!(transcribe(&mut *model), Ok("next".into()));
    }

    #[test]
    fn held_text_arrives_when_the_gate_opens() {
        let gate = Gate::new();
        let mut engine = ScriptedEngine::new([DecodeStep::text("tardi").after(&gate)]);
        let mut model = engine.load(Path::new("a.gguf")).unwrap();
        let decoding = thread::spawn(move || transcribe(&mut *model));
        gate.open();
        assert_eq!(decoding.join().unwrap(), Ok("tardi".into()));
    }
}
