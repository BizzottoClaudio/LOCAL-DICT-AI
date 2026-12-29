//! The invariants, checked on random sequences of inputs.
//!
//! [`World`] plays the daemon. It knows only what a daemon knows, that is the
//! inputs it sent and the effects it received, and from these it decides what
//! can happen next and what must never happen. The sequences mix plausible
//! steps with repeated inputs and with inputs naming arbitrary numbers.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::{RngAlgorithm, TestRng, TestRunner};

use super::run::Phase;
use super::*;

/// Random sequences played by each test.
const SEQUENCES: u32 = 4000;

/// Something the world does, if it makes sense at that point.
#[derive(Debug, Clone)]
enum Step {
    Listen {
        model: u8,
        session_id: u8,
        max_secs: Option<u64>,
        no_speech_secs: Option<u64>,
        silence_secs: Option<u64>,
    },
    Stop(Option<u8>),
    Cancel(Option<u8>),
    /// The client of the session disconnects.
    ClientGone,
    AudioStarted,
    AudioOpenFailed,
    /// Milliseconds of audio.
    AudioAdvanced(u64),
    SegmentOpened,
    /// With this many milliseconds of silence at its end.
    SegmentClosed(CloseReason, u64),
    /// Obeys `StopCapture`.
    AudioClosed,
    AudioFailed,
    /// Answers the oldest `Decode`.
    Decoded(&'static str, Option<&'static str>),
    DecodeFailed,
    /// Fails a `Decode` that was in progress when its run ended.
    LateDecodeFailed,
    /// Answers the last `LoadModel`.
    ModelLoaded,
    ModelLoadFailed,
    IdleElapsed,
    /// Asks to delete the file of this model.
    RemoveModel(u8),
    Shutdown,
    /// Repeats an input of the past.
    Repeat(prop::sample::Index),
    /// An input that has nothing to do with what is going on.
    Stray(Input),
}

/// How a sequence is brought to its end.
#[derive(Debug, Clone, Copy)]
enum Finale {
    /// `stop`, then every pending answer arrives.
    Stop,
    /// The capture breaks, then every pending answer arrives.
    AudioFault,
    Cancel,
    ClientGone,
    Shutdown,
}

fn close_reason() -> impl Strategy<Value = CloseReason> {
    prop_oneof![Just(CloseReason::Silence), Just(CloseReason::Forced)]
}

fn text() -> impl Strategy<Value = &'static str> {
    prop::sample::select(vec!["", "", "", "ciao", "due parole", "Così è."])
}

fn stray() -> impl Strategy<Value = Input> {
    let run = || (0..6_u64).prop_map(RunId);
    let segment = || (0..5_u64).prop_map(SegmentId);
    let load = || (0..5_u64).prop_map(LoadId);
    prop_oneof![
        (0..12_u64).prop_map(|client| Input::ClientGone {
            client: ClientId(client)
        }),
        run().prop_map(|run| Input::AudioStarted {
            run,
            device: device()
        }),
        run().prop_map(|run| Input::AudioOpenFailed {
            run,
            error_kind: ErrorKind::MicUnavailable,
            message: "stray".into(),
        }),
        (run(), any::<u64>()).prop_map(|(run, captured_samples)| Input::AudioAdvanced {
            run,
            captured_samples
        }),
        run().prop_map(|run| Input::SegmentOpened { run }),
        (run(), segment(), close_reason(), any::<u64>()).prop_map(
            |(run, segment, close_reason, speech_end)| Input::SegmentClosed {
                run,
                segment,
                close_reason,
                gap_ms: 0,
                speech_end,
            }
        ),
        run().prop_map(|run| Input::AudioClosed { run }),
        run().prop_map(|run| Input::AudioFailed {
            run,
            message: "stray".into()
        }),
        (run(), segment(), text()).prop_map(|(run, segment, text)| Input::SegmentDecoded {
            run,
            segment,
            text: text.into(),
            keyword: None,
        }),
        (load(), run(), segment()).prop_map(|(load, run, segment)| Input::DecodeFailed {
            load,
            run,
            segment,
            message: "stray".into()
        }),
        load().prop_map(|load| Input::ModelLoaded { load }),
        load().prop_map(|load| Input::ModelLoadFailed {
            load,
            message: "stray".into()
        }),
        (0..5_u64).prop_map(|idle| Input::IdleElapsed { idle: IdleId(idle) }),
    ]
}

