//! Executes the effects of the state machine.
//!
//! | Thread | Owns | Can block on |
//! |---|---|---|
//! | control (the caller of [`Daemon::run`]) | [`Machine`], the queues of the others, the configuration | small files: configuration, sizes of the models |
//! | `audio` | microphone, voice detector, segmenter | listing the microphones to choose one, opening and closing it |
//! | `devices` | nothing | listing the microphones for the clients |
//! | `examine`, one for each `local-dict-ai doctor` | nothing | listing the microphones, small files |
//! | `engine` | engine and model | loading, decoding, deleting a model |
//! | `pull`, one for each download | the file being downloaded | network, disk |
//! | `accept` | listener | waiting for clients |
//! | `client`, two for each connection | one half of the connection each | reading, writing |
//!
//! Everything that happens reaches the control thread as a [`Message`]. All
//! queues are unbounded, so that nobody ever waits for a slower thread; what
//! bounds the memory is that the audio waiting for the engine has a cap
//! ([`run::MAX_WAITING_SAMPLES`]) and is freed as soon as its run is released,
//! whatever the engine is doing.
//!
//! The control thread keeps no state of its own about sessions or model: only
//! the channels and buffers that the numbers used by the machine stand for, and
//! what the engine told about the model, which the machine does not need.
//!
//! Whether a model supports the options of a session is known only when it is
//! loaded. A session that turns out to be impossible is refused then: the
//! client gets its [`End`], and for the machine it is a client that is gone.

mod audio;
mod clients;
mod devices;
mod engine;
pub mod examine;
mod models;
mod run;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::io::{self, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Weak};
use std::thread;
use std::time::{Duration, Instant};

use ldict_core::matcher::StopMatcher;
use ldict_core::segmenter::SegmenterConfig;
use ldict_core::session::{ClientId, Effect, Input, Listen, LoadId, Machine, RunId, SessionConfig};
use ldict_engine::{
    AudioSource, Clock, DecodeOptions, DeviceList, Engine, LoadError, ModelTraits, Vad,
};
use ldict_ipc::{Connection, ConnectionWriter, Listener};
use ldict_models::{Model, Store};
use ldict_proto::names::CLI;
use ldict_proto::options::{check_language, check_vocabulary};
use ldict_proto::{
    End, ErrorKind, ListenEvent, ListenRequest, ModelState, Reply, Request, SessionStatus,
    StatusReport, StopReason,
};

use crate::config::{self, Config};
use audio::{AudioCommand, AudioWorker};
use devices::Choice;
use engine::{EngineCommand, EngineWorker};
use examine::Examiner;
use models::{Pull, Refusal};
use run::RunData;

/// How long the shutdown waits for the last replies to be written and for
/// microphone and model to be released.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(2);

/// How long, before that, the shutdown waits for the requests of the clients
/// that are already connected. They write it as soon as they are.
const LAST_REQUESTS: Duration = Duration::from_millis(500);

/// How often a failed attempt to wake up the listener is repeated.
const WAKE_RETRY: Duration = Duration::from_millis(20);

/// The replaceable parts of the daemon.
pub struct Backends {
    pub source: Box<dyn AudioSource>,
    pub vad: Box<dyn Vad>,
    pub engine: Box<dyn Engine>,
    pub clock: Arc<dyn Clock>,
    pub models: Store,
}

/// How the daemon behaves.
#[derive(Debug, Clone)]
pub struct Settings {
    pub session: SessionConfig,
    /// Its `frame_samples` must be the one of [`Backends::vad`].
    pub segmenter: SegmenterConfig,
    /// The language of the sessions that do not choose one, and the terms
    /// added to those of every session.
    pub decode: DecodeOptions,
    /// Where the rest comes from. Of this, the daemon uses the model and the
    /// microphone of the sessions that do not choose one.
    pub config: Config,
    /// Changed by `models default`, and named in the errors that the user can
    /// solve by editing it.
    pub config_file: PathBuf,
    /// A client that takes longer than this to read a message is considered
    /// gone.
    pub write_timeout: Duration,
}

