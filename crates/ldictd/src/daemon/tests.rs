//! The daemon with the in-memory transport: what the black-box tests in
//! `tests/` cannot provoke from outside.

use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::atomic::AtomicUsize;
use std::thread::JoinHandle;

use ldict_engine::scripted::{
    DecodeStep, EngineCall, EngineLog, Gate, LoadStep, ManualClock, ScriptedEngine, ScriptedSource,
    ScriptedVad, SourceProbe, SourceStep,
};
use ldict_engine::{
    AudioSink, CPU, CancelToken, Capture, DeviceList, LoadError, Model as Loadable, OpenError,
    TranscribeError, VadError,
};
use ldict_ipc::memory::MemoryTransport;
use ldict_ipc::{Connection, Transport};
use ldict_proto::codec::{Decoder, encode};
use ldict_proto::{DeviceInfo, ExitCode, ModelState, SessionId};

use super::*;

/// 100 ms.
const FRAME: u32 = 1_600;
const MODEL: &str = if cfg!(windows) {
    r"C:\model.gguf"
} else {
    "/model.gguf"
};

/// Only bounds how long a broken test takes to fail.
const DEADLINE: Duration = Duration::from_secs(10);

/// Frames of audio.
fn audio(frames: usize) -> SourceStep {
    SourceStep::Silence(frames * FRAME as usize)
}

/// A running daemon.
struct Running {
    transport: MemoryTransport,
    shutdown: ShutdownHandle,
    clock: Arc<ManualClock>,
    thread: JoinHandle<io::Result<()>>,
}

impl Running {
    /// One second of speech, a pause, then whatever comes `after` it.
    fn dictating(engine: ScriptedEngine, after: &[SourceStep]) -> (Self, SourceProbe, EngineLog) {
        let source = ScriptedSource::new([audio(20)].into_iter().chain(after.iter().cloned()));
        let (probe, log) = (source.probe(), engine.log());
        let vad = ScriptedVad::new(FRAME, &[(1.0, 10), (0.0, 10), (1.0, 10)]);
        let daemon = Self::start(Box::new(source), Box::new(vad), Box::new(engine), |_| ());
        (daemon, probe, log)
    }

    fn start(
        source: Box<dyn AudioSource>,
        vad: Box<dyn Vad>,
        engine: Box<dyn Engine>,
        adjust: impl FnOnce(&mut Settings),
    ) -> Self {
        let models = Store::new("no-models");
        Self::start_on(|listener| listener, source, vad, engine, models, adjust)
    }

    /// With a microphone that hears nothing.
    fn with_models(directory: &Path, catalog: &[Model], engine: Box<dyn Engine>) -> Self {
        Self::start_on(
            |listener| listener,
            Box::new(ScriptedSource::new([audio(1)])),
            Box::new(ScriptedVad::new(FRAME, &[])),
            engine,
            Store::new(directory).with_catalog(catalog.to_vec().leak()),
            |settings| {
                settings.config.model = Some(catalog[0].id.into());
                settings.write_timeout = Duration::from_millis(50);
            },
        )
    }

    fn start_on(
        listener: impl FnOnce(Box<dyn Listener>) -> Box<dyn Listener>,
        source: Box<dyn AudioSource>,
        vad: Box<dyn Vad>,
        engine: Box<dyn Engine>,
        models: Store,
        adjust: impl FnOnce(&mut Settings),
    ) -> Self {
        let clock = Arc::new(ManualClock::new());
        let mut settings = Settings {
            session: SessionConfig::default(),
            segmenter: SegmenterConfig::new(FRAME),
            decode: DecodeOptions::default(),
            config: Config {
                model: Some(MODEL.into()),
                ..Config::default()
            },
            config_file: "config.toml".into(),
            write_timeout: Duration::from_secs(60),
        };
        adjust(&mut settings);
        let backends = Backends {
            source,
            vad,
            engine,
            clock: clock.clone(),
            models,
        };
        let transport = MemoryTransport::with_capacity(512);
        let listener = listener(transport.bind().unwrap());
        let daemon = Daemon::new(backends, settings);
        let shutdown = daemon.shutdown_handle();
        let waker = transport.clone();
        let thread =
            thread::spawn(move || daemon.run(listener, || waker.connect(Duration::ZERO).ok()));
        Self {
            transport,
            shutdown,
            clock,
            thread,
        }
    }

