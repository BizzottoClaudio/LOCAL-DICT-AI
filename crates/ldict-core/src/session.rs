//! The state machine of the daemon: `input -> new state + effects`.
//!
//! [`Machine`] is the single owner of two facts: which session is in progress
//! and what the state of the model is. Everything that happens is an
//! [`Input`]; everything the daemon must do is an [`Effect`]. Whoever drives
//! the machine feeds it one input at a time, from one thread, and executes
//! the effects in order, without waiting for their completion: the outcome of
//! an effect comes back as another input.
//!
//! # Life of a session
//!
//! ```text
//!                 Listen
//!   idle ───────────────────────> listening ── stop, max duration, audio fault
//!    ^                               │                    │
//!    │   cancel, client gone,        │                    v
//!    │   keyword, no speech,         │                draining: capture closed,
//!    │   open/load/decode failure    │                segments still to decode
//!    │                               │                    │
//!    └────────── End, Release <──────┴────────────────────┘
//! ```
//!
//! - `Listen` while a session exists, draining included, is refused with
//!   [`ErrorKind::Busy`].
//! - Capture and model load start together; `Decode` effects are held back
//!   until the model is loaded.
//! - The first cause of a stop is the reported one, with two exceptions. A
//!   keyword found while draining replaces it, because the dictation was
//!   already complete. A decode failure while draining replaces it too.
//! - `Cancel`, `ClientGone` and `Shutdown` end the session at once, in any
//!   phase, without waiting for the engine. `ClientGone` counts as a
//!   cancellation: its `End` is still produced, for a recipient that is gone.
//! - A keyword ends the session at its segment: later segments are dropped.
//! - The text of `End` is the emitted segments joined by one space; it is
//!   empty for a cancelled session.
//! - After a decode failure the model is considered unusable and is unloaded
//!   once the session is over.
//!
//! # Session time
//!
//! Session timeouts are measured in captured samples, reported by
//! [`Input::AudioAdvanced`], never by a clock.
//!
//! The no-speech timeout is disarmed only by a segment with text. When it
//! expires while a segment is open or waiting to be decoded, the decision
//! waits for that text.
//!
//! # Late inputs
//!
//! Effects are executed elsewhere, so their outcome can arrive when nobody
//! needs it any more. Runs, loads and idle timers are numbered: an input that
//! names one that is not current is ignored.
//!
//! # Invariants
//!
//! For any sequence of inputs:
//!
//! - at most one session exists;
//! - capture is open only while a session exists;
//! - every `Listen` gets exactly one `End`, and nothing after it;
//! - every run that got `OpenAudio` gets exactly one `Release`, as its last
//!   effect;
//! - `UnloadModel` is never requested while a session exists;
//! - `Decode` is never requested without a loaded model.

#![expect(
    unused_variables,
    dead_code,
    reason = "stub: remove when implementing the session"
)]

use std::path::PathBuf;
use std::time::Duration;

use ldict_proto::{CloseReason, DeviceInfo, ErrorKind, ListenEvent, ModelState, SessionId};

/// A connection to a client, numbered by the daemon and never reused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ClientId(pub u64);

/// An accepted session, numbered by the machine. Unlike [`SessionId`], which
/// the callers choose, it is never reused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RunId(pub u64);

/// A segment within its run, numbered by the daemon from 0 in closing order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SegmentId(pub u64);

/// A request to load a model, numbered by the machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LoadId(pub u64);

/// An arming of the idle timer, numbered by the machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct IdleId(pub u64);

/// Settings of the machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionConfig {
    /// Maximum duration of the sessions that do not ask for one.
    pub default_max_duration: Duration,
    /// How long an unused model stays in memory. `None` keeps it forever.
    pub idle_unload_after: Option<Duration>,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            default_max_duration: Duration::from_secs(5 * 60),
            idle_unload_after: Some(Duration::from_secs(60 * 60)),
        }
    }
}

/// A `listen` whose arguments have already been validated: keywords compiled,
/// model resolved to a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listen {
    /// Who receives the events.
    pub client: ClientId,
    /// PID of the client, for `status`.
    pub client_pid: u32,
    /// Id chosen by the caller, matched by `stop` and `cancel`.
    pub session_id: SessionId,
    /// Current time of the daemon's clock, for the age shown by `status`.
    pub started_at: Duration,
    /// GGUF file to use.
    pub model: PathBuf,
    /// Overrides [`SessionConfig::default_max_duration`].
    pub max_duration: Option<Duration>,
    /// `None` disables the check.
    pub no_speech_timeout: Option<Duration>,
}

