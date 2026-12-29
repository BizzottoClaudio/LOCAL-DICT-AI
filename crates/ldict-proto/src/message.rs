//! Messages exchanged by `local-dict-ai` and `local-dict-ai-daemon`.
//!
//! One connection carries one command. The client sends one [`Request`] and
//! reads [`Reply`] values up to the terminal one:
//!
//! | Request | Replies | Terminal |
//! |---|---|---|
//! | `Listen` | `Event`, any number; `Warning` | `Event(End)` |
//! | `Stop`, `Cancel` | | `Done` |
//! | `Status` | | `Status` |
//! | `Examine` | `Program`, then `Check`, any number | `Done` |
//! | `ListDevices` | | `Devices` |
//! | `ListModels` | | `Models` |
//! | `PullModel` | `Pull`, any number | `Done` |
//! | `RemoveModel`, `SetDefaultModel` | | `Done` |
//! | any, or unreadable | | `Error` |
//!
//! A `listen` that was understood is always refused with an `End`, so that
//! the consumers of `jsonl` see it; it gets an `Error` only if the request
//! cannot be read, for example because of its version.
//!
//! The client keeps the connection of a `listen` open for the whole session:
//! closing it cancels the session. The same goes for a `PullModel`, which can be
//! resumed. If the connection ends before the terminal reply, the daemon died.
//!
//! `local-dict-ai-daemon --examine` prints the replies to an `Examine` on its
//! stdout, for when there is no daemon to ask.
//!
//! New commands and fields are added here, together with a new
//! [`PROTOCOL_VERSION`](crate::PROTOCOL_VERSION); there is no negotiation.

use std::num::NonZeroU64;

use serde::{Deserialize, Serialize};

use crate::devices::InputDevice;
use crate::doctor::Check;
use crate::event::{ErrorKind, ListenEvent, SessionId};
use crate::models::{ModelInfo, PullProgress};

/// A command sent by the CLI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum Request {
    /// Start a session and stream its events.
    Listen(ListenRequest),
    /// End the session and let its `listen` return the text.
    Stop {
        /// Only this session, or whichever is in progress.
        session_id: Option<SessionId>,
    },
    /// End the session and discard its text.
    Cancel {
        /// Only this session, or whichever is in progress.
        session_id: Option<SessionId>,
    },
    /// Describe the daemon.
    Status,
    /// Look for what could prevent from dictating, without opening the
    /// microphone or loading a model.
    Examine,
    /// Describe the microphones, without opening any.
    ListDevices,
    /// Describe every model of the catalog.
    ListModels,
    /// Download a model, or verify the one that is there.
    PullModel {
        /// Id in the catalog.
        id: String,
    },
    /// Delete the file of a model and any unfinished download.
    RemoveModel {
        /// Id in the catalog.
        id: String,
    },
    /// Use a model for the sessions that do not choose one.
    SetDefaultModel {
        /// Id in the catalog.
        id: String,
    },
}

/// Parameters of a session. `None` means the default of the daemon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListenRequest {
    /// Id of the session; the CLI generates one if the caller did not.
    pub session_id: SessionId,
    /// PID of the CLI process, reported by `status`.
    pub client_pid: u32,
    /// Stop keywords, as written by the caller. May be empty.
    pub stop_keywords: Vec<String>,
    /// Leave the stop keyword in the text.
    pub keep_keyword: bool,
    /// Id or name of the microphone. It must be connected.
    pub device: Option<String>,
    /// Id in the catalog, or absolute path of a GGUF file.
    pub model: Option<String>,
    /// Code of the spoken language. The models that detect it ignore it.
    pub language: Option<String>,
    /// Terms to prefer, the most important first. Those of the configuration
    /// are added to them.
    pub vocabulary: Vec<String>,
    /// Maximum duration of the session, in milliseconds of audio.
    pub max_duration_ms: Option<NonZeroU64>,
    /// End the session if nobody speaks for this long, in milliseconds of
    /// audio. Without a value the check is off.
    pub no_speech_timeout_ms: Option<NonZeroU64>,
    /// End the session, with its text, after this much silence following some
    /// speech, in milliseconds of audio. Without a value the check is off.
    pub silence_timeout_ms: Option<NonZeroU64>,
}

/// An answer of the daemon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reply", content = "data", rename_all = "snake_case")]
pub enum Reply {
    /// Something happened in the session of this `listen`.
    Event(ListenEvent),
    /// Something in the request, or in the configuration, has no effect. The command goes on.
    Warning {
        /// Explanation for a person.
        message: String,
    },
    /// The command was accepted. For `stop` the text may still be on its way
    /// to the caller of `listen`.
    Done,
    /// Answer to `status`.
    Status(StatusReport),
    /// Who is answering an `Examine`. Sent at once.
    Program(ProgramInfo),
    /// One outcome of an `Examine`, as soon as it is known.
    Check(Check),
    /// Answer to `devices list`, in the order of the system.
    Devices(Vec<InputDevice>),
    /// The catalog, in its order.
    Models(Vec<ModelInfo>),
    /// How far a download has got.
    Pull(PullProgress),
    /// The command failed, or could not be read.
    Error {
        /// Class of the error; decides the exit code.
        error_kind: ErrorKind,
        /// Explanation for a person.
        message: String,
    },
}

/// The program that answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgramInfo {
    /// Its version.
    pub version: String,
    /// Its PID.
    pub process: u32,
}

/// State of the daemon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusReport {
    /// The session in progress, if any.
    pub session: Option<SessionStatus>,
    /// Whether a model is in memory.
    pub model: ModelState,
    /// Where the model runs: `CPU` or the name of a GPU. Only if it is loaded.
    pub model_device: Option<String>,
}

/// The session in progress.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionStatus {
    /// Id of the session.
    pub id: SessionId,
    /// PID of the process that started it.
    pub client_pid: u32,
    /// Time since it started, in milliseconds.
    pub age_ms: u64,
}

/// Whether a model is in memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelState {
    /// No model.
    Unloaded,
    /// A load is in progress.
    Loading,
    /// Ready to transcribe.
    Loaded,
}