/// Something for the control thread.
enum Message {
    /// A client connected. Followed by its `Request` or by `ClientGone`.
    Connected(ClientId),
    /// A connection carries a request, to be answered on `writer`.
    Request {
        client: ClientId,
        request: Request,
        writer: Box<dyn ConnectionWriter>,
    },
    /// A connection is closed, or not being read.
    ClientGone(ClientId),
    /// The outcome of an effect.
    Input(Input),
    /// The outcome of a load that succeeded.
    ModelLoaded {
        load: LoadId,
        model: LoadedModel,
    },
    /// A reply prepared by another thread.
    Answer {
        client: ClientId,
        reply: Reply,
    },
    /// No client can connect any more, because of an error or because the
    /// daemon is shutting down.
    AcceptEnded(io::Result<()>),
    Shutdown,
}

/// What the engine tells about a model that it loaded.
struct LoadedModel {
    path: PathBuf,
    traits: ModelTraits,
}

/// Asks the daemon to shut down, from any thread.
#[derive(Clone)]
pub struct ShutdownHandle(Sender<Message>);

impl ShutdownHandle {
    /// Has no effect if the daemon has already ended.
    pub fn shut_down(&self) {
        let _ = self.0.send(Message::Shutdown);
    }
}

/// The daemon, not yet running.
pub struct Daemon {
    backends: Backends,
    settings: Settings,
    inbox: Sender<Message>,
    messages: Receiver<Message>,
}

impl Daemon {
    pub fn new(backends: Backends, settings: Settings) -> Self {
        let (inbox, messages) = mpsc::channel();
        Self {
            backends,
            settings,
            inbox,
            messages,
        }
    }

    pub fn shutdown_handle(&self) -> ShutdownHandle {
        ShutdownHandle(self.inbox.clone())
    }

    /// Serves the clients of `listener` until the shutdown.
    ///
    /// `connect` connects to the listener, to wake it up when it is time to
    /// stop. It is called again if it fails.
    ///
    /// # Errors
    ///
    /// If the listener or the system fail.
    pub fn run(
        self,
        listener: Box<dyn Listener>,
        connect: impl FnMut() -> Option<Connection>,
    ) -> io::Result<()> {
        let Self {
            backends,
            settings,
            inbox,
            messages,
        } = self;
        let Backends {
            source,
            vad,
            engine,
            clock,
            models,
        } = backends;

        // Every thread that must end before the process holds a clone.
        let (busy, finished) = mpsc::channel::<()>();

        // The shutdown does not wait for it: there will be nobody to answer.
        let (device_queue, waiting) = mpsc::channel();
        let device_list = source.devices();
        let (list, inbox_) = (device_list.clone(), inbox.clone());
        thread::Builder::new()
            .name("devices".into())
            .spawn(move || devices::answer(&*list, &waiting, &inbox_))?;

        let (audio, commands) = mpsc::channel();
        let worker = AudioWorker::new(source, vad, settings.segmenter.clone(), inbox.clone());
        spawn("audio", &busy, move || worker.run(&commands))?;

        // Now, because later the engine can be busy for long.
        let gpu = engine.device();
        let (engine_queue, commands) = mpsc::channel();
        let worker = EngineWorker::new(engine, models.clone(), inbox.clone());
        spawn("engine", &busy, move || worker.run(&commands))?;

        let stopping = Arc::new(AtomicBool::new(false));
        let (inbox_, stopping_) = (inbox.clone(), stopping.clone());
        spawn("accept", &busy, move || {
            clients::accept(listener, &stopping_, &inbox_);
        })?;

        let mut control = Control {
            machine: Machine::new(settings.session.clone()),
            settings,
            clock,
            models,
            inbox,
            audio,
            engine: engine_queue,
            devices: device_queue,
            device_list,
            gpu,
            accepting: true,
            silent: HashSet::new(),
            clients: HashMap::new(),
            runs: HashMap::new(),
            loaded: None,
            unchecked: None,
            pulls: HashMap::new(),
            busy,
        };
        let outcome = control.serve(&messages);

        stopping.store(true, Ordering::SeqCst);
        control.serve_last_clients(&messages, connect);
        // The other threads end when their queues are empty and closed.
        drop(control);
        if finished.recv_timeout(SHUTDOWN_GRACE) == Err(mpsc::RecvTimeoutError::Timeout) {
            log::warn!("shutting down without waiting for a blocked operation");
        }
        outcome
    }
}

