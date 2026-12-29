//! What `local-dict-ai doctor` tells.
//!
//! The JSON form of [`Diagnosis`] is the public contract of
//! `local-dict-ai doctor --format json`, which prints one object:
//!
//! ```json
//! {
//!   "checks": [
//!     {"check":"versions","status":"ok","message":"local-dict-ai 0.1.0, local-dict-ai-daemon 0.1.0","remedy":null,"error_kind":null},
//!     {"check":"model","status":"problem","message":"whisper-small is not downloaded",
//!      "remedy":"run `local-dict-ai models pull whisper-small`","error_kind":"model_unavailable"}
//!   ],
//!   "paths": {"configuration":"/…/config.toml","models":"/…/models","log":"/…/daemon.log"}
//! }
//! ```
//!
//! Guarantees:
//!
//! - `checks` has every [`CheckName`] exactly once, in the order in which they
//!   are declared.
//! - `message` and `remedy` are for a person and can change; the rest does not.
//! - Nothing contains dictated text, or terms of the vocabulary.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::event::ErrorKind;
use crate::exit::ExitCode;
use crate::names::{APPLICATION, CLI};

/// Everything that `local-dict-ai doctor` found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diagnosis {
    /// One for each [`CheckName`].
    pub checks: Vec<Check>,
    /// Where the files are, whether they exist or not.
    pub paths: FilePaths,
}

/// The files of the service.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilePaths {
    /// `config.toml`.
    pub configuration: String,
    /// The directory of the models.
    pub models: String,
    /// The log of the daemon.
    pub log: String,
}

/// The outcome of one check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    /// What was checked.
    pub check: CheckName,
    /// How it went.
    pub status: CheckStatus,
    /// What was found, for a person.
    pub message: String,
    /// What to do about it, for a person.
    pub remedy: Option<String>,
    /// How a `listen` fails because of a problem, or could fail because of
    /// something unknown. `None` if it does not prevent from dictating.
    pub error_kind: Option<ErrorKind>,
}

/// What is checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckName {
    /// Those of CLI and daemon match.
    Versions,
    /// It answers or, if it is not running, it can be started.
    Daemon,
    /// The daemon starts at login, from the right place.
    Autostart,
    /// `config.toml` is valid, and in use.
    Configuration,
    /// The system lets the daemon use the microphone.
    Permission,
    /// The microphone that would be used.
    Microphone,
    /// The default model is on the disk.
    Model,
    /// The GPU that would be used, or the CPU.
    Gpu,
    /// Where the files are.
    Paths,
}

/// How a check went.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    /// Nothing to do.
    Ok,
    /// Something to know, or to do, but dictation works.
    Warning,
    /// Dictation does not work.
    Problem,
    /// It could not be checked.
    Unknown,
}

impl Diagnosis {
    /// Exit code of `local-dict-ai doctor`: the one that `listen` would have
    /// because of the first problem or, without problems, because of the first
    /// unknown that could be one.
    pub fn exit_code(&self) -> ExitCode {
        let first = |status| {
            let mut checks = self.checks.iter().filter(|check| check.status == status);
            checks.find_map(|check| check.error_kind)
        };
        first(CheckStatus::Problem)
            .or_else(|| first(CheckStatus::Unknown))
            .map_or(ExitCode::Success, ErrorKind::exit_code)
    }
}

impl Check {
    /// Nothing to do.
    pub fn ok(check: CheckName, message: impl Into<String>) -> Self {
        Self {
            check,
            status: CheckStatus::Ok,
            message: message.into(),
            remedy: None,
            error_kind: None,
        }
    }

    /// Dictation works all the same.
    pub fn warning(
        check: CheckName,
        message: impl Into<String>,
        remedy: impl Into<String>,
    ) -> Self {
        Self {
            status: CheckStatus::Warning,
            remedy: Some(remedy.into()),
            ..Self::ok(check, message)
        }
    }

    /// A `listen` fails with this error.
    pub fn problem(
        check: CheckName,
        error_kind: ErrorKind,
        message: impl Into<String>,
        remedy: impl Into<String>,
    ) -> Self {
        Self {
            status: CheckStatus::Problem,
            error_kind: Some(error_kind),
            ..Self::warning(check, message, remedy)
        }
    }

    /// Not checked, for the reason in the message.
    pub fn unknown(
        check: CheckName,
        error_kind: Option<ErrorKind>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            status: CheckStatus::Unknown,
            error_kind,
            ..Self::ok(check, message)
        }
    }
}

