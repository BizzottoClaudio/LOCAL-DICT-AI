//! The command line.

use std::hash::{BuildHasher, RandomState};
use std::num::NonZeroU64;
use std::path;

use clap::builder::NonEmptyStringValueParser;
use clap::{Args, Parser, Subcommand, ValueEnum};
use ldict_proto::names::CLI;
use ldict_proto::options::{check_language, check_term};
use ldict_proto::{ListenRequest, SessionId};

use crate::link::Start;

/// Local dictation: turns speech into text.
#[derive(Debug, Parser)]
#[command(name = CLI, version)]
pub struct Arguments {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Listen to the microphone and print what is said.
    Listen(ListenArguments),
    /// End the session in progress and let its `listen` print the text.
    Stop {
        /// Only if the session in progress is this one.
        #[arg(long, value_name = "ID")]
        session: Option<String>,
    },
    /// End the session in progress and discard its text.
    Cancel {
        /// Only if the session in progress is this one.
        #[arg(long, value_name = "ID")]
        session: Option<String>,
    },
    /// Show the session in progress and the state of the model.
    Status {
        #[arg(long, value_enum, default_value_t)]
        format: ReportFormat,
    },
    /// Show the microphones.
    Devices {
        #[command(flatten)]
        start: StartArguments,
        #[command(subcommand)]
        command: DevicesCommand,
    },
    /// List, download and remove the models.
    Models {
        #[command(flatten)]
        start: StartArguments,
        #[command(subcommand)]
        command: ModelsCommand,
    },
    /// Install, start and stop the daemon.
    #[command(subcommand)]
    Service(ServiceCommand),
    /// The configuration file of the daemon.
    #[command(subcommand)]
    Config(PathCommand),
    /// The log of the daemon.
    #[command(subcommand)]
    Logs(PathCommand),
    /// Look for what prevents from dictating, and tell what to do about it. On
    /// macOS, in a terminal, also let the system ask for the microphone if it
    /// has not done it yet.
    Doctor {
        #[arg(long, value_enum, default_value_t)]
        format: ReportFormat,
    },
    /// Install the latest release from GitHub, if it is newer, and restart the
    /// daemon. If the new version does not start, the previous one comes back.
    /// Refused during a dictation.
    Update {
        /// Only tell whether there is a newer release.
        #[arg(long)]
        check: bool,
        /// `json` prints an object per line: the progress of the download, then
        /// the outcome.
        #[arg(long, value_enum, default_value_t)]
        format: ReportFormat,
    },
}

#[derive(Debug, Clone, Copy, Subcommand)]
pub enum PathCommand {
    /// Print where the file is, even if it does not exist yet.
    Path,
}

/// For the commands that start the daemon if it is not running.
#[derive(Debug, Clone, Copy, Args)]
pub struct StartArguments {
    /// Fail if the daemon is not running, instead of starting it.
    #[arg(long, global = true)]
    no_start: bool,
}

impl From<StartArguments> for Start {
    fn from(arguments: StartArguments) -> Self {
        if arguments.no_start {
            Self::Never
        } else {
            Self::IfNeeded
        }
    }
}

#[derive(Debug, Clone, Copy, Subcommand)]
pub enum ServiceCommand {
    /// Start the daemon now and whenever this user logs in. Can be repeated,
    /// for example after moving the programs. On macOS, only for the
    /// `local-dict-ai` inside the application built by
    /// `scripts/macos/bundle.sh`.
    Install,
    /// Stop the daemon and do not start it at login any more. Configuration,
    /// models and logs stay.
    Uninstall,
    /// Start the daemon, if it is not running.
    Start,
    /// Stop the daemon, if it is running. A session in progress ends with the
    /// text dictated so far.
    Stop,
    /// Stop the daemon, if it is running, and start it.
    Restart,
}

#[derive(Debug, Subcommand)]
pub enum DevicesCommand {
    /// Show name and id of the microphones that are connected; `*` marks the
    /// default one of the system.
    List {
        #[arg(long, value_enum, default_value_t)]
        format: ReportFormat,
    },
}

