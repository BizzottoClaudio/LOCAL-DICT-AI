//! Black-box tests: `local-dict-ai-daemon --script <file>` replaces microphone,
//! voice detector, engine and clock with the ones of
//! [`ldict_engine::scripted`].
//!
//! The file is a [`Script`] in JSON. The daemon stays in the foreground and:
//!
//! - writes to stdout one line for each thing worth observing: `listening`,
//!   `listing` the devices, `opening <device>` with the id if one was chosen,
//!   `opened`, `closed`, `load <path>`, `decode <language> <samples> <terms>`
//!   with the vocabulary separated by `|`, `unload`. Listings, loads and
//!   decodes are reported when they start;
//! - reads commands from stdin, one per line: `open <gate>`,
//!   `advance <milliseconds>` for the clock, which is otherwise still,
//!   confirmed by the line `advanced` when the timers have fired,
//!   `devices <JSON>` for those connected from now on, confirmed by the line
//!   `devices`. The end
//!   of stdin asks for a shutdown, so a test that dies does not leave daemons
//!   behind.
//!
//! With `models` in the script, `models pull` downloads a small file from a
//! server of the test. The address cannot be changed in any other way.
//!
//! `local-dict-ai-daemon --wav <file>` replaces only the microphone, with a
//! mono 16 kHz WAV that plays from the start at every session, followed by two
//! seconds of silence, and then stays mute. It obeys the end of stdin and
//! reports `listening`, nothing else.
//!
//! Compiled only with the feature `scripted`, off by default: a daemon that
//! is really used cannot be made to do any of this.

use std::collections::{HashMap, VecDeque};
use std::error::Error;
use std::ffi::OsString;
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::Path;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use ldict_engine::scripted::{
    DecodeStep, Gate, LoadStep, ManualClock, ScriptedDevices, ScriptedEngine, ScriptedSource,
    ScriptedVad, SourceStep, read_wav,
};
use ldict_engine::{
    AudioFault, AudioSink, AudioSource, CPU, CancelToken, Capture, DecodeOptions, DeviceList,
    Engine, Gpu, ListError, LoadError, Model, ModelTraits, OpenError, TranscribeError, Vad,
    VadError,
};
use ldict_models::{CATALOG, Store};
use ldict_proto::{DeviceInfo, InputDevice, Permission, SAMPLE_RATE_HZ};
use serde::Deserialize;

use crate::WRITE_TIMEOUT;
use crate::daemon::{Backends, ShutdownHandle};

/// Duration of a frame of the detector: every step lasts a multiple of it.
const FRAME_MS: usize = 10;
const SAMPLES_PER_MS: usize = SAMPLE_RATE_HZ as usize / 1000;

/// What will happen. Gates are named by the script and start closed.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Script {
    write_timeout_ms: Option<u64>,
    /// One for each attempt to open a microphone, whichever it is; the last one
    /// is repeated.
    sessions: Vec<Session>,
    /// The microphones; without a value there is only one.
    devices: Option<Vec<InputDevice>>,
    /// Holds every list of the microphones.
    list_after: Option<String>,
    /// What the system says of the permission, whatever happens in `sessions`:
    /// `denied`, for example. Without a value it is `authorized`.
    permission: Option<String>,
    /// One for each load; those not listed succeed.
    #[serde(default)]
    loads: Vec<Load>,
    /// One for each decoded segment; those not listed fail.
    #[serde(default)]
    decodes: Vec<Decode>,
    models: Option<Models>,
    /// The names of the GPUs. The first one is the automatic choice.
    #[serde(default)]
    gpus: Vec<String>,
    /// The languages of every model; without a value they ignore it.
    languages: Option<Vec<String>>,
    /// The models do not support a vocabulary.
    #[serde(default)]
    no_vocabulary: bool,
}

/// Where the models are downloaded from. All those of the catalog keep their
/// names and get this size and hash.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Models {
    url: String,
    size: u64,
    sha256: String,
}