    fn send(&self, line: &[u8]) -> Client {
        let mut client = Client {
            connection: self.transport.connect(Duration::ZERO).unwrap(),
            decoder: Decoder::new(),
            pending: Vec::new().into_iter(),
        };
        client.send(line);
        client
    }

    fn request(&self, request: &Request) -> Client {
        self.send(&encode(request))
    }

    fn listen(&self) -> Client {
        self.listen_with(|_| ())
    }

    fn listen_with(&self, adjust: impl FnOnce(&mut ListenRequest)) -> Client {
        let mut request = listen_request();
        adjust(&mut request);
        self.request(&Request::Listen(request))
    }

    fn status(&self) -> StatusReport {
        match self.request(&Request::Status).next() {
            Some(Reply::Status(status)) => status,
            other => panic!("not a status: {other:?}"),
        }
    }

    fn cancel(&self) {
        let reply = self.request(&Request::Cancel { session_id: None }).next();
        assert_eq!(reply, Some(Reply::Done));
    }

    fn stop_session(&self) {
        let reply = self.request(&Request::Stop { session_id: None }).next();
        assert_eq!(reply, Some(Reply::Done));
    }

    fn stop(self) {
        self.shutdown.shut_down();
        self.thread.join().unwrap().unwrap();
    }
}

fn listen_request() -> ListenRequest {
    ListenRequest {
        session_id: SessionId("test".into()),
        client_pid: 7,
        stop_keywords: vec!["fine dettatura".into()],
        keep_keyword: false,
        device: None,
        model: None,
        language: None,
        vocabulary: Vec::new(),
        max_duration_ms: None,
        no_speech_timeout_ms: None,
        silence_timeout_ms: None,
    }
}

/// Iterates over the replies until the daemon closes the connection.
struct Client {
    connection: Connection,
    decoder: Decoder<Reply>,
    pending: std::vec::IntoIter<Result<Reply, ldict_proto::codec::DecodeError>>,
}

impl Iterator for Client {
    type Item = Reply;

    fn next(&mut self) -> Option<Reply> {
        loop {
            if let Some(reply) = self.pending.next() {
                return Some(reply.unwrap());
            }
            let mut buffer = [0; 100];
            let count = self.connection.reader.read(&mut buffer).unwrap();
            if count == 0 {
                return None;
            }
            self.pending = self.decoder.feed(&buffer[..count]).into_iter();
        }
    }
}

impl Client {
    fn send(&mut self, line: &[u8]) {
        self.connection.writer.write_all(line).unwrap();
    }

    /// Reads up to the first segment, included.
    fn segment(&mut self) {
        self.find(|reply| matches!(reply, Reply::Event(ListenEvent::Segment { .. })))
            .expect("a segment");
    }

    /// The final event, and the exit code it leads to.
    fn end(self) -> (End, ExitCode) {
        let (last, received) = mpsc::channel();
        thread::spawn(move || last.send(self.last()));
        let last = received.recv_timeout(DEADLINE).expect("an answer in time");
        let Some(Reply::Event(ListenEvent::End(end))) = last else {
            panic!("the session has no end: {last:?}");
        };
        let code = end.exit_code();
        (end, code)
    }
}

/// Polls something that another thread is about to do.
fn eventually(condition: impl Fn() -> bool) {
    for _ in 0..2_000 {
        if condition() {
            return;
        }
        thread::sleep(Duration::from_millis(5));
    }
    panic!("it never happened");
}

#[test]
fn keyword_ends_the_session_and_the_model_stays_loaded() {
    let engine = ScriptedEngine::new([
        DecodeStep::text("Ciao a tutti. Fine dettatura."),
        DecodeStep::text("Fine dettatura."),
    ]);
    let (daemon, microphone, log) = Running::dictating(engine, &[]);

    let (end, code) = daemon.listen().end();
    assert_eq!((&*end.text, code), ("Ciao a tutti.", ExitCode::Success));
    let (end, code) = daemon.listen().end();
    assert_eq!((&*end.text, code), ("", ExitCode::Success));

    eventually(|| !microphone.is_open());
    assert_eq!(microphone.times_opened(), 2);
    let status = daemon.status();
    assert_eq!((status.session, status.model), (None, ModelState::Loaded));
    let loads = log.calls();
    let loads = loads.iter().filter(|c| matches!(c, EngineCall::Load(_)));
    assert_eq!(loads.count(), 1);
    daemon.stop();
}