fn step() -> impl Strategy<Value = Step> {
    let listen = (
        0..2_u8,
        0..3_u8,
        prop::option::weighted(0.7, 2..9_u64),
        prop::option::of(1..7_u64),
        prop::option::weighted(0.7, 1..4_u64),
    )
        .prop_map(
            |(model, session_id, max_secs, no_speech_secs, silence_secs)| Step::Listen {
                model,
                session_id,
                max_secs,
                no_speech_secs,
                silence_secs,
            },
        );
    let session_id = || prop::option::of(0..3_u8);
    let keyword = prop::option::weighted(0.15, Just("fine dettatura"));
    prop_oneof![
        16 => listen,
        4 => session_id().prop_map(Step::Stop),
        2 => session_id().prop_map(Step::Cancel),
        1 => Just(Step::ClientGone),
        8 => Just(Step::AudioStarted),
        1 => Just(Step::AudioOpenFailed),
        16 => (0..5000_u64).prop_map(Step::AudioAdvanced),
        12 => Just(Step::SegmentOpened),
        12 => (close_reason(), 0..2000_u64)
            .prop_map(|(close_reason, silence)| Step::SegmentClosed(close_reason, silence)),
        6 => Just(Step::AudioClosed),
        2 => Just(Step::AudioFailed),
        12 => (text(), keyword).prop_map(|(text, keyword)| Step::Decoded(text, keyword)),
        1 => Just(Step::DecodeFailed),
        5 => Just(Step::LateDecodeFailed),
        8 => Just(Step::ModelLoaded),
        1 => Just(Step::ModelLoadFailed),
        3 => Just(Step::IdleElapsed),
        4 => (0..3_u8).prop_map(Step::RemoveModel),
        1 => prop::bool::weighted(0.1).prop_map(|now| {
            if now { Step::Shutdown } else { Step::AudioStarted }
        }),
        6 => any::<prop::sample::Index>().prop_map(Step::Repeat),
        6 => stray().prop_map(Step::Stray),
    ]
}

fn scenario() -> impl Strategy<Value = (Vec<Step>, Finale, &'static str)> {
    let finale = prop::sample::select(vec![
        Finale::Stop,
        Finale::AudioFault,
        Finale::Cancel,
        Finale::ClientGone,
        Finale::Shutdown,
    ]);
    (prop::collection::vec(step(), 0..80), finale, text())
}

fn device() -> DeviceInfo {
    DeviceInfo {
        id: "mic0".into(),
        name: "Built-in".into(),
    }
}

fn model_file(id: u8) -> PathBuf {
    format!("/models/{id}.gguf").into()
}

fn session_name(id: u8) -> SessionId {
    SessionId(format!("s{id}"))
}

/// The run that got `OpenAudio` and not yet `Release`.
#[derive(Debug)]
struct OpenRun {
    id: RunId,
    client: ClientId,
    session_id: SessionId,
    max_duration: Duration,
    no_speech_timeout: Option<Duration>,
    silence_timeout: Option<Duration>,
    /// Nobody asked to stop the capture, nor did it stop by itself.
    capture_open: bool,
    /// The capture reported its end.
    audio_over: bool,
    captured_samples: u64,
    speaking: bool,
    last_closed: Option<u64>,
    /// Where the speech of each closed segment ends.
    speech_ends: HashMap<SegmentId, u64>,
    /// The same, for the last one that had a text.
    speech_end: Option<u64>,
    /// Closed, `Decode` not received.
    to_request: VecDeque<SegmentId>,
    /// `Decode` received, not answered.
    decoding: VecDeque<SegmentId>,
}

impl OpenRun {
    /// Whether some speech has no text yet.
    fn is_busy(&self) -> bool {
        self.speaking || !self.to_request.is_empty() || !self.decoding.is_empty()
    }

    fn reached(&self, duration: Duration) -> bool {
        u128::from(self.captured_samples) * 1000 >= duration.as_millis() * 16_000
    }

    /// Whether the audio since the last speech, or since the start, has been
    /// silent for too long, and was before the maximum duration.
    fn is_quiet(&self) -> bool {
        let timeout = match self.speech_end {
            None => self.no_speech_timeout,
            Some(_) => self.silence_timeout,
        };
        timeout.is_some_and(|timeout| {
            let since = u128::from(self.speech_end.unwrap_or(0)) * 1000;
            let expiry = since + timeout.as_millis() * 16_000;
            expiry <= u128::from(self.captured_samples) * 1000
                && expiry <= self.max_duration.as_millis() * 16_000
        })
    }

    /// Checks that the reason of the end is true.
    fn check_end(&self, end: &End) {
        match &end.reason {
            StopReason::NoSpeech => {
                assert!(self.is_quiet() && !self.is_busy() && end.text.is_empty());
            }
            StopReason::Silence => {
                assert!(self.is_quiet() && !self.is_busy() && !end.text.is_empty());
            }
            StopReason::Timeout => {
                assert!(self.reached(self.max_duration));
                assert!(!self.is_quiet(), "another timeout came first");
                self.check_nothing_left();
            }
            StopReason::Stop
            | StopReason::Error {
                error_kind: ErrorKind::AudioFault,
                ..
            } => self.check_nothing_left(),
            _ => {}
        }
    }

    fn check_nothing_left(&self) {
        assert!(self.audio_over && !self.is_busy(), "text lost: {self:?}");
    }
}