/// Starts a thread for which the shutdown waits: it keeps `busy` for as long
/// as it runs.
fn spawn(name: &str, busy: &Sender<()>, body: impl FnOnce() + Send + 'static) -> io::Result<()> {
    let busy = busy.clone();
    thread::Builder::new().name(name.into()).spawn(move || {
        body();
        drop(busy);
    })?;
    Ok(())
}

/// Native code, or its bindings, panicked. The panic itself has already been
/// logged by the hook.
struct Panicked;

/// Contains the panics of the code that is not ours.
fn contain<T>(operation: impl FnOnce() -> T) -> Result<T, Panicked> {
    // Whatever was being modified is dropped or reset by the callers.
    catch_unwind(AssertUnwindSafe(operation)).map_err(|_| Panicked)
}

/// The control thread.
struct Control {
    machine: Machine,
    settings: Settings,
    clock: Arc<dyn Clock>,
    models: Store,
    /// For the timers and the downloads.
    inbox: Sender<Message>,
    audio: Sender<AudioCommand>,
    engine: Sender<EngineCommand>,
    /// Who waits for the list of the microphones.
    devices: Sender<ClientId>,
    device_list: Arc<dyn DeviceList>,
    /// Where the models run, according to the engine when the daemon started.
    gpu: Result<String, LoadError>,
    /// Clients can still connect.
    accepting: bool,
    /// The connections that have not asked for anything yet.
    silent: HashSet<ClientId>,
    /// The connections that are still waiting for an answer.
    clients: HashMap<ClientId, Sender<Reply>>,
    /// What `OpenAudio` created and `Release` will free.
    runs: HashMap<RunId, Arc<RunData>>,
    /// The last model that was loaded. The machine knows whether it still is.
    loaded: Option<LoadedModel>,
    /// The last session that started before its model was loaded, until it is.
    /// It may be over.
    unchecked: Option<Unchecked>,
    /// The downloads whose thread has not ended, each with who asked for it.
    pulls: HashMap<ClientId, Pull>,
    /// For the threads that write to the clients and those that download.
    busy: Sender<()>,
}

/// A session whose options could not be compared with the model yet.
struct Unchecked {
    client: ClientId,
    model: PathBuf,
    /// Weak, so as not to keep the audio of a session that is over.
    data: Weak<RunData>,
}

impl Control {
    /// Handles messages until the shutdown, included.
    fn serve(&mut self, messages: &Receiver<Message>) -> io::Result<()> {
        loop {
            // `self.inbox` keeps the channel open.
            let Ok(message) = messages.recv() else {
                return Ok(());
            };
            let outcome = match message {
                Message::Shutdown => Ok(()),
                Message::AcceptEnded(outcome) => {
                    self.accepting = false;
                    outcome
                }
                message => {
                    self.handle(message);
                    continue;
                }
            };
            log::info!("shutting down");
            self.input(Input::Shutdown);
            self.pulls.values().for_each(Pull::cancel);
            return outcome;
        }
    }

    /// After the shutdown: answers everybody who managed to connect, and makes
    /// sure that nobody else does.
    fn serve_last_clients(
        &mut self,
        messages: &Receiver<Message>,
        mut connect: impl FnMut() -> Option<Connection>,
    ) {
        let start = Instant::now();
        // Kept open: some listeners skip a client that is already gone.
        let mut last_client = None;
        while self.accepting || !self.silent.is_empty() {
            if self.accepting && last_client.is_none() {
                last_client = connect().and_then(|mut connection| {
                    connection.writer.write_all(clients::NOTHING).ok()?;
                    Some(connection)
                });
            }
            let left = LAST_REQUESTS.saturating_sub(start.elapsed());
            if left.is_zero() {
                break;
            }
            if let Ok(message) = messages.recv_timeout(left.min(WAKE_RETRY)) {
                self.handle(message);
            }
        }
        for message in messages.try_iter() {
            self.handle(message);
        }
        // Those that wait for a download or for the removal of a model.
        let waiting: Vec<ClientId> = self.clients.keys().copied().collect();
        for client in waiting {
            self.reply(client, Refusal::interrupted().into());
        }
    }