#[test]
fn status_describes_the_session_and_its_age() {
    let (daemon, _, _) = Running::dictating(ScriptedEngine::new([DecodeStep::hang()]), &[]);
    let mut client = daemon.listen();
    client.next().unwrap();
    daemon.clock.advance(Duration::from_millis(1_500));
    let session = daemon.status().session.unwrap();
    assert_eq!(session.id.0, "test");
    assert_eq!((session.client_pid, session.age_ms), (7, 1_500));
    daemon.cancel();
    daemon.stop();
}

#[test]
fn unusable_model_choices_are_refused_without_opening_the_microphone() {
    let source = ScriptedSource::new([]);
    let microphone = source.probe();
    let daemon = Running::start(
        Box::new(source),
        Box::new(ScriptedVad::new(FRAME, &[])),
        Box::new(ScriptedEngine::new([])),
        |settings| settings.config.model = None,
    );
    let (end, code) = daemon.listen().end();
    assert_eq!(code, ExitCode::Model);
    let StopReason::Error { message, .. } = end.reason else {
        panic!("not an error");
    };
    assert!(message.contains("config.toml"), "{message}");

    let relative = daemon.listen_with(|request| request.model = Some("model.gguf".into()));
    assert_eq!(relative.end().1, ExitCode::Usage);
    let mute = daemon.listen_with(|request| request.stop_keywords = vec!["…".into()]);
    assert_eq!(mute.end().1, ExitCode::Usage);
    assert_eq!(microphone.times_opened(), 0);
    daemon.stop();
}

#[test]
fn unreadable_requests_are_refused_as_a_protocol_mismatch() {
    let (daemon, _, _) = Running::dictating(ScriptedEngine::new([]), &[]);
    for line in [
        &b"{\"v\":999,\"body\":{\"command\":\"status\"}}\n"[..],
        b"GET / HTTP/1.1\r\n",
        b"\xff\xfe\n",
    ] {
        let replies: Vec<Reply> = daemon.send(line).collect();
        assert!(
            matches!(
                &replies[..],
                [Reply::Error {
                    error_kind: ErrorKind::ProtocolMismatch,
                    ..
                }]
            ),
            "{replies:?}"
        );
    }
    daemon.stop();
}

#[test]
fn idle_model_is_unloaded_by_the_clock() {
    let engine = ScriptedEngine::new([DecodeStep::text("fine dettatura")]);
    let (daemon, _, log) = Running::dictating(engine, &[]);
    daemon.listen().end();
    // The timer is armed after the end is sent: the answer comes later still.
    daemon.status();
    daemon.clock.advance(Duration::from_secs(60 * 60 - 1));
    assert_eq!(daemon.status().model, ModelState::Loaded);
    daemon.clock.advance(Duration::from_secs(1));
    assert_eq!(daemon.status().model, ModelState::Unloaded);
    eventually(|| log.calls().last() == Some(&EngineCall::Unload));
    daemon.stop();
}

#[test]
fn session_that_starts_as_the_model_expires_loads_it_again() {
    let engine = ScriptedEngine::new([
        DecodeStep::text("fine dettatura"),
        DecodeStep::text("Di nuovo. Fine dettatura."),
    ]);
    let (daemon, _, log) = Running::dictating(engine, &[]);
    daemon.listen().end();
    daemon.status();
    daemon.clock.advance(Duration::from_secs(60 * 60));
    // The engine may not have unloaded it yet.
    let (end, code) = daemon.listen().end();
    assert_eq!((&*end.text, code), ("Di nuovo.", ExitCode::Success));
    let mut calls = log.calls();
    calls.retain(|call| !matches!(call, EngineCall::Transcribe { .. }));
    assert_eq!(
        calls,
        [
            EngineCall::Load(MODEL.into()),
            EngineCall::Unload,
            EngineCall::Load(MODEL.into()),
        ]
    );
    daemon.stop();
}