impl Models {
    fn replace(self, store: Store) -> Store {
        // The catalog is a constant for everybody else.
        let sha256: &'static str = self.sha256.leak();
        let catalog: Vec<_> = CATALOG
            .iter()
            .map(|model| ldict_models::Model {
                size: self.size,
                sha256,
                ..model.clone()
            })
            .collect();
        store.with_base_url(&self.url).with_catalog(catalog.leak())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Session {
    /// Holds the opening of the microphone.
    open_after: Option<String>,
    open_error: Option<ScriptedOpenError>,
    /// After the last one, the microphone stays open and mute.
    #[serde(default)]
    steps: Vec<Step>,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum ScriptedOpenError {
    Denied,
    NotDetermined,
    Unavailable,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Step {
    /// Milliseconds.
    Speech(usize),
    /// Milliseconds.
    Silence(usize),
    /// Nothing until this gate opens.
    Wait(String),
    Fail(ScriptedFault),
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum ScriptedFault {
    DeviceLost,
    Stalled,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Load {
    after: Option<String>,
    fail: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Decode {
    after: Option<String>,
    #[serde(flatten)]
    outcome: Outcome,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    Text(String),
    Fail(String),
    Panic(String),
}

/// Obeys `--script <file>` or `--wav <file>`, if the arguments start with one
/// of them; otherwise the daemon is a normal one, with the `real` backends.
pub fn load<E: Error + 'static>(
    arguments: &mut dyn Iterator<Item = OsString>,
    models: Store,
    gpu: Gpu,
    real: impl FnOnce(Store, Gpu) -> Result<Backends, E>,
) -> Result<(Backends, Duration, Option<Console>), Box<dyn Error>> {
    match arguments.next() {
        None => return Ok((real(models, gpu)?, WRITE_TIMEOUT, None)),
        Some(argument) if argument == "--script" => {}
        Some(argument) if argument == "--wav" => {
            let file = arguments.next().ok_or("--wav needs a file")?;
            let samples = read_wav(fs::File::open(file)?)?;
            let backends = Backends {
                source: Box::new(ScriptedSource::new([
                    SourceStep::Samples(samples),
                    SourceStep::Silence(2 * SAMPLE_RATE_HZ as usize),
                ])),
                ..real(models, gpu)?
            };
            return Ok((backends, WRITE_TIMEOUT, Some(Console::default())));
        }
        Some(argument) => return Err(format!("unexpected argument: {}", argument.display()).into()),
    }
    let file = arguments.next().ok_or("--script needs a file")?;
    let script: Script = serde_json::from_slice(&fs::read(file)?)?;
    if script.sessions.is_empty() {
        return Err("the script has no sessions".into());
    }
    let write_timeout = script
        .write_timeout_ms
        .map_or(WRITE_TIMEOUT, Duration::from_millis);
    let traits = ModelTraits {
        device: match (&gpu, script.gpus.first()) {
            (Gpu::Auto, Some(first)) => first.clone(),
            (Gpu::Named(name), _) => name.clone(),
            _ => CPU.into(),
        },
        languages: script.languages,
        vocabulary: !script.no_vocabulary,
    };
    let mut gates = Gates::default();
    let clock = Arc::new(ManualClock::new());
    let devices = script
        .devices
        .map_or_else(ScriptedDevices::default, ScriptedDevices::new);
    let backends = Backends {
        source: Box::new(Source {
            sessions: script
                .sessions
                .iter()
                .map(|session| {
                    let gate = session.open_after.as_ref().map(|name| gates.named(name));
                    (gate, session.source(&mut gates).with_devices(&devices))
                })
                .collect(),
            devices: ObservedDevices {
                gate: script.list_after.map(|name| gates.named(&name)),
                devices: devices.clone(),
                permission: match script.permission {
                    None => Permission::Authorized,
                    Some(name) => Permission::parse(&name).ok_or("no such permission")?,
                },
            },
        }),
        vad: Box::new(Detector {
            next: script.sessions.iter().map(Session::vad).collect(),
            current: ScriptedVad::new(frame_samples(), &[]),
        }),
        engine: Box::new(ObservedEngine {
            engine: ScriptedEngine::new(
                script
                    .decodes
                    .into_iter()
                    .map(|step| step.build(&mut gates)),
            )
            .with_traits(traits)
            .with_loads(script.loads.into_iter().map(|step| step.build(&mut gates))),
            gpu,
            gpus: script.gpus,
        }),
        clock: clock.clone(),
        models: match script.models {
            Some(scripted) => scripted.replace(models),
            None => models,
        },
    };
    let console = Console {
        gates,
        clock,
        devices,
    };
    Ok((backends, write_timeout, Some(console)))
}

/// Writes one line to stdout, for the test.
fn observe(line: &str) {
    // The test may have stopped listening.
    let mut stdout = io::stdout().lock();
    let _ = writeln!(stdout, "{line}").and_then(|()| stdout.flush());
}

/// The commands from the test.
#[derive(Default)]
pub struct Console {
    gates: Gates,
    clock: Arc<ManualClock>,
    devices: ScriptedDevices,
}

impl Console {
    /// Reports that the daemon is listening and starts obeying.
    pub fn start(self, shutdown: ShutdownHandle) {
        observe("listening");
        thread::spawn(move || {
            for line in io::stdin().lock().lines().map_while(Result::ok) {
                self.obey(&line);
            }
            shutdown.shut_down();
        });
    }

    /// # Panics
    ///
    /// If the command does not exist: a mistake in the test.
    fn obey(&self, line: &str) {
        match line.split_once(' ') {
            Some(("open", name)) => self.gates.0[name].open(),
            Some(("advance", ms)) => {
                self.clock
                    .advance(Duration::from_millis(ms.parse().expect("a number")));
                observe("advanced");
            }
            Some(("devices", list)) => {
                let list = serde_json::from_str(list).expect("a list of devices");
                self.devices.replace(list);
                observe("devices");
            }
            _ => panic!("unknown command: {line}"),
        }
    }
}

#[derive(Default)]
struct Gates(HashMap<String, Gate>);

impl Gates {
    fn named(&mut self, name: &str) -> Gate {
        self.0.entry(name.to_owned()).or_default().clone()
    }
}

fn frame_samples() -> u32 {
    (FRAME_MS * SAMPLES_PER_MS) as u32
}

impl Session {
    fn source(&self, gates: &mut Gates) -> ScriptedSource {
        match self.open_error {
            Some(ScriptedOpenError::Denied) => {
                return ScriptedSource::failing(OpenError::PermissionDenied);
            }
            Some(ScriptedOpenError::NotDetermined) => {
                return ScriptedSource::failing(OpenError::PermissionNotDetermined);
            }
            Some(ScriptedOpenError::Unavailable) => {
                return ScriptedSource::failing(OpenError::Unavailable("no device".into()));
            }
            None => {}
        }
        ScriptedSource::new(self.steps.iter().map(|step| match step {
            Step::Speech(ms) | Step::Silence(ms) => SourceStep::Silence(ms * SAMPLES_PER_MS),
            Step::Wait(gate) => SourceStep::Wait(gates.named(gate)),
            Step::Fail(ScriptedFault::DeviceLost) => SourceStep::Fail(AudioFault::DeviceLost),
            Step::Fail(ScriptedFault::Stalled) => SourceStep::Fail(AudioFault::Stalled),
        }))
    }

    fn vad(&self) -> ScriptedVad {
        let runs: Vec<(f32, usize)> = self
            .steps
            .iter()
            .filter_map(|step| match step {
                Step::Speech(ms) => Some((1.0, ms / FRAME_MS)),
                Step::Silence(ms) => Some((0.0, ms / FRAME_MS)),
                Step::Wait(_) | Step::Fail(_) => None,
            })
            .collect();
        ScriptedVad::new(frame_samples(), &runs)
    }
}

impl Load {
    fn build(self, gates: &mut Gates) -> LoadStep {
        let step = match self.fail {
            None => LoadStep::succeed(),
            Some(reason) => LoadStep::fail(LoadError::Failed {
                path: "scripted".into(),
                reason,
            }),
        };
        match self.after {
            None => step,
            Some(gate) => step.after(&gates.named(&gate)),
        }
    }
}

impl Decode {
    fn build(self, gates: &mut Gates) -> DecodeStep {
        let step = match self.outcome {
            Outcome::Text(text) => DecodeStep::text(text),
            Outcome::Fail(message) => DecodeStep::fail(message),
            Outcome::Panic(message) => DecodeStep::panic(message),
        };
        match self.after {
            None => step,
            Some(gate) => step.after(&gates.named(&gate)),
        }
    }
}

struct Source {
    /// For each, the gate that holds the opening and the microphone.
    sessions: VecDeque<(Option<Gate>, ScriptedSource)>,
    devices: ObservedDevices,
}

impl AudioSource for Source {
    fn open(
        &mut self,
        device: Option<&str>,
        sink: AudioSink,
    ) -> Result<Box<dyn Capture>, OpenError> {
        observe(format!("opening {}", device.unwrap_or_default()).trim_end());
        if let Some(gate) = &self.sessions[0].0 {
            gate.wait(&CancelToken::new());
        }
        let capture = self.sessions[0].1.open(device, sink);
        if self.sessions.len() > 1 {
            self.sessions.pop_front();
        }
        let capture = capture?;
        observe("opened");
        Ok(Box::new(ObservedCapture {
            device: capture.device().clone(),
            capture: Some(capture),
        }))
    }

    fn devices(&self) -> Arc<dyn DeviceList> {
        Arc::new(self.devices.clone())
    }
}

#[derive(Clone)]
struct ObservedDevices {
    gate: Option<Gate>,
    devices: ScriptedDevices,
    permission: Permission,
}

impl DeviceList for ObservedDevices {
    fn list(&self) -> Result<Vec<InputDevice>, ListError> {
        observe("listing");
        if let Some(gate) = &self.gate {
            gate.wait(&CancelToken::new());
        }
        self.devices.list()
    }

    fn permission(&self) -> Permission {
        self.permission
    }
}

struct ObservedCapture {
    device: DeviceInfo,
    capture: Option<Box<dyn Capture>>,
}

impl Capture for ObservedCapture {
    fn device(&self) -> &DeviceInfo {
        &self.device
    }
}

impl Drop for ObservedCapture {
    fn drop(&mut self) {
        self.capture = None;
        observe("closed");
    }
}

/// Recites the script of the current session. The daemon resets the detector
/// before it opens the microphone, so the two stay aligned.
struct Detector {
    next: VecDeque<ScriptedVad>,
    current: ScriptedVad,
}

impl Vad for Detector {
    fn frame_samples(&self) -> u32 {
        self.current.frame_samples()
    }

    fn feed(&mut self, samples: &[f32]) -> Result<Vec<f32>, VadError> {
        self.current.feed(samples)
    }

    fn reset(&mut self) {
        match self.next.pop_front() {
            Some(next) => self.current = next,
            None => self.current.reset(),
        }
    }
}

struct ObservedEngine {
    engine: ScriptedEngine,
    gpu: Gpu,
    gpus: Vec<String>,
}

impl Engine for ObservedEngine {
    fn load(&mut self, path: &Path) -> Result<Box<dyn Model>, LoadError> {
        observe(&format!("load {}", path.display()));
        self.gpu.find(&self.gpus)?;
        Ok(Box::new(ObservedModel(self.engine.load(path)?)))
    }

    fn device(&self) -> Result<String, LoadError> {
        self.gpu.find(&self.gpus)?;
        self.engine.device()
    }
}

struct ObservedModel(Box<dyn Model>);

impl Model for ObservedModel {
    fn traits(&self) -> ModelTraits {
        self.0.traits()
    }

    fn transcribe(
        &mut self,
        samples: &[f32],
        options: &DecodeOptions,
        cancel: &CancelToken,
    ) -> Result<String, TranscribeError> {
        let language = options.language.as_deref().unwrap_or("-");
        let terms = options.vocabulary.join("|");
        let line = format!("decode {language} {} {terms}", samples.len());
        observe(line.trim_end());
        self.0.transcribe(samples, options, cancel)
    }
}

impl Drop for ObservedModel {
    fn drop(&mut self) {
        observe("unload");
    }
}