/// What the client of a `listen` has received.
#[derive(Debug, Default)]
struct Received {
    ready: bool,
    model_ready: bool,
    segments: Vec<String>,
    ended: bool,
}

/// The memory of the engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Memory {
    Empty,
    Loading(LoadId),
    Loaded(LoadId),
}

struct World {
    machine: Machine,
    history: Vec<Input>,
    clients: u64,
    received: HashMap<ClientId, Received>,
    run: Option<OpenRun>,
    last_run: Option<RunId>,
    memory: Memory,
    /// The file of the model in memory, or of the last one that was.
    memory_file: PathBuf,
    last_load: Option<LoadId>,
    /// Models that failed while in memory.
    broken: HashSet<LoadId>,
    /// The last decode in progress when its run ended.
    abandoned: Option<(LoadId, RunId, SegmentId)>,
    /// The timer that, on expiring, must unload the model.
    timer: Option<IdleId>,
    last_timer: Option<IdleId>,
    shutting_down: bool,
    visits: BTreeMap<String, u32>,
}

impl World {
    fn new() -> Self {
        Self {
            machine: Machine::new(SessionConfig::default()),
            history: Vec::new(),
            clients: 0,
            received: HashMap::new(),
            run: None,
            last_run: None,
            memory: Memory::Empty,
            memory_file: PathBuf::new(),
            last_load: None,
            broken: HashSet::new(),
            abandoned: None,
            timer: None,
            last_timer: None,
            shutting_down: false,
            visits: BTreeMap::new(),
        }
    }