#[test]
fn idle_time_starts_when_a_load_without_a_session_ends() {
    const HOUR: Duration = Duration::from_secs(60 * 60);
    let gate = Gate::new();
    let engine = ScriptedEngine::new([]).with_loads([LoadStep::succeed().after(&gate)]);
    let (daemon, _, _) = Running::dictating(engine, &[]);
    let mut session = daemon.listen();
    // Accepted: another connection could be served before it.
    session.next().unwrap();
    daemon.cancel();
    assert_eq!(session.end().1, ExitCode::Cancelled);
    daemon.clock.advance(10 * HOUR);
    assert_eq!(daemon.status().model, ModelState::Loading);

    gate.open();
    eventually(|| daemon.status().model == ModelState::Loaded);
    daemon.clock.advance(HOUR - Duration::from_secs(1));
    assert_eq!(daemon.status().model, ModelState::Loaded);
    daemon.clock.advance(Duration::from_secs(1));
    assert_eq!(daemon.status().model, ModelState::Unloaded);
    daemon.stop();
}

#[test]
fn capture_and_control_go_on_while_a_load_never_ends() {
    let engine = ScriptedEngine::new([]).with_loads([LoadStep::succeed().after(&Gate::new())]);
    let (daemon, microphone, _) = Running::dictating(engine, &[]);
    for session in 1..=3 {
        let mut client = daemon.listen();
        assert!(matches!(
            client.next(),
            Some(Reply::Event(ListenEvent::Ready { .. }))
        ));
        assert_eq!(daemon.status().model, ModelState::Loading);
        daemon.cancel();
        assert_eq!(client.end().1, ExitCode::Cancelled);
        eventually(|| !microphone.is_open());
        assert_eq!(microphone.times_opened(), session);
    }
    // The shutdown does not wait for the load either, beyond its grace.
    daemon.stop();
}

#[test]
fn a_session_too_far_behind_the_engine_ends_as_an_audio_fault() {
    let gate = Gate::new();
    let frames = run::MAX_WAITING_SAMPLES / FRAME as usize + 100;
    let engine = ScriptedEngine::new(vec![DecodeStep::text("parole"); 100])
        .with_loads([LoadStep::succeed().after(&gate)]);
    let source = ScriptedSource::new([audio(frames), audio(frames)]);
    let microphone = source.probe();
    let vad = ScriptedVad::new(FRAME, &[(1.0, 2 * frames)]);
    let daemon = Running::start(
        Box::new(source.with_block(FRAME as usize)),
        Box::new(vad),
        Box::new(engine),
        |settings| settings.session.default_max_duration = Duration::from_secs(1_000_000),
    );
    let client = daemon.listen();
    eventually(|| microphone.times_opened() == 1 && !microphone.is_open());
    // What was captured is not lost.
    gate.open();
    let (end, code) = client.end();
    assert_eq!(code, ExitCode::AudioFault);
    assert!(end.text.starts_with("parole parole"), "{}", end.text);
    daemon.stop();
}

/// A detector that works for a while.
struct Faulty {
    vad: ScriptedVad,
    calls_left: usize,
    panics: bool,
}

impl Vad for Faulty {
    fn frame_samples(&self) -> u32 {
        self.vad.frame_samples()
    }

    fn feed(&mut self, samples: &[f32]) -> Result<Vec<f32>, VadError> {
        if self.calls_left == 0 {
            assert!(!self.panics, "scripted panic");
            return Err(VadError("scripted failure".into()));
        }
        self.calls_left -= 1;
        self.vad.feed(samples)
    }

    fn reset(&mut self) {
        self.vad.reset();
    }
}

#[test]
fn failed_voice_detection_returns_the_text_so_far() {
    for panics in [false, true] {
        let source = ScriptedSource::new([audio(100)]).with_block(FRAME as usize);
        let microphone = source.probe();
        let vad = Faulty {
            vad: ScriptedVad::new(FRAME, &[(1.0, 5), (0.0, 10), (1.0, 50)]),
            calls_left: 20,
            panics,
        };
        let engine = ScriptedEngine::new([DecodeStep::text("uno"), DecodeStep::text("due")]);
        let daemon = Running::start(Box::new(source), Box::new(vad), Box::new(engine), |_| ());
        let (end, code) = daemon.listen().end();
        assert_eq!((&*end.text, code), ("uno due", ExitCode::AudioFault));
        eventually(|| !microphone.is_open());
        assert_eq!(daemon.status().session, None);
        daemon.stop();
    }
}

