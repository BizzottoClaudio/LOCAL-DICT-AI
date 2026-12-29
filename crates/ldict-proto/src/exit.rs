//! Exit codes of `local-dict-ai`, and how they follow from the outcome of a
//! command.

use crate::event::{End, ErrorKind, StopReason};

/// Exit code of `local-dict-ai`. The numbers are a public contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum ExitCode {
    /// The session, or the command, completed.
    Success = 0,
    /// The session ended without text, and not because of a keyword.
    NoText = 1,
    /// Invalid arguments.
    Usage = 2,
    /// Daemon unreachable or protocol mismatch. Nothing started; retry is safe.
    Unavailable = 3,
    /// Another session is in progress, or the model is in use.
    Busy = 4,
    /// Microphone denied, not yet authorized or missing.
    Microphone = 5,
    /// Model not downloaded or not loadable, or download failed.
    Model = 6,
    /// Truncated at the maximum duration.
    Truncated = 7,
    /// Capture broke during the session.
    AudioFault = 8,
    /// `stop` or `cancel` without a matching session.
    NoSession = 9,
    /// Internal error, including a daemon that dies during a session.
    Internal = 70,
    /// Cancelled.
    Cancelled = 130,
}

impl ExitCode {
    /// The process exit status.
    pub fn code(self) -> u8 {
        self as u8
    }

    /// Whether `listen --format text` prints the final text for this outcome.
    /// It does not affect `jsonl`, which always prints every event.
    pub fn prints_text(self) -> bool {
        match self {
            Self::Success | Self::Truncated | Self::AudioFault | Self::Internal => true,
            Self::NoText
            | Self::Usage
            | Self::Unavailable
            | Self::Busy
            | Self::Microphone
            | Self::Model
            | Self::NoSession
            | Self::Cancelled => false,
        }
    }
}

impl From<ExitCode> for std::process::ExitCode {
    fn from(code: ExitCode) -> Self {
        code.code().into()
    }
}

impl ErrorKind {
    /// Exit code of a command that failed with this error.
    pub fn exit_code(self) -> ExitCode {
        match self {
            Self::Usage => ExitCode::Usage,
            Self::DaemonUnreachable | Self::ProtocolMismatch => ExitCode::Unavailable,
            Self::Busy => ExitCode::Busy,
            Self::MicDenied | Self::MicNotDetermined | Self::MicUnavailable => ExitCode::Microphone,
            Self::ModelUnavailable => ExitCode::Model,
            Self::AudioFault => ExitCode::AudioFault,
            Self::NoSession => ExitCode::NoSession,
            Self::Engine | Self::Internal => ExitCode::Internal,
            Self::Cancelled => ExitCode::Cancelled,
        }
    }
}

impl End {
    /// Exit code of `local-dict-ai listen` for this outcome.
    ///
    /// An error keeps its own code whatever the text. Otherwise an empty text
    /// is [`ExitCode::NoText`], even at the maximum duration, unless the
    /// session was stopped by a keyword.
    pub fn exit_code(&self) -> ExitCode {
        match &self.reason {
            StopReason::Error { error_kind, .. } => error_kind.exit_code(),
            StopReason::Keyword { .. } => ExitCode::Success,
            StopReason::Stop | StopReason::Silence | StopReason::NoSpeech | StopReason::Timeout
                if self.text.is_empty() =>
            {
                ExitCode::NoText
            }
            StopReason::Stop | StopReason::Silence | StopReason::NoSpeech => ExitCode::Success,
            StopReason::Timeout => ExitCode::Truncated,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::ListenEvent;

    /// Every `stop_reason` and error, with and without text, in both formats.
    #[test]
    fn exit_code_matrix() {
        let keyword = StopReason::Keyword {
            keyword: "fine dettatura".into(),
        };
        let error = |error_kind| StopReason::Error {
            error_kind,
            message: "details".into(),
        };
        // (reason, exit code with text, exit code without, prints the text)
        let matrix = [
            (keyword, 0, 0, true),
            (StopReason::Stop, 0, 1, true),
            (StopReason::Silence, 0, 1, true),
            (StopReason::NoSpeech, 0, 1, true),
            (StopReason::Timeout, 7, 1, true),
            (error(ErrorKind::Usage), 2, 2, false),
            (error(ErrorKind::DaemonUnreachable), 3, 3, false),
            (error(ErrorKind::ProtocolMismatch), 3, 3, false),
            (error(ErrorKind::Busy), 4, 4, false),
            (error(ErrorKind::MicDenied), 5, 5, false),
            (error(ErrorKind::MicNotDetermined), 5, 5, false),
            (error(ErrorKind::MicUnavailable), 5, 5, false),
            (error(ErrorKind::ModelUnavailable), 6, 6, false),
            (error(ErrorKind::AudioFault), 8, 8, true),
            (error(ErrorKind::NoSession), 9, 9, false),
            (error(ErrorKind::Engine), 70, 70, true),
            (error(ErrorKind::Internal), 70, 70, true),
            (error(ErrorKind::Cancelled), 130, 130, false),
        ];

        for (reason, with_text, without_text, prints_text) in matrix {
            for (text, expected) in [("ciao", with_text), ("", without_text)] {
                let end = End {
                    text: text.into(),
                    reason: reason.clone(),
                };

                // Format `text`: the exit code, and whether the text is printed.
                let code = end.exit_code();
                assert_eq!(code.code(), expected, "{end:?}");
                if !text.is_empty() {
                    assert_eq!(code.prints_text(), prints_text, "{end:?}");
                }

                // Format `jsonl`: the printed event leads to the same code.
                let line = serde_json::to_string(&ListenEvent::End(end.clone())).unwrap();
                let ListenEvent::End(read) = serde_json::from_str(&line).unwrap() else {
                    panic!("not an end event: {line}");
                };
                assert_eq!(read, end);
                assert_eq!(read.exit_code().code(), expected, "{line}");
            }
        }
    }
}