    fn play((steps, finale, last_text): (Vec<Step>, Finale, &'static str)) -> Self {
        let mut world = Self::new();
        for step in steps {
            world.step(step);
        }
        world.finish(finale, last_text);
        world
    }

    fn step(&mut self, step: Step) {
        for input in self.inputs(step) {
            self.feed(input);
        }
    }

    fn new_client(&mut self) -> ClientId {
        self.clients += 1;
        ClientId(self.clients)
    }

    /// The inputs that a step amounts to, none if it cannot happen now.
    fn inputs(&mut self, step: Step) -> Vec<Input> {
        match step {
            Step::Listen {
                model,
                session_id,
                max_secs,
                no_speech_secs,
                silence_secs,
            } => {
                return vec![Input::Listen(Listen {
                    client: self.new_client(),
                    client_pid: 77,
                    session_id: session_name(session_id),
                    started_at: Duration::ZERO,
                    model: model_file(model),
                    max_duration: max_secs.map(Duration::from_secs),
                    no_speech_timeout: no_speech_secs.map(Duration::from_secs),
                    silence_timeout: silence_secs.map(Duration::from_secs),
                })];
            }
            Step::Stop(id) => {
                return vec![Input::Stop {
                    client: self.new_client(),
                    session_id: id.map(session_name),
                }];
            }
            Step::Cancel(id) => {
                return vec![Input::Cancel {
                    client: self.new_client(),
                    session_id: id.map(session_name),
                }];
            }
            Step::RemoveModel(model) => {
                return vec![Input::RemoveModel {
                    client: self.new_client(),
                    model: model_file(model),
                }];
            }
            Step::Repeat(index) => {
                return match self.history.get(index.index(self.history.len().max(1))) {
                    // Clients are never reused, so this is just a new one.
                    None | Some(Input::Listen(_) | Input::Shutdown) => Vec::new(),
                    Some(input) => vec![input.clone()],
                };
            }
            Step::Stray(input) => return vec![input],
            Step::Shutdown => return vec![Input::Shutdown],
            Step::IdleElapsed => {
                // A timer that was replaced is still a plausible late input.
                return self
                    .last_timer
                    .map(|idle| Input::IdleElapsed { idle })
                    .into_iter()
                    .collect();
            }
            Step::LateDecodeFailed => {
                return self
                    .abandoned
                    .map(|(load, run, segment)| Input::DecodeFailed {
                        load,
                        run,
                        segment,
                        message: "late failure".into(),
                    })
                    .into_iter()
                    .collect();
            }
            Step::ModelLoaded | Step::ModelLoadFailed => {
                let Memory::Loading(load) = self.memory else {
                    return Vec::new();
                };
                return vec![if matches!(step, Step::ModelLoaded) {
                    Input::ModelLoaded { load }
                } else {
                    Input::ModelLoadFailed {
                        load,
                        message: "load failed".into(),
                    }
                }];
            }
            _ => {}
        }

        let Some(open) = &self.run else {
            return Vec::new();
        };
        let run = open.id;
        let closing = |close_reason, silence_ms: u64| Input::SegmentClosed {
            run,
            segment: SegmentId(open.last_closed.map_or(0, |last| last + 1)),
            close_reason,
            gap_ms: 0,
            speech_end: open.captured_samples.saturating_sub(silence_ms * 16),
        };
        let last_segment = open.speaking.then(|| closing(CloseReason::Forced, 0));
        match step {
            Step::ClientGone => vec![Input::ClientGone {
                client: open.client,
            }],
            Step::AudioStarted => vec![Input::AudioStarted {
                run,
                device: device(),
            }],
            Step::AudioOpenFailed if !self.received[&open.client].ready => {
                vec![Input::AudioOpenFailed {
                    run,
                    error_kind: ErrorKind::MicDenied,
                    message: "denied".into(),
                }]
            }
            Step::AudioAdvanced(ms) if open.capture_open => vec![Input::AudioAdvanced {
                run,
                captured_samples: open.captured_samples.saturating_add(ms * 16),
            }],
            Step::SegmentOpened if open.capture_open && !open.speaking => {
                vec![Input::SegmentOpened { run }]
            }
            Step::SegmentClosed(close_reason, silence_ms) if open.speaking => {
                vec![closing(close_reason, silence_ms)]
            }
            Step::AudioClosed if !open.capture_open => last_segment
                .into_iter()
                .chain([Input::AudioClosed { run }])
                .collect(),
            Step::AudioFailed => last_segment
                .into_iter()
                .chain([Input::AudioFailed {
                    run,
                    message: "device lost".into(),
                }])
                .collect(),
            Step::Decoded(text, keyword) => open
                .decoding
                .front()
                .map(|&segment| Input::SegmentDecoded {
                    run,
                    segment,
                    text: text.into(),
                    keyword: keyword.map(Into::into),
                })
                .into_iter()
                .collect(),
            Step::DecodeFailed => match (self.memory, open.decoding.front()) {
                (Memory::Loaded(load), Some(&segment)) => vec![Input::DecodeFailed {
                    load,
                    run,
                    segment,
                    message: "decode failed".into(),
                }],
                _ => Vec::new(),
            },
            _ => Vec::new(),
        }
    }

    /// Whether the input names something that is over or never was.
    fn is_late(&self, input: &Input) -> bool {
        let open = |run: &RunId| self.run.as_ref().filter(|open| open.id == *run);
        match input {
            Input::Listen(_)
            | Input::Stop { .. }
            | Input::Cancel { .. }
            | Input::RemoveModel { .. }
            | Input::Shutdown => false,
            Input::ClientGone { client } => {
                self.run.as_ref().is_none_or(|open| open.client != *client)
            }
            Input::AudioStarted { run, .. }
            | Input::AudioOpenFailed { run, .. }
            | Input::AudioAdvanced { run, .. }
            | Input::SegmentOpened { run }
            | Input::AudioClosed { run }
            | Input::AudioFailed { run, .. } => open(run).is_none(),
            Input::SegmentClosed { run, segment, .. } => {
                open(run).is_none_or(|open| open.last_closed.is_some_and(|last| segment.0 <= last))
            }
            Input::SegmentDecoded { run, segment, .. } => {
                open(run).is_none_or(|open| !open.decoding.contains(segment))
            }
            Input::DecodeFailed { load, .. } => self.memory != Memory::Loaded(*load),
            Input::ModelLoaded { load } | Input::ModelLoadFailed { load, .. } => {
                self.memory != Memory::Loading(*load)
            }
            Input::IdleElapsed { idle } => self.run.is_some() || self.timer != Some(*idle),
        }
    }

    /// Sends an input to the machine and checks everything that follows.
    fn feed(&mut self, input: Input) {
        self.history.push(input.clone());
        self.count_input(&input);

        if self.is_late(&input) {
            let before = format!("{:?}", self.machine);
            assert_eq!(self.machine.handle(input), []);
            assert_eq!(format!("{:?}", self.machine), before);
            return;
        }

        let expected_reply = match &input {
            Input::Stop { client, session_id } | Input::Cancel { client, session_id } => {
                let found = self.run.as_ref().is_some_and(|open| {
                    session_id.is_none() || session_id.as_ref() == Some(&open.session_id)
                });
                Some((*client, found.then_some(()).ok_or(ErrorKind::NoSession)))
            }
            Input::RemoveModel { client, .. } if self.shutting_down => {
                Some((*client, Err(ErrorKind::DaemonUnreachable)))
            }
            Input::RemoveModel { client, model }
                if self.run.is_some() && self.memory_file == *model =>
            {
                Some((*client, Err(ErrorKind::Busy)))
            }
            _ => None,
        };
        let cancels = match &input {
            Input::Cancel { .. } => matches!(expected_reply, Some((_, Ok(())))),
            Input::ClientGone { .. } => true,
            _ => false,
        };
        let listen = match &input {
            Input::Listen(listen) => {
                self.received.insert(listen.client, Received::default());
                Some(listen.clone())
            }
            _ => None,
        };
        let emitted = match (&input, &self.run) {
            (Input::SegmentDecoded { text, .. }, Some(open)) if !text.is_empty() => {
                Some((open.client, text.clone()))
            }
            _ => None,
        };
        let breaks = matches!(input, Input::DecodeFailed { .. });
        // Either refused or executed.
        let removal = match &input {
            Input::RemoveModel { client, model } if expected_reply.is_none() => {
                Some((*client, model.clone()))
            }
            _ => None,
        };
        self.observe_input(&input);

        let had_run = self.run.is_some();
        let effects = self.machine.handle(input);
        let mut replies = Vec::new();
        let mut removals = Vec::new();
        for effect in effects {
            if let Effect::Reply { client, result } = effect {
                replies.push((client, result));
            } else if let Effect::RemoveModel { client, model } = effect {
                assert!(
                    self.memory == Memory::Empty || self.memory_file != model,
                    "removed while in memory"
                );
                removals.push((client, model));
            } else {
                self.observe_effect(effect, listen.as_ref(), cancels);
            }
        }

        assert_eq!(replies, Vec::from_iter(expected_reply));
        assert_eq!(removals, Vec::from_iter(removal));
        if let Some(listen) = listen {
            let accepted = !had_run && !self.shutting_down;
            assert_eq!(self.run.is_some(), had_run || accepted);
            assert_eq!(self.received[&listen.client].ended, !accepted);
        }
        if cancels || self.shutting_down || breaks {
            assert!(self.run.is_none());
        }
        if let Some((client, text)) = emitted {
            assert_eq!(self.received[&client].segments.last(), Some(&text));
        }
        self.check_state();
        self.count_state();
    }

    /// Updates what the daemon knows by itself, before any effect.
    fn observe_input(&mut self, input: &Input) {
        match input {
            Input::ModelLoaded { load } => self.memory = Memory::Loaded(*load),
            Input::DecodeFailed { load, .. } => {
                self.broken.insert(*load);
            }
            Input::ModelLoadFailed { .. } => self.memory = Memory::Empty,
            Input::IdleElapsed { .. } => self.timer = None,
            Input::Shutdown => self.shutting_down = true,
            _ => {}
        }
        let Some(open) = &mut self.run else {
            return;
        };
        match input {
            Input::AudioAdvanced {
                captured_samples, ..
            } => open.captured_samples = open.captured_samples.max(*captured_samples),
            Input::AudioOpenFailed { .. }
            | Input::AudioClosed { .. }
            | Input::AudioFailed { .. } => {
                open.capture_open = false;
                open.audio_over = true;
                open.speaking = false;
            }
            Input::SegmentOpened { .. } => open.speaking = !open.audio_over,
            Input::SegmentClosed {
                segment,
                speech_end,
                ..
            } => {
                open.speaking = false;
                open.speech_ends.insert(*segment, *speech_end);
                open.last_closed = Some(segment.0);
                open.to_request.push_back(*segment);
            }
            Input::SegmentDecoded { segment, text, .. } => {
                open.decoding.retain(|decoding| decoding != segment);
                if !text.is_empty() {
                    open.speech_end = Some(open.speech_ends[segment]);
                }
            }
            _ => {}
        }
    }

    fn observe_effect(&mut self, effect: Effect, listen: Option<&Listen>, cancels: bool) {
        match effect {
            Effect::Reply { .. } | Effect::RemoveModel { .. } => {
                unreachable!("handled by the caller")
            }
            Effect::Send { client, event } => {
                let current = self.run.as_ref().is_some_and(|open| open.client == client);
                let received = self.received.get_mut(&client).expect("not a listen");
                assert!(!received.ended, "{event:?} after the end");
                match event {
                    ListenEvent::Ready { session_id, .. } => {
                        let open = self.run.as_ref().expect("ready without a run");
                        assert!(current && session_id == open.session_id);
                        assert!(!mem::replace(&mut received.ready, true));
                    }
                    ListenEvent::ModelReady => {
                        assert!(current && matches!(self.memory, Memory::Loaded(_)));
                        assert!(!mem::replace(&mut received.model_ready, true));
                    }
                    ListenEvent::Segment { text, .. } => {
                        assert!(current && !text.is_empty());
                        received.segments.push(text);
                    }
                    ListenEvent::End(end) => {
                        received.ended = true;
                        let cancelled = matches!(
                            end.reason,
                            StopReason::Error {
                                error_kind: ErrorKind::Cancelled,
                                ..
                            }
                        );
                        assert_eq!(cancelled, cancels);
                        if cancelled {
                            assert_eq!(end.text, "");
                        } else {
                            assert_eq!(end.text, received.segments.join(" "));
                        }
                        if let Some(open) = self.run.as_ref().filter(|_| current) {
                            open.check_end(&end);
                        }
                        self.check_kind(&end, current);
                        let kind = match &end.reason {
                            StopReason::Error { error_kind, .. } => format!("{error_kind:?}"),
                            StopReason::Keyword { .. } => "Keyword".into(),
                            reason => format!("{reason:?}"),
                        };
                        self.visit(format!("end: {kind}"));
                        let timed_out = |open: &OpenRun| open.reached(open.max_duration);
                        if self
                            .run
                            .as_ref()
                            .is_some_and(|open| open.audio_over && timed_out(open))
                        {
                            match end.reason {
                                StopReason::NoSpeech => self
                                    .visit("race: no speech known only after the maximum duration"),
                                StopReason::Silence => {
                                    self.visit(
                                        "race: silence known only after the maximum duration",
                                    );
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }

            Effect::OpenAudio { run } => {
                let listen = listen.expect("nobody asked for a session");
                assert!(self.run.is_none(), "two sessions");
                assert!(self.last_run.is_none_or(|last| last.0 < run.0), "reused");
                self.last_run = Some(run);
                self.timer = None;
                self.run = Some(OpenRun {
                    id: run,
                    client: listen.client,
                    session_id: listen.session_id.clone(),
                    max_duration: listen
                        .max_duration
                        .unwrap_or(SessionConfig::default().default_max_duration),
                    no_speech_timeout: listen.no_speech_timeout,
                    silence_timeout: listen.silence_timeout,
                    capture_open: true,
                    audio_over: false,
                    captured_samples: 0,
                    speaking: false,
                    last_closed: None,
                    speech_ends: HashMap::new(),
                    speech_end: None,
                    to_request: VecDeque::new(),
                    decoding: VecDeque::new(),
                });
            }
            Effect::StopCapture { run } => {
                let open = self.open_run(run);
                assert!(mem::replace(&mut open.capture_open, false), "stopped twice");
            }
            Effect::Release { run } => {
                let open = self.open_run(run);
                let (client, segment) = (open.client, open.decoding.front().copied());
                assert!(self.received[&client].ended, "released before the end");
                if let (Memory::Loaded(load), Some(segment)) = (self.memory, segment)
                    && !self.broken.contains(&load)
                {
                    self.abandoned = Some((load, run, segment));
                }
                self.run = None;
            }
            Effect::Decode { run, segment, .. } => {
                let Memory::Loaded(load) = self.memory else {
                    panic!("decode without a model");
                };
                assert!(!self.broken.contains(&load), "decode with a broken model");
                let open = self.open_run(run);
                assert_eq!(open.to_request.pop_front(), Some(segment));
                open.decoding.push_back(segment);
            }

            Effect::LoadModel { load, model } => {
                assert_eq!(Some(&model), listen.map(|listen| &listen.model));
                self.memory_file = model;
                assert!(self.last_load.is_none_or(|last| last.0 < load.0), "reused");
                self.last_load = Some(load);
                match self.memory {
                    Memory::Empty => {}
                    Memory::Loading(_) => self.visit("model changed while loading"),
                    Memory::Loaded(_) => self.visit("model changed while loaded"),
                }
                self.memory = Memory::Loading(load);
            }
            Effect::UnloadModel => {
                assert!(self.run.is_none(), "unloaded during a session");
                assert_ne!(self.memory, Memory::Empty, "nothing to unload");
                self.memory = Memory::Empty;
                self.timer = None;
            }
            Effect::ArmIdleTimer { idle, .. } => {
                assert!(self.run.is_none(), "idle during a session");
                assert!(matches!(self.memory, Memory::Loaded(_)));
                assert!(self.last_timer.is_none_or(|last| last.0 < idle.0), "reused");
                self.last_timer = Some(idle);
                self.timer = Some(idle);
            }
        }
    }

    /// Checks that the error tells whether a session had started.
    fn check_kind(&self, end: &End, started: bool) {
        let StopReason::Error { error_kind, .. } = &end.reason else {
            return;
        };
        let expected = match (started, self.shutting_down) {
            (true, false) => None,
            (true, true) => Some(ErrorKind::Internal),
            (false, false) => Some(ErrorKind::Busy),
            (false, true) => Some(ErrorKind::DaemonUnreachable),
        };
        match expected {
            Some(expected) => assert_eq!(*error_kind, expected),
            None => assert!(!matches!(
                error_kind,
                ErrorKind::Internal | ErrorKind::Busy | ErrorKind::DaemonUnreachable
            )),
        }
    }

    fn open_run(&mut self, run: RunId) -> &mut OpenRun {
        self.run
            .as_mut()
            .filter(|open| open.id == run)
            .expect("effect for a run that is over")
    }

    fn check_state(&self) {
        let snapshot = self.machine.snapshot();
        assert_eq!(
            snapshot.session.map(|session| session.session_id),
            self.run.as_ref().map(|open| open.session_id.clone())
        );
        assert_eq!(
            snapshot.model,
            match self.memory {
                Memory::Empty => ModelState::Unloaded,
                Memory::Loading(_) => ModelState::Loading,
                Memory::Loaded(_) => ModelState::Loaded,
            }
        );
        if let Memory::Loaded(load) = self.memory {
            assert!(!self.broken.contains(&load), "broken model kept");
        }
        match &self.run {
            Some(open) => {
                assert_ne!(self.memory, Memory::Empty, "nothing will ever decode");
                if let Memory::Loaded(_) = self.memory {
                    assert!(open.to_request.is_empty(), "segment forgotten");
                }
                assert!(
                    open.capture_open || self.is_draining(),
                    "waiting for audio that will not come"
                );
                if !self.is_draining() {
                    assert!(!open.reached(open.max_duration), "timeout missed");
                    assert!(open.is_busy() || !open.is_quiet(), "silence missed");
                }
            }
            None => assert_eq!(
                self.timer.is_some(),
                matches!(self.memory, Memory::Loaded(_))
            ),
        }
    }

    fn is_draining(&self) -> bool {
        matches!(
            &self.machine.state,
            State::Active(run) if matches!(run.phase, Phase::Draining { .. })
        )
    }

    /// Ends the session, if any, and checks that the machine is as good as
    /// new. The segments left to decode all get `last_text`.
    fn finish(&mut self, finale: Finale, last_text: &'static str) {
        match finale {
            Finale::Stop => self.step(Step::Stop(None)),
            Finale::AudioFault => self.step(Step::AudioFailed),
            Finale::Cancel => self.step(Step::Cancel(None)),
            Finale::ClientGone => self.step(Step::ClientGone),
            Finale::Shutdown => self.step(Step::Shutdown),
        }
        if let Finale::Stop | Finale::AudioFault = finale {
            self.step(Step::AudioClosed);
            self.step(Step::ModelLoaded);
            while self
                .run
                .as_ref()
                .is_some_and(|open| !open.decoding.is_empty())
            {
                self.step(Step::Decoded(last_text, None));
            }
        }

        assert!(self.run.is_none(), "stuck: {:?}", self.machine);
        assert!(self.received.values().all(|received| received.ended));
        assert!(!matches!(self.machine.state, State::Active(_)));

        let shut_down = self.shutting_down;
        self.step(Step::Listen {
            model: 0,
            session_id: 0,
            max_secs: None,
            no_speech_secs: None,
            silence_secs: None,
        });
        assert_eq!(self.run.is_some(), !shut_down);
    }

    fn visit(&mut self, what: impl Into<String>) {
        *self.visits.entry(what.into()).or_default() += 1;
    }

    /// Counts the state the machine is really in.
    fn count_state(&mut self) {
        let visited = match &self.machine.state {
            State::Idle(RestingModel::Unloaded) => "idle, unloaded".into(),
            State::Idle(RestingModel::Loading { .. }) => "idle, loading".into(),
            State::Idle(RestingModel::Loaded { .. }) => "idle, loaded".into(),
            State::ShuttingDown(_) => "shutting down".into(),
            State::Active(run) => {
                let phase = match run.phase {
                    Phase::Listening {
                        speaking: false, ..
                    } => "listening, silent",
                    Phase::Listening { speaking: true, .. } => "listening, speaking",
                    Phase::Draining {
                        capture_closed: false,
                        ..
                    } => "draining, closing",
                    Phase::Draining {
                        capture_closed: true,
                        ..
                    } => "draining, closed",
                };
                let model = match run.model {
                    RunModel::Loading(_) => "loading",
                    RunModel::Loaded(_) => "loaded",
                };
                let segments = if run.undecoded.is_empty() {
                    "none"
                } else {
                    "some"
                };
                format!("{phase}, {model}, {segments} undecoded")
            }
        };
        self.visit(visited);
    }

    /// Counts the races: an input in the state that makes it interesting.
    fn count_input(&mut self, input: &Input) {
        let late = self.is_late(input);
        let draining = self.is_draining();
        let resting = self.run.is_none();
        let race = match input {
            Input::Listen(_) if draining => "race: listen while draining",
            Input::Stop { .. } if draining => "race: stop while draining",
            Input::Cancel { .. } if draining => "race: cancel while draining",
            Input::Shutdown if draining => "race: shutdown while draining",
            Input::RemoveModel { model, .. }
                if !self.shutting_down
                    && self.memory != Memory::Empty
                    && self.memory_file == *model =>
            {
                match (resting, self.memory) {
                    (false, _) => "race: removal of the model of a session",
                    (true, Memory::Loading(_)) => "race: removal of a model loading for nobody",
                    (true, _) => "race: removal of an idle model",
                }
            }
            Input::AudioStarted { .. } if !late && draining => "race: audio starts while draining",
            Input::AudioOpenFailed { .. } if !late && draining => {
                "race: audio does not open while draining"
            }
            Input::AudioFailed { .. } if !late && draining => "race: audio fails while draining",
            Input::AudioClosed { .. } if !late && !draining => "race: audio closes while listening",
            Input::SegmentDecoded {
                keyword: Some(_), ..
            } if !late && draining => "race: keyword while draining",
            Input::DecodeFailed { .. } if !late && draining => "race: decode fails while draining",
            Input::ModelLoadFailed { .. } if !late && draining => "race: load fails while draining",
            Input::DecodeFailed { .. } if !late && resting => {
                "race: decode fails after its session"
            }
            Input::DecodeFailed { run, .. }
                if !late && self.run.as_ref().is_some_and(|open| open.id != *run) =>
            {
                "race: decode fails during the next session"
            }
            Input::ModelLoaded { .. } if !late && resting => "race: load ends after its session",
            Input::ModelLoadFailed { .. } if !late && resting => {
                "race: load fails after its session"
            }
            Input::IdleElapsed { idle } if !resting && self.last_timer == Some(*idle) => {
                "race: timer expires during a session"
            }
            Input::IdleElapsed { .. } if late => "late: idle timer",
            Input::ModelLoaded { .. } | Input::ModelLoadFailed { .. } if late => "late: load",
            Input::SegmentDecoded { .. } | Input::DecodeFailed { .. } if late => "late: decode",
            Input::SegmentClosed { .. } if late => "late: segment",
            Input::AudioStarted { .. }
            | Input::AudioOpenFailed { .. }
            | Input::AudioAdvanced { .. }
            | Input::SegmentOpened { .. }
            | Input::AudioClosed { .. }
            | Input::AudioFailed { .. }
                if late =>
            {
                "late: audio"
            }
            _ => return,
        };
        self.visit(race);
    }
}

proptest! {
    // `PROPTEST_CASES` can only raise the number of cases.
    #![proptest_config(ProptestConfig {
        cases: ProptestConfig::default().cases.max(SEQUENCES),
        ..ProptestConfig::default()
    })]

    #[test]
    fn invariants_hold_for_any_sequence_of_inputs(scenario in scenario()) {
        World::play(scenario);
    }
}

/// The property above is worth something only if its sequences get to the
/// states where things can go wrong. With a fixed seed, so that it cannot fail
/// by chance. `--nocapture` prints the counts.
#[test]
fn generator_reaches_every_state() {
    const AT_LEAST: u32 = 20;

    let mut runner = TestRunner::new_with_rng(
        ProptestConfig::default(),
        TestRng::deterministic_rng(RngAlgorithm::ChaCha),
    );
    let mut visits = BTreeMap::<String, u32>::new();
    for _ in 0..SEQUENCES {
        let scenario = scenario().new_tree(&mut runner).unwrap().current();
        for (what, count) in World::play(scenario).visits {
            *visits.entry(what).or_default() += count;
        }
    }
    for (what, count) in &visits {
        println!("{count:>7}  {what}");
    }

    let mut expected: Vec<String> = [
        "idle, unloaded",
        "idle, loading",
        "idle, loaded",
        "shutting down",
        "model changed while loading",
        "model changed while loaded",
        "end: Keyword",
        "end: Stop",
        "end: NoSpeech",
        "end: Silence",
        "end: Timeout",
        "end: Busy",
        "end: Cancelled",
        "end: Internal",
        "end: MicDenied",
        "end: AudioFault",
        "end: ModelUnavailable",
        "end: Engine",
        "race: listen while draining",
        "race: stop while draining",
        "race: cancel while draining",
        "race: shutdown while draining",
        "race: audio starts while draining",
        "race: audio does not open while draining",
        "race: audio fails while draining",
        "race: audio closes while listening",
        "race: keyword while draining",
        "race: decode fails while draining",
        "race: load fails while draining",
        "race: decode fails after its session",
        "race: decode fails during the next session",
        "race: no speech known only after the maximum duration",
        "race: silence known only after the maximum duration",
        "race: load ends after its session",
        "race: load fails after its session",
        "race: timer expires during a session",
        "race: removal of the model of a session",
        "race: removal of a model loading for nobody",
        "race: removal of an idle model",
        "late: idle timer",
        "late: load",
        "late: decode",
        "late: segment",
        "late: audio",
    ]
    .map(Into::into)
    .into();
    for phase in [
        "listening, silent",
        "listening, speaking",
        "draining, closing",
        "draining, closed",
    ] {
        for model in ["loading", "loaded"] {
            for segments in ["none", "some"] {
                // With the capture closed and nothing to decode it is over.
                if (phase, segments) != ("draining, closed", "none") {
                    expected.push(format!("{phase}, {model}, {segments} undecoded"));
                }
            }
        }
    }
    let rare: Vec<_> = expected
        .iter()
        .filter(|what| visits.get(*what).copied().unwrap_or(0) < AT_LEAST)
        .collect();
    assert!(rare.is_empty(), "too few visits: {rare:?}");
}