/// An engine whose first model breaks when it is cancelled, instead of
/// reporting a cancellation.
struct Fragile {
    inner: ScriptedEngine,
    fragile: bool,
}

struct FragileModel(Box<dyn Loadable>);

impl Engine for Fragile {
    fn load(&mut self, path: &Path) -> Result<Box<dyn Loadable>, LoadError> {
        let model = self.inner.load(path)?;
        if std::mem::take(&mut self.fragile) {
            return Ok(Box::new(FragileModel(model)));
        }
        Ok(model)
    }

    fn device(&self) -> Result<String, LoadError> {
        self.inner.device()
    }
}

impl Loadable for FragileModel {
    fn traits(&self) -> ModelTraits {
        self.0.traits()
    }

    fn transcribe(
        &mut self,
        samples: &[f32],
        options: &DecodeOptions,
        cancel: &CancelToken,
    ) -> Result<String, TranscribeError> {
        let outcome = self.0.transcribe(samples, options, cancel);
        assert!(outcome.is_ok(), "scripted panic");
        outcome
    }
}

#[test]
fn model_broken_by_a_cancellation_is_not_used_again() {
    let inner = ScriptedEngine::new([DecodeStep::hang(), DecodeStep::text("fine dettatura")]);
    let log = inner.log();
    let engine = Fragile {
        inner,
        fragile: true,
    };
    let daemon = Running::start(
        Box::new(ScriptedSource::new([audio(20)])),
        Box::new(ScriptedVad::new(FRAME, &[(1.0, 10)])),
        Box::new(engine),
        |_| (),
    );
    let hanging = daemon.listen();
    let is_decode = |call: &EngineCall| matches!(call, EngineCall::Transcribe { .. });
    eventually(|| log.calls().iter().any(is_decode));
    daemon.cancel();
    assert_eq!(hanging.end().1, ExitCode::Cancelled);
    eventually(|| daemon.status().model == ModelState::Unloaded);

    assert_eq!(daemon.listen().end().1, ExitCode::Success);
    let calls: Vec<EngineCall> = log.calls().into_iter().filter(|c| !is_decode(c)).collect();
    assert_eq!(
        calls,
        [
            EngineCall::Load(MODEL.into()),
            EngineCall::Unload,
            EngineCall::Load(MODEL.into()),
        ]
    );
    daemon.stop();
}

#[test]
fn shutdown_returns_the_partial_text_and_closes_everything() {
    let gate = Gate::new();
    let engine = ScriptedEngine::new([DecodeStep::text("prima parte")]);
    let (daemon, microphone, log) = Running::dictating(engine, &[SourceStep::Wait(gate)]);
    let mut client = daemon.listen();
    client.segment();
    let transport = daemon.transport.clone();
    daemon.stop();

    let (end, code) = client.end();
    assert_eq!((&*end.text, code), ("prima parte", ExitCode::Internal));
    assert!(!microphone.is_open());
    assert_eq!(log.calls().last(), Some(&EngineCall::Unload));
    assert!(transport.connect(Duration::ZERO).is_err());
}

#[test]
fn silent_connections_do_not_hold_the_shutdown() {
    let (daemon, _, _) = Running::dictating(ScriptedEngine::new([]), &[]);
    let _silent = daemon.send(b"");
    let _incomplete = daemon.send(b"{\"v\":");
    daemon.status();
    let start = std::time::Instant::now();
    daemon.stop();
    assert!(start.elapsed() < SHUTDOWN_GRACE);
}

/// A microphone that is not in a hurry, or worse. It refuses to be opened
/// before the previous capture is closed.
struct Stubborn {
    inner: ScriptedSource,
    /// Calls to `open`, successful or not.
    attempts: Arc<AtomicUsize>,
    /// Holds the first opening.
    opening: Option<Gate>,
    /// What happens when the first capture is closed.
    closing: Option<Closing>,
}

enum Closing {
    Panics,
    Waits(Gate),
}

struct StubbornCapture {
    inner: Box<dyn Capture>,
    closing: Option<Closing>,
}

impl Stubborn {
    /// Every session hears one second of speech and a pause.
    fn new() -> Self {
        Self {
            inner: ScriptedSource::new([audio(20)]),
            attempts: Arc::default(),
            opening: None,
            closing: None,
        }
    }