    fn handle(&mut self, message: Message) {
        match message {
            Message::Connected(client) => {
                self.silent.insert(client);
            }
            Message::Request {
                client,
                request,
                writer,
            } => {
                self.silent.remove(&client);
                match self.start_writer(client, writer) {
                    Ok(replies) => {
                        self.clients.insert(client, replies);
                        self.request(client, request);
                    }
                    Err(error) => log::error!("client {}: {error}", client.0),
                }
            }
            Message::ClientGone(client) => {
                self.silent.remove(&client);
                self.clients.remove(&client);
                if let Some(pull) = self.pulls.get(&client) {
                    pull.cancel();
                }
                self.input(Input::ClientGone { client });
            }
            Message::Input(input) => self.input(input),
            Message::ModelLoaded { load, model } => {
                self.check_waiting_session(&model);
                self.loaded = Some(model);
                self.input(Input::ModelLoaded { load });
            }
            Message::Answer { client, reply } => self.reply(client, reply),
            Message::AcceptEnded(_) => self.accepting = false,
            Message::Shutdown => {}
        }
    }

    /// Starts the thread that writes to a client. It ends, and closes the
    /// connection, when the returned queue is dropped.
    fn start_writer(
        &self,
        client: ClientId,
        writer: Box<dyn ConnectionWriter>,
    ) -> io::Result<Sender<Reply>> {
        let timeout = self.settings.write_timeout;
        let (replies, queue) = mpsc::channel();
        let inbox = self.inbox.clone();
        spawn("client", &self.busy, move || {
            clients::write(client, writer, timeout, &queue, &inbox);
        })?;
        Ok(replies)
    }

    fn request(&mut self, client: ClientId, request: Request) {
        match request {
            Request::Listen(request) => match self.prepare(client, request) {
                Ok((listen, data)) => self.listen(listen, data),
                Err(refusal) => self.refuse(client, refusal),
            },
            Request::Stop { session_id } => self.input(Input::Stop { client, session_id }),
            Request::Cancel { session_id } => self.input(Input::Cancel { client, session_id }),
            Request::Status => self.reply(client, Reply::Status(self.status())),
            Request::Examine => {
                if let Err(refusal) = self.examine(client) {
                    self.reply(client, refusal.into());
                }
            }
            Request::ListDevices => match self.require_running() {
                // The thread lives as long as the queue.
                Ok(()) => drop(self.devices.send(client)),
                Err(refusal) => self.reply(client, refusal.into()),
            },
            Request::ListModels => {
                let default = self.settings.config.model.as_deref();
                let default = default.and_then(|model| models::known(&self.models, model));
                let reply = models::list(&self.models, default);
                self.reply(client, reply.map_or_else(Into::into, Reply::Models));
            }
            Request::PullModel { id } => {
                if let Err(refusal) = self.pull(client, &id) {
                    self.reply(client, refusal.into());
                }
            }
            Request::RemoveModel { id } => match self.removable(&id) {
                Ok(model) => self.input(Input::RemoveModel {
                    client,
                    model: self.models.path(model),
                }),
                Err(refusal) => self.reply(client, refusal.into()),
            },
            Request::SetDefaultModel { id } => {
                let outcome = self.set_default_model(&id);
                self.reply(client, outcome.map_or_else(Into::into, |()| Reply::Done));
            }
        }
    }