/// Whether the system lets a program use the microphone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Permission {
    /// It does.
    Authorized,
    /// The user, or a policy, said no.
    Denied,
    /// The user has not been asked yet. Only on macOS.
    NotDetermined,
    /// The system does not tell.
    Unknown,
}

impl Permission {
    /// Reads what [`Display`](fmt::Display) writes.
    pub fn parse(text: &str) -> Option<Self> {
        [
            Self::Authorized,
            Self::Denied,
            Self::NotDetermined,
            Self::Unknown,
        ]
        .into_iter()
        .find(|permission| permission.to_string() == text)
    }

    /// The check that finds this.
    pub fn check(self) -> Check {
        const NAME: CheckName = CheckName::Permission;
        match self {
            Self::Authorized => Check::ok(NAME, self.to_string()),
            Self::Denied => Check::problem(
                NAME,
                ErrorKind::MicDenied,
                self.to_string(),
                if cfg!(windows) {
                    "in Settings, Privacy & security, Microphone, let desktop apps access it".into()
                } else {
                    format!(
                        "in System Settings, Privacy & Security, Microphone, allow {APPLICATION}"
                    )
                },
            ),
            Self::NotDetermined => Check::problem(
                NAME,
                ErrorKind::MicNotDetermined,
                "macOS has not asked for it yet",
                format!("run `{CLI} doctor` in a terminal, and answer the request of macOS"),
            ),
            Self::Unknown => Check::unknown(
                NAME,
                // Windows may open the microphone all the same. On macOS that
                // could provoke the prompt, so it is not even tried.
                (!cfg!(windows)).then_some(ErrorKind::MicUnavailable),
                "the system does not tell",
            ),
        }
    }
}

impl fmt::Display for Permission {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Authorized => "authorized",
            Self::Denied => "denied",
            Self::NotDetermined => "not determined",
            Self::Unknown => "unknown",
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn diagnosis(checks: Vec<Check>) -> Diagnosis {
        let paths = FilePaths {
            configuration: "/c".into(),
            models: "/m".into(),
            log: "/l".into(),
        };
        Diagnosis { checks, paths }
    }

    #[test]
    fn diagnosis_has_the_documented_json_form() {
        let error_kind = ErrorKind::ModelUnavailable;
        let checks = vec![
            Check::ok(CheckName::Versions, "a"),
            Check::warning(CheckName::Autostart, "b", "c"),
            Check::problem(CheckName::Model, error_kind, "d", "e"),
            Check::unknown(CheckName::Gpu, None, "f"),
        ];
        assert_eq!(
            serde_json::to_value(diagnosis(checks)).unwrap(),
            json!({
                "checks": [
                    {"check": "versions", "status": "ok", "message": "a", "remedy": null, "error_kind": null},
                    {"check": "autostart", "status": "warning", "message": "b", "remedy": "c", "error_kind": null},
                    {"check": "model", "status": "problem", "message": "d", "remedy": "e", "error_kind": "model_unavailable"},
                    {"check": "gpu", "status": "unknown", "message": "f", "remedy": null, "error_kind": null},
                ],
                "paths": {"configuration": "/c", "models": "/m", "log": "/l"},
            })
        );
    }

    #[test]
    fn exit_code_is_the_one_of_the_first_problem() {
        let name = CheckName::Daemon;
        let ok = || Check::ok(name, "");
        let warning = || Check::warning(name, "", "");
        let problem = |error_kind| Check::problem(name, error_kind, "", "");
        let unknown = |error_kind| Check::unknown(name, error_kind, "");
        for (checks, code) in [
            (vec![ok(), warning(), unknown(None)], 0),
            (vec![ok(), unknown(Some(ErrorKind::Internal))], 70),
            (
                vec![
                    unknown(Some(ErrorKind::Internal)),
                    warning(),
                    problem(ErrorKind::MicDenied),
                    problem(ErrorKind::ModelUnavailable),
                ],
                5,
            ),
        ] {
            assert_eq!(diagnosis(checks).exit_code().code(), code);
        }
    }

    #[test]
    fn permission_is_read_as_it_is_written() {
        for text in ["authorized", "denied", "not determined", "unknown"] {
            assert_eq!(Permission::parse(text).unwrap().to_string(), text);
        }
        assert_eq!(Permission::parse("local-dict-ai-daemon: broken"), None);
    }
}