    /// A daemon with this microphone. The first session hears "testo
    /// dettato", the second one the keyword.
    fn start(self) -> Running {
        Running::start(
            Box::new(self),
            Box::new(ScriptedVad::new(FRAME, &[(1.0, 10)])),
            Box::new(ScriptedEngine::new([
                DecodeStep::text("testo dettato"),
                DecodeStep::text("fine dettatura"),
            ])),
            |_| (),
        )
    }
}

impl AudioSource for Stubborn {
    fn open(
        &mut self,
        device: Option<&str>,
        sink: AudioSink,
    ) -> Result<Box<dyn Capture>, OpenError> {
        self.attempts.fetch_add(1, Ordering::SeqCst);
        if let Some(gate) = self.opening.take() {
            gate.wait(&CancelToken::new());
        }
        assert!(!self.inner.probe().is_open(), "two captures at once");
        Ok(Box::new(StubbornCapture {
            inner: self.inner.open(device, sink)?,
            closing: self.closing.take(),
        }))
    }

    fn devices(&self) -> Arc<dyn DeviceList> {
        self.inner.devices()
    }
}

impl Capture for StubbornCapture {
    fn device(&self) -> &DeviceInfo {
        self.inner.device()
    }
}

impl Drop for StubbornCapture {
    fn drop(&mut self) {
        match &self.closing {
            None => {}
            // The device itself is closed all the same.
            Some(Closing::Panics) => panic!("scripted panic"),
            Some(Closing::Waits(gate)) => {
                gate.wait(&CancelToken::new());
            }
        }
    }
}

#[test]
fn panic_while_closing_the_microphone_does_not_affect_the_next_session() {
    for stops in [false, true] {
        let microphone = Stubborn {
            closing: Some(Closing::Panics),
            ..Stubborn::new()
        };
        let daemon = microphone.start();
        let mut client = daemon.listen();
        client.segment();
        if stops {
            daemon.stop_session();
            let (end, code) = client.end();
            assert_eq!((&*end.text, code), ("testo dettato", ExitCode::Success));
        } else {
            daemon.cancel();
            assert_eq!(client.end().1, ExitCode::Cancelled);
        }
        assert_eq!(daemon.listen().end().1, ExitCode::Success);
        daemon.stop();
    }
}

#[test]
fn panic_while_closing_a_broken_microphone_does_not_affect_the_next_session() {
    let fault = SourceStep::Fail(ldict_engine::AudioFault::DeviceLost);
    let microphone = Stubborn {
        inner: ScriptedSource::new([audio(20), fault]),
        closing: Some(Closing::Panics),
        ..Stubborn::new()
    };
    let daemon = microphone.start();
    let (end, code) = daemon.listen().end();
    assert_eq!((&*end.text, code), ("testo dettato", ExitCode::AudioFault));
    // The keyword of the second session comes before its fault, or after.
    let (end, _) = daemon.listen().end();
    assert_eq!(end.text, "");
    assert!(matches!(end.reason, StopReason::Keyword { .. }), "{end:?}");
    daemon.stop();
}

#[test]
fn slow_closing_of_the_microphone_holds_the_next_opening_but_not_the_text() {
    let gate = Gate::new();
    let microphone = Stubborn {
        closing: Some(Closing::Waits(gate.clone())),
        ..Stubborn::new()
    };
    let (probe, attempts) = (microphone.inner.probe(), microphone.attempts.clone());
    let daemon = microphone.start();
    let mut client = daemon.listen();
    client.segment();
    daemon.stop_session();
    let (end, code) = client.end();
    assert_eq!((&*end.text, code), ("testo dettato", ExitCode::Success));

    let mut next = daemon.listen();
    assert_eq!(next.next(), Some(Reply::Event(ListenEvent::ModelReady)));
    // Accepted, but the first microphone is still closing.
    assert!(probe.is_open());
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
    gate.open();
    assert_eq!(next.end().1, ExitCode::Success);
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
    daemon.stop();
}