/// Something that happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    /// A client asks for a session.
    Listen(Listen),
    /// A client asks to end the session and return the text.
    Stop {
        /// Who gets the [`Effect::Reply`].
        client: ClientId,
        /// Only this session, or whichever is in progress.
        session_id: Option<SessionId>,
    },
    /// A client asks to end the session and discard the text.
    Cancel {
        /// Who gets the [`Effect::Reply`].
        client: ClientId,
        /// Only this session, or whichever is in progress.
        session_id: Option<SessionId>,
    },
    /// A client disconnected or stopped reading. Cancels its session, if any.
    ClientGone {
        /// The connection that is gone.
        client: ClientId,
    },

    /// The first block of audio arrived.
    AudioStarted {
        /// Run it belongs to.
        run: RunId,
        /// Device in use.
        device: DeviceInfo,
    },
    /// The microphone could not be opened.
    AudioOpenFailed {
        /// Run it belongs to.
        run: RunId,
        /// One of the `Mic*` kinds.
        error_kind: ErrorKind,
        /// Explanation for a person.
        message: String,
    },
    /// More audio was captured. Sent after the segment inputs produced by the
    /// same audio, so that speech is known before the timeouts are evaluated.
    AudioAdvanced {
        /// Run it belongs to.
        run: RunId,
        /// Samples captured since the start of the run.
        captured_samples: u64,
    },
    /// The segmenter opened a segment.
    SegmentOpened {
        /// Run it belongs to.
        run: RunId,
    },
    /// The segmenter closed a segment, whose audio is ready to be decoded.
    SegmentClosed {
        /// Run it belongs to.
        run: RunId,
        /// Its number.
        segment: SegmentId,
        /// Why it was closed.
        close_reason: CloseReason,
        /// Silence before it, copied into the event.
        gap_ms: u64,
    },
    /// Capture ended after [`Effect::StopCapture`]. Sent after the last
    /// `SegmentClosed`.
    AudioClosed {
        /// Run it belongs to.
        run: RunId,
    },
    /// Capture broke. Like `AudioClosed`, it follows the last
    /// `SegmentClosed`: the audio captured before the fault is not lost. While
    /// already draining it counts as `AudioClosed`.
    AudioFailed {
        /// Run it belongs to.
        run: RunId,
        /// Explanation for a person.
        message: String,
    },

    /// A segment was transcribed and examined by the keyword matcher.
    SegmentDecoded {
        /// Run it belongs to.
        run: RunId,
        /// Its number.
        segment: SegmentId,
        /// Text to emit; may be empty.
        text: String,
        /// The stop keyword found at its end.
        keyword: Option<String>,
    },
    /// The engine failed on a segment, or panicked.
    DecodeFailed {
        /// Run it belongs to.
        run: RunId,
        /// Its number.
        segment: SegmentId,
        /// Explanation for a person.
        message: String,
    },

    /// A load completed.
    ModelLoaded {
        /// The request it answers.
        load: LoadId,
    },
    /// A load failed; no model is in memory.
    ModelLoadFailed {
        /// The request it answers.
        load: LoadId,
        /// Explanation for a person; names the model.
        message: String,
    },
    /// The idle timer expired.
    IdleElapsed {
        /// The arming it answers.
        idle: IdleId,
    },

    /// The daemon is shutting down. Ends the session with
    /// [`ErrorKind::Internal`] and its partial text; later `Listen` inputs are
    /// refused in the same way.
    Shutdown,
}

/// Something to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Send an event to the client of a `listen`. After [`ListenEvent::End`]
    /// the connection is closed.
    Send {
        /// The recipient. It may be gone already.
        client: ClientId,
        /// The event.
        event: ListenEvent,
    },
    /// Answer a `stop` or a `cancel`.
    Reply {
        /// The recipient. It may be gone already.
        client: ClientId,
        /// `Err` carries [`ErrorKind::NoSession`].
        result: Result<(), ErrorKind>,
    },

    /// Open the microphone and start a new segmentation. Answered by
    /// `AudioStarted` or `AudioOpenFailed`.
    OpenAudio {
        /// The new run.
        run: RunId,
    },
    /// Close the microphone, close the open segment, then report
    /// `AudioClosed`.
    StopCapture {
        /// The current run.
        run: RunId,
    },
    /// The run is over: close the microphone if it is still open, cancel the
    /// decodes in progress or queued, free all its audio.
    Release {
        /// The run that ended.
        run: RunId,
    },

    /// Transcribe a segment and apply the keyword matcher. Requested in
    /// segment order. Answered by `SegmentDecoded` or `DecodeFailed`.
    Decode {
        /// The current run.
        run: RunId,
        /// The segment.
        segment: SegmentId,
        /// Why it was closed, for the matcher.
        close_reason: CloseReason,
    },

    /// Load a model, dropping the one in memory first. Loads are executed one
    /// at a time, in order. Answered by `ModelLoaded` or `ModelLoadFailed`.
    LoadModel {
        /// Identifies the answer.
        load: LoadId,
        /// GGUF file.
        model: PathBuf,
    },
    /// Drop the model in memory.
    UnloadModel,
    /// Report `IdleElapsed` after this time, replacing the previous timer.
    /// Requested whenever a loaded model becomes unused.
    ArmIdleTimer {
        /// Identifies the answer.
        idle: IdleId,
        /// The delay.
        after: Duration,
    },
}

/// The current state, as shown by `status`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    /// The session in progress, draining included.
    pub session: Option<ActiveSession>,
    /// State of the model.
    pub model: ModelState,
}

/// The session in progress.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveSession {
    /// From [`Listen::session_id`].
    pub session_id: SessionId,
    /// From [`Listen::client_pid`].
    pub client_pid: u32,
    /// From [`Listen::started_at`].
    pub started_at: Duration,
}

/// The state machine. See the [module documentation](self).
#[derive(Debug)]
pub struct Machine {
    config: SessionConfig,
}

impl Machine {
    /// No session, no model.
    pub fn new(config: SessionConfig) -> Self {
        todo!("session")
    }

    /// Applies an input and returns the effects to execute, in order.
    pub fn handle(&mut self, input: Input) -> Vec<Effect> {
        todo!("session")
    }

    /// The current state.
    pub fn snapshot(&self) -> Snapshot {
        todo!("session")
    }
}
