//! What crosses a process boundary: the private protocol between
//! `local-dict-ai` and `local-dict-ai-daemon`, and the parts of it that the CLI
//! republishes as its public contract.
//!
//! | Module | Stability |
//! |---|---|
//! | [`devices`] | Public: printed verbatim by `local-dict-ai devices list --format json` |
//! | [`doctor`] | Public: printed verbatim by `local-dict-ai doctor --format json` |
//! | [`event`] | Public: printed verbatim by `local-dict-ai listen --format jsonl` |
//! | [`exit`] | Public: the exit codes of `local-dict-ai` |
//! | [`models`] | Public: printed verbatim by `local-dict-ai models` with `--format json` |
//! | [`names`] | Public: the names of the programs |
//! | [`options`] | Public: the limits of the options |
//! | [`update`] | Public: printed verbatim by `local-dict-ai update --format json` |
//! | [`message`] | Private: may change together with [`PROTOCOL_VERSION`]; except [`StatusReport`], printed verbatim by `local-dict-ai status --format json` |
//! | [`codec`] | Private, except that the version stays readable by every version |
//!
//! This crate is the base of the workspace. It performs no I/O.

pub mod codec;
pub mod devices;
pub mod doctor;
pub mod event;
pub mod exit;
pub mod message;
pub mod models;
pub mod names;
pub mod options;
pub mod update;

pub use devices::InputDevice;
pub use doctor::{Check, CheckName, CheckStatus, Diagnosis, FilePaths, Permission};
pub use event::{CloseReason, DeviceInfo, End, ErrorKind, ListenEvent, SessionId, StopReason};
pub use exit::ExitCode;
pub use message::{
    ListenRequest, ModelState, ProgramInfo, Reply, Request, SessionStatus, StatusReport,
};
pub use models::{ModelFile, ModelInfo, PullProgress};
pub use update::{UpdateReport, UpdateState};

/// Version of the private protocol. Bump it on every incompatible change to
/// [`message`], [`event`], [`models`], [`devices`] or [`doctor`]; peers with different
/// versions refuse to talk.
pub const PROTOCOL_VERSION: u32 = 6;

/// Sample rate of all audio in the workspace. Audio is always mono `f32`, so
/// one sample is one unit of session time.
pub const SAMPLE_RATE_HZ: u32 = 16_000;