#[test]
fn session_cancelled_before_the_opening_does_not_open_the_microphone() {
    let gate = Gate::new();
    let microphone = Stubborn {
        opening: Some(gate.clone()),
        ..Stubborn::new()
    };
    let attempts = microphone.attempts.clone();
    let daemon = microphone.start();
    let first = daemon.listen();
    eventually(|| attempts.load(Ordering::SeqCst) == 1);
    daemon.cancel();
    assert_eq!(first.end().1, ExitCode::Cancelled);
    // Its turn to open never comes before the cancellation.
    let mut second = daemon.listen();
    // Accepted: another connection could be served before it.
    second.next().unwrap();
    daemon.cancel();
    assert_eq!(second.end().1, ExitCode::Cancelled);

    let mut third = daemon.listen();
    gate.open();
    third.segment();
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
    daemon.cancel();
    daemon.stop();
}

/// Asserts that the session was refused as never started, because of the
/// shutdown.
fn assert_unavailable(client: Client) {
    let (end, code) = client.end();
    let StopReason::Error { error_kind, .. } = end.reason else {
        panic!("not an error: {end:?}");
    };
    assert_eq!(error_kind, ErrorKind::DaemonUnreachable);
    assert_eq!((&*end.text, code), ("", ExitCode::Unavailable));
}

/// A daemon with a session in progress, whose end tells that the shutdown has
/// begun.
fn with_a_session(
    listener: impl FnOnce(Box<dyn Listener>) -> Box<dyn Listener>,
) -> (Running, Client) {
    let daemon = Running::start_on(
        listener,
        Box::new(ScriptedSource::new([audio(20)])),
        Box::new(ScriptedVad::new(FRAME, &[(1.0, 10)])),
        Box::new(ScriptedEngine::new([DecodeStep::text("prima parte")])),
        Store::new("no-models"),
        |_| (),
    );
    let mut client = daemon.listen();
    client.segment();
    (daemon, client)
}

fn assert_interrupted(client: Client) {
    let (end, code) = client.end();
    assert_eq!((&*end.text, code), ("prima parte", ExitCode::Internal));
}

#[test]
fn listen_that_arrives_during_the_shutdown_is_refused_as_not_started() {
    let (daemon, session) = with_a_session(|listener| listener);
    let mut late = daemon.send(b"");
    // Accepted after the other: now both are.
    daemon.status();
    daemon.shutdown.shut_down();
    assert_interrupted(session);
    late.send(&encode(&Request::Listen(listen_request())));
    assert_unavailable(late);
    daemon.stop();
}

/// Hands over its next client only when the gate opens, if it is held.
struct Slow {
    inner: Box<dyn Listener>,
    held: Arc<AtomicBool>,
    gate: Gate,
}

impl Listener for Slow {
    fn accept(&mut self) -> io::Result<Connection> {
        let connection = self.inner.accept()?;
        if self.held.load(Ordering::SeqCst) {
            self.gate.wait(&CancelToken::new());
        }
        Ok(connection)
    }
}

#[test]
fn clients_in_the_queue_at_the_shutdown_get_an_answer() {
    let (held, gate) = (Arc::new(AtomicBool::new(false)), Gate::new());
    let (held_, gate_) = (held.clone(), gate.clone());
    let (daemon, session) = with_a_session(|inner| {
        Box::new(Slow {
            inner,
            held: held_,
            gate: gate_,
        })
    });
    held.store(true, Ordering::SeqCst);
    let queued: Vec<Client> = (0..5).map(|_| daemon.listen()).collect();
    let status = daemon.request(&Request::Status);
    daemon.shutdown.shut_down();
    assert_interrupted(session);
    gate.open();
    for client in queued {
        assert_unavailable(client);
    }
    assert!(matches!(status.last(), Some(Reply::Status(_))));
    let transport = daemon.transport.clone();
    daemon.stop();
    assert!(transport.connect(Duration::ZERO).is_err());
}

/// A model whose file is made of zeros.
fn zeros(size: u64, sha256: &'static str) -> Model {
    Model {
        size,
        sha256,
        ..ldict_models::CATALOG[0].clone()
    }
}

/// The outcome of a command on the models.
fn outcome(client: Client) -> Result<(), ErrorKind> {
    let (last, received) = mpsc::channel();
    thread::spawn(move || last.send(client.last()));
    match received.recv_timeout(DEADLINE).expect("an answer in time") {
        Some(Reply::Done) => Ok(()),
        Some(Reply::Error { error_kind, .. }) => Err(error_kind),
        other => panic!("not an outcome: {other:?}"),
    }
}

/// Reports whether the file is still there when a model is unloaded.
struct Watching(Sender<bool>);