#[derive(Debug, Subcommand)]
pub enum ModelsCommand {
    /// Show the known models and which of them are downloaded.
    List {
        #[arg(long, value_enum, default_value_t)]
        format: ReportFormat,
    },
    /// Download a model, resuming an earlier attempt. A model that is already
    /// there is verified.
    Pull {
        id: String,
        /// `text` shows the progress on stderr; `json` prints it to stdout, one
        /// object per line.
        #[arg(long, value_enum, default_value_t)]
        format: ReportFormat,
    },
    /// Delete a model from the disk, and from memory if it is loaded.
    Rm { id: String },
    /// Use a model, already downloaded, whenever `listen` has no `--model`.
    Default { id: String },
}

#[derive(Debug, Args)]
pub struct ListenArguments {
    /// End the session when this is said at the end of a sentence. Can be
    /// repeated.
    #[arg(long = "stop-keyword", value_name = "TEXT")]
    stop_keywords: Vec<String>,
    /// Id of the session, for `stop` and `cancel`. Generated if missing.
    #[arg(long, value_name = "ID", value_parser = NonEmptyStringValueParser::new())]
    session_id: Option<String>,
    /// Microphone to use, by id or by name, instead of the configured one or of
    /// the default one of the system: see `devices list`.
    #[arg(long, value_name = "ID|NAME", value_parser = NonEmptyStringValueParser::new())]
    device: Option<String>,
    /// Model to use instead of the default one: an id from `models list`, or a
    /// GGUF file.
    #[arg(long, value_name = "ID|PATH", value_parser = model)]
    model: Option<String>,
    /// Language spoken, such as `it`, instead of the configured one. Parakeet
    /// detects it on its own.
    #[arg(long, value_name = "CODE", value_parser = language)]
    language: Option<String>,
    /// Term that the model should prefer, for example a technical one, written
    /// as it should appear. Can be repeated: the first ones count more. Added
    /// to the configured ones.
    #[arg(long, value_name = "TERM", value_parser = term)]
    vocabulary: Vec<String>,
    /// Maximum duration of the session.
    #[arg(long, value_name = "SECONDS", value_parser = milliseconds)]
    timeout: Option<NonZeroU64>,
    /// End the session if nobody starts speaking for this long.
    #[arg(long, value_name = "SECONDS", value_parser = milliseconds)]
    no_speech_timeout: Option<NonZeroU64>,
    /// End the session, with its text, after this much silence following some
    /// speech.
    #[arg(long, value_name = "SECONDS", value_parser = milliseconds)]
    silence_timeout: Option<NonZeroU64>,
    /// Cancel the session when stdin is closed, for example because the
    /// application that started this command is gone. What stdin contains is
    /// discarded.
    #[arg(long)]
    pub cancel_on_stdin_eof: bool,
    /// `text` prints the final text; `jsonl` prints one event per line, as it
    /// happens.
    #[arg(long, value_enum, default_value_t)]
    pub format: ListenFormat,
    /// Leave the stop keyword in the text.
    #[arg(long)]
    keep_keyword: bool,
    #[command(flatten)]
    pub start: StartArguments,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, ValueEnum)]
pub enum ListenFormat {
    #[default]
    Text,
    Jsonl,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, ValueEnum)]
pub enum ReportFormat {
    #[default]
    Text,
    Json,
}

impl From<ListenArguments> for ListenRequest {
    fn from(arguments: ListenArguments) -> Self {
        Self {
            session_id: SessionId(arguments.session_id.unwrap_or_else(random_id)),
            client_pid: std::process::id(),
            stop_keywords: arguments.stop_keywords,
            keep_keyword: arguments.keep_keyword,
            device: arguments.device,
            model: arguments.model,
            language: arguments.language,
            vocabulary: arguments.vocabulary,
            max_duration_ms: arguments.timeout,
            no_speech_timeout_ms: arguments.no_speech_timeout,
            silence_timeout_ms: arguments.silence_timeout,
        }
    }
}

/// Unique enough to tell a session from those of other applications.
fn random_id() -> String {
    // The keys of the hasher come from the random generator of the system.
    let random = RandomState::new().hash_one(std::process::id());
    format!("{random:016x}")
}

/// An id stays as it is. Anything else is a path, made absolute because the
/// daemon has another current directory.
fn model(model: &str) -> Result<String, String> {
    if ldict_models::find(model).is_some() {
        return Ok(model.into());
    }
    let path = path::absolute(model).map_err(|error| error.to_string())?;
    path.into_os_string()
        .into_string()
        .map_err(|path| format!("not valid Unicode: {}", path.display()))
}

