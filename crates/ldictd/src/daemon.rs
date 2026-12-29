//! Executes the effects of the state machine.
//!
//! | Thread | Owns | Can block on |
//! |---|---|---|
//! | control (the caller of [`Daemon::run`]) | [`Machine`], the queues of the others | nothing |
//! | `audio` | microphone, voice detector, segmenter | opening and closing the microphone |
//! | `engine` | engine and model | loading, decoding |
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
//! the channels and buffers that the numbers used by the machine stand for.

mod audio;
mod clients;
mod engine;
mod run;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::io::{self, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use ldict_core::matcher::StopMatcher;
use ldict_core::segmenter::SegmenterConfig;
use ldict_core::session::{ClientId, Effect, Input, Listen, Machine, RunId, SessionConfig};
use ldict_engine::{AudioSource, Clock, DecodeOptions, Engine, Vad};
use ldict_ipc::{Connection, ConnectionWriter, Listener};
use ldict_proto::{
    End, ErrorKind, ListenEvent, ListenRequest, Reply, Request, SessionStatus, StatusReport,
    StopReason,
};

use audio::{AudioCommand, AudioWorker};
use engine::{EngineCommand, EngineWorker};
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
}

/// How the daemon behaves.
#[derive(Debug, Clone)]
pub struct Settings {
    pub session: SessionConfig,
    /// Its `frame_samples` must be the one of [`Backends::vad`].
    pub segmenter: SegmenterConfig,
    pub decode: DecodeOptions,
    /// Model of the sessions that do not choose one.
    pub model: Option<PathBuf>,
    /// Named in the errors that the user can solve by editing it.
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
    /// No client can connect any more, because of an error or because the
    /// daemon is shutting down.
    AcceptEnded(io::Result<()>),
    Shutdown,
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
        } = backends;

        // Every thread that must end before the process holds a clone.
        let (busy, finished) = mpsc::channel::<()>();

        let (audio, commands) = mpsc::channel();
        let worker = AudioWorker::new(source, vad, settings.segmenter.clone(), inbox.clone());
        spawn("audio", &busy, move || worker.run(&commands))?;

        let (engine_queue, commands) = mpsc::channel();
        let worker = EngineWorker::new(engine, settings.decode.clone(), inbox.clone());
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
            inbox,
            audio,
            engine: engine_queue,
            accepting: true,
            silent: HashSet::new(),
            clients: HashMap::new(),
            runs: HashMap::new(),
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
    /// For the timers.
    inbox: Sender<Message>,
    audio: Sender<AudioCommand>,
    engine: Sender<EngineCommand>,
    /// Clients can still connect.
    accepting: bool,
    /// The connections that have not asked for anything yet.
    silent: HashSet<ClientId>,
    /// The connections that are still waiting for an answer.
    clients: HashMap<ClientId, Sender<Reply>>,
    /// What `OpenAudio` created and `Release` will free.
    runs: HashMap<RunId, Arc<RunData>>,
    /// For the threads that write to the clients.
    busy: Sender<()>,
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
                self.input(Input::ClientGone { client });
            }
            Message::Input(input) => self.input(input),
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
                Ok((listen, matcher)) => self.listen(listen, matcher),
                Err(reason) => {
                    let end = End {
                        text: String::new(),
                        reason,
                    };
                    self.reply(client, Reply::Event(ListenEvent::End(end)));
                }
            },
            Request::Stop { session_id } => self.input(Input::Stop { client, session_id }),
            Request::Cancel { session_id } => self.input(Input::Cancel { client, session_id }),
            Request::Status => self.reply(client, Reply::Status(self.status())),
        }
    }

    /// Validates the arguments of a `listen`.
    fn prepare(
        &self,
        client: ClientId,
        request: ListenRequest,
    ) -> Result<(Listen, StopMatcher), StopReason> {
        let refuse = |error_kind, message| StopReason::Error {
            error_kind,
            message,
        };
        let matcher = StopMatcher::new(&request.stop_keywords, request.keep_keyword)
            .map_err(|error| refuse(ErrorKind::Usage, error.to_string()))?;
        let model = match (request.model, &self.settings.model) {
            (Some(model), _) if Path::new(&model).is_absolute() => model.into(),
            (Some(model), _) => {
                return Err(refuse(
                    ErrorKind::Usage,
                    format!("the path of the model is not absolute: {model}"),
                ));
            }
            (None, Some(model)) => model.clone(),
            (None, None) => {
                return Err(refuse(
                    ErrorKind::ModelUnavailable,
                    format!(
                        "no model chosen: use --model or set `model` in {}",
                        self.settings.config_file.display()
                    ),
                ));
            }
        };
        let duration = |ms: std::num::NonZeroU64| Duration::from_millis(ms.get());
        let listen = Listen {
            client,
            client_pid: request.client_pid,
            session_id: request.session_id,
            started_at: self.clock.now(),
            model,
            max_duration: request.max_duration_ms.map(duration),
            no_speech_timeout: request.no_speech_timeout_ms.map(duration),
        };
        Ok((listen, matcher))
    }

    fn listen(&mut self, listen: Listen, matcher: StopMatcher) {
        let description = format!(
            "session {} of process {}, model {}",
            listen.session_id,
            listen.client_pid,
            listen.model.display()
        );
        let effects = self.machine.handle(Input::Listen(listen));
        // The machine does not know the matcher: it goes to the run that this
        // request started, if any.
        let started = effects.iter().find_map(|effect| match effect {
            Effect::OpenAudio { run } => Some(*run),
            _ => None,
        });
        if let Some(run) = started {
            log::info!("run {}: {description}", run.0);
            self.runs.insert(run, Arc::new(RunData::new(matcher)));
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
                            message: "no matching session is in progress".into(),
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
            Reply::Event(ListenEvent::ModelReady | ListenEvent::Ready { .. }) => false,
            Reply::Done | Reply::Status(_) | Reply::Error { .. } => true,
        };
        if let Some(replies) = self.clients.get(&client) {
            let _ = replies.send(reply);
        }
        if last {
            self.clients.remove(&client);
        }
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