    /// The model of the catalog that a command names.
    fn known(&self, id: &str) -> Result<&'static Model, Refusal> {
        self.models.find(id).ok_or_else(|| {
            Refusal::new(
                ErrorKind::Usage,
                format!("unknown model {id:?}: `{CLI} models list` shows the known ones"),
            )
        })
    }

    /// Refuses what would only be interrupted.
    fn require_running(&self) -> Result<(), Refusal> {
        if self.machine.is_shutting_down() {
            return Err(Refusal::new(
                ErrorKind::DaemonUnreachable,
                "the daemon is shutting down",
            ));
        }
        Ok(())
    }

    /// On another thread, because the audio system may not answer. The shutdown
    /// does not wait for it.
    fn examine(&mut self, client: ClientId) -> Result<(), Refusal> {
        self.require_running()?;
        self.reply(client, Reply::Program(examine::this_program()));
        let examiner = Examiner {
            devices: self.device_list.clone(),
            models: self.models.clone(),
            config_file: self.settings.config_file.clone(),
            running: Some(self.settings.config.clone()),
        };
        let (gpu, inbox) = (self.gpu.clone(), self.inbox.clone());
        thread::Builder::new()
            .name("examine".into())
            .spawn(move || {
                let answer = |reply| {
                    let _ = inbox.send(Message::Answer { client, reply });
                };
                examiner.run(|_| gpu, |check| answer(Reply::Check(check)));
                answer(Reply::Done);
            })
            .map(drop)
            .map_err(|error| Refusal::new(ErrorKind::Internal, error.to_string()))
    }

    fn pull(&mut self, client: ClientId, id: &str) -> Result<(), Refusal> {
        let model = self.known(id)?;
        self.require_running()?;
        let store = self.models.clone();
        let pull = Pull::start(store, model, client, &self.busy, self.inbox.clone())
            .map_err(|error| Refusal::new(ErrorKind::Internal, error.to_string()))?;
        self.pulls.insert(client, pull);
        Ok(())
    }

    /// Whether the model is in use is up to the machine.
    fn removable(&self, id: &str) -> Result<&'static Model, Refusal> {
        let model = self.known(id)?;
        // The lock of the store would tell as well, but only after unloading
        // the model for nothing.
        if self.pulls.values().any(|pull| pull.model.id == model.id) {
            return Err(models::busy(model));
        }
        Ok(model)
    }

    fn set_default_model(&mut self, id: &str) -> Result<(), Refusal> {
        let model = self.known(id)?;
        models::require(&self.models, model)?;
        config::set_model(&self.settings.config_file, model.id).map_err(|error| {
            let error_kind = match error {
                config::SetModelError::Invalid(_) => ErrorKind::Usage,
                config::SetModelError::Io { .. } => ErrorKind::Internal,
            };
            Refusal::new(error_kind, error.to_string())
        })?;
        log::info!("default model: {id}");
        self.settings.config.model = Some(model.id.into());
        Ok(())
    }

    /// The file of the model with this id or, if there is none, this path.
    fn model_file(&self, model: &str) -> Result<PathBuf, Refusal> {
        if let Some(model) = self.models.find(model) {
            models::require(&self.models, model)?;
            return Ok(self.models.path(model));
        }
        let path = Path::new(model);
        if !path.is_absolute() {
            return Err(Refusal::new(
                ErrorKind::Usage,
                format!("neither the id of a model nor an absolute path: {model}"),
            ));
        }
        // One file, one name: the machine compares them.
        let known = self.models.model_at(path);
        Ok(known.map_or_else(|| path.into(), |model| self.models.path(model)))
    }

    /// Answers a `listen` that has not produced any text.
    fn refuse(&mut self, client: ClientId, refusal: Refusal) {
        let end = End {
            text: String::new(),
            reason: refusal.into(),
        };
        self.reply(client, Reply::Event(ListenEvent::End(end)));
    }

    /// The model in memory, if it is this one.
    fn in_memory(&self, path: &Path) -> Option<&ModelTraits> {
        let model = self.loaded.as_ref()?;
        let is_loaded = self.machine.snapshot().model == ModelState::Loaded;
        (is_loaded && model.path == path).then_some(&model.traits)
    }

    /// Compares the options of the session that was waiting for this model
    /// with what the model supports, unless the session is over.
    fn check_waiting_session(&mut self, model: &LoadedModel) {
        let waiting = self
            .unchecked
            .take_if(|waiting| waiting.model == model.path);
        let Some(Unchecked { client, data, .. }) = waiting else {
            return;
        };
        let Some(data) = data.upgrade() else {
            return;
        };
        if let Err(refusal) = require_language(&model.traits, data.options()) {
            self.refuse(client, refusal);
            self.input(Input::ClientGone { client });
        } else {
            self.warn_about_vocabulary(client, &model.traits, data.options());
        }
    }

    fn warn_about_vocabulary(
        &mut self,
        client: ClientId,
        traits: &ModelTraits,
        options: &DecodeOptions,
    ) {
        if !traits.vocabulary && !options.vocabulary.is_empty() {
            let message = "the model does not support a vocabulary, which is ignored".into();
            self.reply(client, Reply::Warning { message });
        }
    }

    /// The options of a session: its own and those of the configuration.
    fn options(&self, request: &mut ListenRequest) -> Result<DecodeOptions, Refusal> {
        let configured = &self.settings.decode;
        let language = request.language.take().or(configured.language.clone());
        let mut vocabulary = std::mem::take(&mut request.vocabulary);
        for term in &configured.vocabulary {
            if !vocabulary.contains(term) {
                vocabulary.push(term.clone());
            }
        }
        language
            .as_deref()
            .map_or(Ok(()), check_language)
            .and_then(|()| check_vocabulary(&vocabulary))
            .map_err(|error| Refusal::new(ErrorKind::Usage, error.to_string()))?;
        Ok(DecodeOptions {
            language,
            vocabulary,
        })
    }

    /// Validates the arguments of a `listen`.
    fn prepare(
        &self,
        client: ClientId,
        mut request: ListenRequest,
    ) -> Result<(Listen, RunData), Refusal> {
        let matcher = StopMatcher::new(&request.stop_keywords, request.keep_keyword)
            .map_err(|error| Refusal::new(ErrorKind::Usage, error.to_string()))?;
        let options = self.options(&mut request)?;
        let model = request
            .model
            .as_ref()
            .or(self.settings.config.model.as_ref());
        let model = model.ok_or_else(|| {
            Refusal::new(
                ErrorKind::ModelUnavailable,
                format!(
                    "no model chosen: use --model, or set `model` in {}, or {}",
                    self.settings.config_file.display(),
                    models::suggestion()
                ),
            )
        })?;
        let model = self.model_file(model)?;
        if let Some(traits) = self.in_memory(&model) {
            require_language(traits, &options)?;
        }
        let choice = |required| move |wanted| Choice { wanted, required };
        let microphone = request.device.map(choice(true));
        let microphone =
            microphone.or_else(|| self.settings.config.device.clone().map(choice(false)));
        let duration = |ms: std::num::NonZeroU64| Duration::from_millis(ms.get());
        let listen = Listen {
            client,
            client_pid: request.client_pid,
            session_id: request.session_id,
            started_at: self.clock.now(),
            model,
            max_duration: request.max_duration_ms.map(duration),
            no_speech_timeout: request.no_speech_timeout_ms.map(duration),
            silence_timeout: request.silence_timeout_ms.map(duration),
        };
        let data = RunData::new(client, matcher, options, microphone);
        Ok((listen, data))
    }

    fn listen(&mut self, listen: Listen, data: RunData) {
        let (client, model) = (listen.client, listen.model.clone());
        let traits = self.in_memory(&model).cloned();
        let description = format!(
            "session {} of process {}, model {}",
            listen.session_id,
            listen.client_pid,
            listen.model.display()
        );
        let effects = self.machine.handle(Input::Listen(listen));
        // The machine does not know matcher and options: they go to the run
        // that this request started, if any.
        let started = effects.iter().find_map(|effect| match effect {
            Effect::OpenAudio { run } => Some(*run),
            _ => None,
        });
        if let Some(run) = started {
            log::info!("run {}: {description}", run.0);
            let data = Arc::new(data);
            match traits {
                Some(traits) => self.warn_about_vocabulary(client, &traits, data.options()),
                None => {
                    self.unchecked = Some(Unchecked {
                        client,
                        model,
                        data: Arc::downgrade(&data),
                    });
                }
            }
            self.runs.insert(run, data);
        }
        self.execute(effects);
    }

    fn status(&self) -> StatusReport {
        let snapshot = self.machine.snapshot();
        StatusReport {
            session: snapshot.session.map(|session| SessionStatus {
                id: session.session_id,
                client_pid: session.client_pid,
                age_ms: self
                    .clock
                    .now()
                    .saturating_sub(session.started_at)
                    .as_millis()
                    .try_into()
                    .unwrap_or(u64::MAX),
            }),
            model: snapshot.model,
            model_device: self
                .loaded
                .as_ref()
                .filter(|_| snapshot.model == ModelState::Loaded)
                .map(|model| model.traits.device.clone()),
        }
    }

    fn input(&mut self, input: Input) {
        let effects = self.machine.handle(input);
        self.execute(effects);
    }

    fn execute(&mut self, effects: Vec<Effect>) {
        for effect in effects {
            match effect {
                Effect::Send { client, event } => self.reply(client, Reply::Event(event)),
                Effect::Reply { client, result } => self.reply(
                    client,
                    match result {
                        Ok(()) => Reply::Done,
                        Err(error_kind) => Reply::Error {
                            error_kind,
                            message: match error_kind {
                                ErrorKind::Busy => "a session is using this model",
                                ErrorKind::DaemonUnreachable => "the daemon is shutting down",
                                _ => "no matching session is in progress",
                            }
                            .into(),
                        },
                    },
                ),

                Effect::OpenAudio { run } => {
                    if let Some(data) = self.runs.get(&run) {
                        self.audio(AudioCommand::Open {
                            run,
                            data: data.clone(),
                            queue: self.audio.clone(),
                        });
                    }
                }
                Effect::StopCapture { run } => self.audio(AudioCommand::Stop { run }),
                Effect::Release { run } => {
                    // Here, and not in the other threads, because they may be
                    // blocked.
                    if let Some(data) = self.runs.remove(&run) {
                        data.release();
                    }
                    self.audio(AudioCommand::Release { run });
                    log::info!("run {}: released", run.0);
                }

                Effect::Decode {
                    run,
                    segment,
                    close_reason,
                } => {
                    if let Some(data) = self.runs.get(&run) {
                        self.engine(EngineCommand::Decode {
                            run,
                            segment,
                            close_reason,
                            data: data.clone(),
                        });
                    }
                }
                Effect::LoadModel { load, model } => {
                    self.engine(EngineCommand::Load { load, model });
                }
                Effect::UnloadModel => self.engine(EngineCommand::Unload),
                Effect::RemoveModel { client, model } => {
                    // Always one of the store: see `request`.
                    if let Some(model) = self.models.model_at(&model) {
                        self.engine(EngineCommand::Remove { client, model });
                    }
                }
                Effect::ArmIdleTimer { idle, after } => {
                    let inbox = self.inbox.clone();
                    let wake = move || {
                        let _ = inbox.send(Message::Input(Input::IdleElapsed { idle }));
                    };
                    let deadline = self.clock.now().saturating_add(after);
                    self.clock.schedule(deadline, Box::new(wake));
                }
            }
        }
    }

    // The workers live as long as their queues: these sends cannot fail.

    fn audio(&self, command: AudioCommand) {
        let _ = self.audio.send(command);
    }

    fn engine(&self, command: EngineCommand) {
        let _ = self.engine.send(command);
    }

    /// Answers a client, if it is still there, and closes its connection after
    /// the last answer.
    fn reply(&mut self, client: ClientId, reply: Reply) {
        let last = match &reply {
            Reply::Event(ListenEvent::Segment { text, .. }) => {
                log::debug!("client {}: segment {text:?}", client.0);
                false
            }
            Reply::Event(ListenEvent::End(end)) => {
                log::info!("client {}: end, {}", client.0, describe(&end.reason));
                true
            }
            Reply::Event(ListenEvent::ModelReady | ListenEvent::Ready { .. })
            | Reply::Warning { .. }
            | Reply::Program(_)
            | Reply::Check(_)
            | Reply::Pull(_) => false,
            Reply::Done
            | Reply::Status(_)
            | Reply::Devices(_)
            | Reply::Models(_)
            | Reply::Error { .. } => true,
        };
        if let Some(replies) = self.clients.get(&client) {
            let _ = replies.send(reply);
        }
        if last {
            self.clients.remove(&client);
            self.pulls.remove(&client);
        }
    }
}

fn require_language(traits: &ModelTraits, options: &DecodeOptions) -> Result<(), Refusal> {
    match (&traits.languages, &options.language) {
        (Some(known), Some(language)) if !known.contains(language) => Err(Refusal::new(
            ErrorKind::ModelUnavailable,
            format!("the model does not support the language {language:?}"),
        )),
        _ => Ok(()),
    }
}

/// For the log: without the keyword, which was dictated.
fn describe(reason: &StopReason) -> String {
    match reason {
        StopReason::Keyword { .. } => "keyword".into(),
        StopReason::Stop => "stop".into(),
        StopReason::Silence => "silence".into(),
        StopReason::NoSpeech => "no speech".into(),
        StopReason::Timeout => "maximum duration".into(),
        StopReason::Error {
            error_kind,
            message,
        } => format!("{error_kind:?}: {message}"),
    }
}