fn language(code: &str) -> Result<String, String> {
    check_language(code).map_err(|error| error.to_string())?;
    Ok(code.into())
}

fn term(term: &str) -> Result<String, String> {
    check_term(term).map_err(|error| error.to_string())?;
    Ok(term.into())
}

/// Parses a number of seconds, possibly with decimals.
fn milliseconds(seconds: &str) -> Result<NonZeroU64, String> {
    seconds
        .parse()
        .ok()
        .filter(|seconds: &f64| seconds.is_finite())
        // The conversion saturates, and maps negative numbers to zero.
        .and_then(|seconds| NonZeroU64::new((seconds * 1000.0).round() as u64))
        .ok_or_else(|| "not a positive number of seconds".into())
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    #[test]
    fn definition_is_consistent() {
        Arguments::command().debug_assert();
    }

    fn listen(arguments: &[&str]) -> Result<ListenRequest, clap::Error> {
        let arguments = [&["local-dict-ai", "listen"], arguments].concat();
        match Arguments::try_parse_from(arguments)?.command {
            Command::Listen(arguments) => Ok(arguments.into()),
            other => panic!("not a listen: {other:?}"),
        }
    }

    #[test]
    fn options_of_listen_reach_the_request() {
        let request = listen(&[
            "--stop-keyword=fine dettatura",
            "--stop-keyword=così è",
            "--session-id=a1",
            "--timeout=90",
            "--no-speech-timeout=2.5",
            "--silence-timeout=1.5",
            "--keep-keyword",
            "--language=en",
            "--vocabulary=pull request",
            "--vocabulary=caffè",
            "--device=Microfono (USB)",
        ])
        .unwrap();
        assert_eq!(request.stop_keywords, ["fine dettatura", "così è"]);
        assert_eq!(request.session_id.0, "a1");
        assert_eq!(request.client_pid, std::process::id());
        assert_eq!(request.max_duration_ms, NonZeroU64::new(90_000));
        assert_eq!(request.no_speech_timeout_ms, NonZeroU64::new(2_500));
        assert_eq!(request.silence_timeout_ms, NonZeroU64::new(1_500));
        assert!(request.keep_keyword);
        assert_eq!(request.model, None);
        assert_eq!(request.device.as_deref(), Some("Microfono (USB)"));
        assert_eq!(request.language.as_deref(), Some("en"));
        assert_eq!(request.vocabulary, ["pull request", "caffè"]);
    }

    #[test]
    fn generated_session_ids_differ() {
        let id = || listen(&[]).unwrap().session_id;
        assert_ne!(id(), id());
    }

    #[test]
    fn model_id_reaches_the_request_unchanged() {
        for model in ldict_models::CATALOG {
            let request = listen(&["--model", model.id]).unwrap();
            assert_eq!(request.model.as_deref(), Some(model.id));
        }
        // Whatever is not exactly an id is a path.
        let request = listen(&["--model", "./whisper-small"]).unwrap();
        assert!(path::Path::new(&request.model.unwrap()).is_absolute());
    }

    #[test]
    fn relative_model_path_resolved_by_cli() {
        let request = listen(&["--model", "models/a.gguf"]).unwrap();
        let expected = std::env::current_dir().unwrap().join("models/a.gguf");
        assert_eq!(
            path::Path::new(&request.model.unwrap()),
            path::absolute(expected).unwrap()
        );
    }

    #[test]
    fn meaningless_values_are_usage_errors() {
        for argument in [
            "--timeout=0",
            "--timeout=0.0001",
            "--timeout=-1",
            "--timeout=inf",
            "--timeout=nan",
            "--timeout=soon",
            "--no-speech-timeout=0",
            "--silence-timeout=0",
            "--session-id=",
            "--model=",
            "--device=",
            "--format=json",
            "--language=",
            "--language=italiano",
            "--vocabulary=",
            "--vocabulary=<|endoftext|>",
        ] {
            let error = listen(&[argument]).unwrap_err();
            assert_eq!(error.exit_code(), 2, "{argument}");
        }
    }
}