struct WatchedModel {
    file: PathBuf,
    unloaded: Sender<bool>,
}

impl Engine for Watching {
    fn load(&mut self, path: &Path) -> Result<Box<dyn Loadable>, LoadError> {
        Ok(Box::new(WatchedModel {
            file: path.into(),
            unloaded: self.0.clone(),
        }))
    }

    fn device(&self) -> Result<String, LoadError> {
        Ok(CPU.into())
    }
}

impl Loadable for WatchedModel {
    fn traits(&self) -> ModelTraits {
        ModelTraits {
            device: CPU.into(),
            languages: None,
            vocabulary: true,
        }
    }

    fn transcribe(
        &mut self,
        _samples: &[f32],
        _options: &DecodeOptions,
        _cancel: &CancelToken,
    ) -> Result<String, TranscribeError> {
        Ok(String::new())
    }
}

impl Drop for WatchedModel {
    fn drop(&mut self) {
        let _ = self.unloaded.send(self.file.exists());
    }
}

#[test]
fn file_of_a_loaded_model_is_deleted_only_after_the_unload() {
    let directory = tempfile::tempdir().unwrap();
    let model = zeros(3, "");
    let file = directory.path().join(model.file);
    std::fs::write(&file, [0; 3]).unwrap();
    let (unloaded, was_there) = mpsc::channel();
    let catalog = [model];
    let daemon = Running::with_models(directory.path(), &catalog, Box::new(Watching(unloaded)));
    let mut session = daemon.listen();
    session.find(|reply| *reply == Reply::Event(ListenEvent::ModelReady));
    daemon.cancel();

    let id = catalog[0].id.to_owned();
    let removal = daemon.request(&Request::RemoveModel { id });
    assert_eq!(outcome(removal), Ok(()));
    assert!(!file.exists());
    assert_eq!(was_there.try_recv(), Ok(true));
    daemon.stop();
}

#[test]
fn client_that_does_not_read_does_not_hold_its_download() {
    const SIZE: u64 = 20_000_000;
    let directory = tempfile::tempdir().unwrap();
    let sha256 = "9e21c61969cd3e077a1b2b58ddb583b175e13c6479d2d83912eaddc23c0cdd52";
    let model = zeros(SIZE, sha256);
    let file = directory.path().join(model.file);
    // Received, but not verified yet: this needs no network.
    let part = std::fs::File::create(file.with_extension("gguf.part")).unwrap();
    part.set_len(SIZE).unwrap();
    drop(part);

    let catalog = [model];
    let engine = Box::new(ScriptedEngine::new([]));
    let daemon = Running::with_models(directory.path(), &catalog, engine);
    let id = catalog[0].id.to_owned();
    let mute = daemon.request(&Request::PullModel { id });
    // The connection has room for a few steps only.
    eventually(|| file.exists());
    // Far beyond the time that a client has to read anything else.
    thread::sleep(Duration::from_millis(300));
    let steps: Vec<Reply> = mute.collect();
    assert!(steps.len() > 20, "{steps:?}");
    assert_eq!(steps.last(), Some(&Reply::Done));
    daemon.stop();
}

#[test]
fn commands_on_the_models_are_answered_during_the_shutdown() {
    let directory = tempfile::tempdir().unwrap();
    let model = zeros(3, "");
    std::fs::write(directory.path().join(model.file), [0; 3]).unwrap();
    let engine = ScriptedEngine::new([]).with_loads([LoadStep::succeed().after(&Gate::new())]);
    let catalog = [model];
    let id = || catalog[0].id.to_owned();
    let daemon = Running::with_models(directory.path(), &catalog, Box::new(engine));
    // A load that never ends holds the removal.
    let mut session = daemon.listen();
    // Accepted: another connection could be served before it.
    session.next().unwrap();
    daemon.cancel();
    drop(session);
    let removal = daemon.request(&Request::RemoveModel { id: id() });
    eventually(|| daemon.status().model == ModelState::Unloaded);

    let mut late = daemon.send(b"");
    // Accepted after the other: now both are.
    daemon.status();
    daemon.shutdown.shut_down();
    late.send(&encode(&Request::PullModel { id: id() }));
    assert_eq!(outcome(late), Err(ErrorKind::DaemonUnreachable));
    assert_eq!(outcome(removal), Err(ErrorKind::Internal));
    daemon.stop();
}
