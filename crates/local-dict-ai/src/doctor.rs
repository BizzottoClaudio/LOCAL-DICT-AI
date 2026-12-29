//! `local-dict-ai doctor`.
//!
//! It looks, and changes nothing. What only the daemon knows comes from the one
//! that is running; what that one does not tell, whatever the reason, comes
//! from the `local-dict-ai-daemon` of this installation, executed for the
//! occasion. Everybody has a limit of time, so that it always ends.
//!
//! The only exception is the permission on macOS: see [`run`].

use std::io::{self, IsTerminal};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use ldict_ipc::paths::Paths;
use ldict_ipc::{ConnectError, NativeTransport, Transport};
use ldict_proto::names::{CLI, DAEMON};
use ldict_proto::{
    Check, CheckName, CheckStatus, Diagnosis, ErrorKind, ExitCode, FilePaths, ProgramInfo, Reply,
    Request,
};

use crate::arguments::ReportFormat;
use crate::link::{self, Failure, Replies};
use crate::{diagnose, fail, print_report, service};

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// How long a program can take to start: a new one may have to wait for the
/// antivirus.
const START_LIMIT: Duration = Duration::from_secs(20);

/// How long a single check can take: a little more than the audio system has to
/// list the microphones.
const CHECK_LIMIT: Duration = Duration::from_secs(12);

/// Prints the diagnosis. If macOS has not asked for the microphone yet, has it
/// ask, provided that there is somebody to answer.
pub fn run(format: ReportFormat) -> ExitCode {
    let paths = match link::paths() {
        Ok(paths) => paths,
        Err(failure) => return fail(&failure),
    };
    let mut diagnosis = examine(&paths);
    let undecided = |check: &Check| check.error_kind == Some(ErrorKind::MicNotDetermined);
    if diagnosis.checks.iter().any(undecided) && format == ReportFormat::Text && is_attended() {
        if let Err(failure) = service::request_microphone() {
            let code = fail(&failure);
            if code == ExitCode::Cancelled {
                return code;
            }
        }
        diagnosis = examine(&paths);
    }
    match print_report(&diagnosis, format, describe) {
        ExitCode::Success => diagnosis.exit_code(),
        code => code,
    }
}

/// After an installation, tells how to get a model if there is none to dictate
/// with. Whatever else goes wrong is left to `local-dict-ai doctor`.
pub fn suggest_model() {
    let Ok(paths) = link::paths() else { return };
    let answer = ask_daemon(&paths, Some(CheckName::Model));
    let check = answer.and_then(|answer| answer.check(CheckName::Model));
    if let Some(check) = check.filter(|check| check.status == CheckStatus::Problem) {
        let remedy = check.remedy.unwrap_or_default();
        diagnose(format_args!("{}: {remedy}", check.message));
    }
}

fn is_attended() -> bool {
    io::stdin().is_terminal() && io::stdout().is_terminal() && io::stderr().is_terminal()
}

fn examine(paths: &Paths) -> Diagnosis {
    let daemon = ask_daemon(paths, None);
    let program = match &daemon {
        Some(Answer { failure: None, .. }) => Answer::default(),
        _ => ask_program(),
    };
    let told = |name| {
        let found = daemon.as_ref().and_then(|daemon| daemon.check(name));
        found.or_else(|| program.check(name)).unwrap_or_else(|| {
            let message = match &program.failure {
                Some(failure) => format!("{DAEMON} does not tell: {}", failure.message),
                None => format!("{DAEMON} does not tell"),
            };
            Check::unknown(name, Some(ErrorKind::Internal), message)
        })
    };
    // Executed from here, the program tells the permission of the terminal.
    #[cfg(target_os = "macos")]
    let permission = {
        let seen = daemon.as_ref();
        service::permission(seen.and_then(|daemon| daemon.check(CheckName::Permission)))
    };
    #[cfg(not(target_os = "macos"))]
    let permission = told(CheckName::Permission);

    let file_paths = FilePaths {
        configuration: paths.config.display().to_string(),
        models: paths.data.join("models").display().to_string(),
        log: paths.log_file().display().to_string(),
    };
    Diagnosis {
        checks: vec![
            versions(daemon.as_ref(), &program),
            reachable(daemon.as_ref()),
            service::autostart(paths),
            told(CheckName::Configuration),
            permission,
            told(CheckName::Microphone),
            told(CheckName::Model),
            told(CheckName::Gpu),
            Check::ok(
                CheckName::Paths,
                format!(
                    "configuration {}\nmodels {}\nlog {}",
                    file_paths.configuration, file_paths.models, file_paths.log
                ),
            ),
        ],
        paths: file_paths,
    }
}

/// What a program answered to an `Examine`.
#[derive(Default)]
struct Answer {
    program: Option<ProgramInfo>,
    checks: Vec<Check>,
    /// Why there is not everything.
    failure: Option<Failure>,
}

impl Answer {
    fn check(&self, name: CheckName) -> Option<Check> {
        self.checks
            .iter()
            .find(|check| check.check == name)
            .cloned()
    }

    fn failed(failure: impl Into<Failure>) -> Self {
        Self {
            failure: Some(failure.into()),
            ..Self::default()
        }
    }

    /// Reads the replies up to the last one, or to the check `until`, or for as
    /// long as they come in time.
    fn read(mut replies: Replies, first_limit: Duration, until: Option<CheckName>) -> Self {
        let (sender, receiver) = mpsc::channel();
        // Nobody waits for this thread if it stays blocked.
        thread::spawn(move || {
            loop {
                let reply = replies.next();
                let is_last = !matches!(reply, Ok(Reply::Program(_) | Reply::Check(_)));
                if sender.send(reply).is_err() || is_last {
                    break;
                }
            }
        });
        let mut answer = Self::default();
        let mut limit = first_limit;
        answer.failure = loop {
            match receiver.recv_timeout(limit) {
                Ok(Ok(Reply::Program(program))) => answer.program = Some(program),
                Ok(Ok(Reply::Check(check))) => {
                    let is_enough = until == Some(check.check);
                    answer.checks.push(check);
                    if is_enough {
                        break None;
                    }
                }
                Ok(Ok(Reply::Done)) => break None,
                Ok(Ok(Reply::Error {
                    error_kind,
                    message,
                })) => {
                    break Some(Failure {
                        error_kind,
                        message,
                    });
                }
                Ok(Ok(_)) => break Some(Failure::unexpected_reply()),
                Ok(Err(failure)) => break Some(failure),
                Err(_) => {
                    let message = format!("no answer in {} seconds", limit.as_secs());
                    break Some(Failure::unreachable(message));
                }
            }
            limit = CHECK_LIMIT;
        };
        answer
    }
}

/// `None` if there is no daemon running. Does not wait for what comes after the
/// check `until`.
fn ask_daemon(paths: &Paths, until: Option<CheckName>) -> Option<Answer> {
    match NativeTransport::new(&paths.data).connect(link::TIMEOUT) {
        Err(ConnectError::NotRunning) => None,
        Err(error) => Some(Answer::failed(error)),
        Ok(connection) => {
            // The writer keeps the connection open.
            let (replies, _writer) = link::request(connection, &Request::Examine);
            Some(Answer::read(replies, link::TIMEOUT, until))
        }
    }
}

/// Asks the `local-dict-ai-daemon` next to this program, without making it a
/// daemon.
fn ask_program() -> Answer {
    let failed = |message: String| {
        Answer::failed(Failure {
            error_kind: ErrorKind::Internal,
            message,
        })
    };
    let program = match service::daemon_program() {
        Ok(program) => program,
        Err(failure) => return Answer::failed(failure),
    };
    let mut command = Command::new(&program);
    command
        .arg("--examine")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => return failed(format!("{}: {error}", program.display())),
    };
    let output = child.stdout.take().expect("stdout is a pipe");
    let answer = Answer::read(Replies::new(Box::new(output)), START_LIMIT, None);
    // It has nothing more to say. Not waited for: it may be blocked in a driver.
    let _ = child.kill();
    answer
}

fn versions(daemon: Option<&Answer>, program: &Answer) -> Check {
    const NAME: CheckName = CheckName::Versions;
    let reinstall = service::reinstall();
    let (answer, name, remedy) = match daemon {
        // The installed one may be of another version, too.
        Some(daemon) => (
            daemon,
            format!("the running {DAEMON}"),
            format!("run `{CLI} service restart`; if it is not enough, {reinstall}"),
        ),
        None => (program, DAEMON.to_owned(), reinstall),
    };
    match (&answer.program, &answer.failure) {
        (Some(ProgramInfo { version, .. }), _) if version == VERSION => {
            Check::ok(NAME, format!("{CLI} {VERSION}, {name} {version}"))
        }
        (Some(ProgramInfo { version, .. }), _) => {
            Check::warning(NAME, format!("{CLI} {VERSION}, {name} {version}"), remedy)
        }
        (None, Some(failure)) if failure.error_kind == ErrorKind::ProtocolMismatch => {
            Check::problem(
                NAME,
                failure.error_kind,
                format!(
                    "{CLI} {VERSION} and {name} do not match: {}",
                    failure.message
                ),
                remedy,
            )
        }
        (None, _) => Check::unknown(
            NAME,
            None,
            format!("{CLI} {VERSION}, {name} does not tell its version"),
        ),
    }
}

fn reachable(daemon: Option<&Answer>) -> Check {
    const NAME: CheckName = CheckName::Daemon;
    let Some(daemon) = daemon else {
        return service::stopped();
    };
    match (&daemon.program, &daemon.failure) {
        (Some(program), _) => Check::ok(NAME, format!("running, process {}", program.process)),
        // The problem is its version.
        (None, Some(failure)) if failure.error_kind == ErrorKind::ProtocolMismatch => {
            Check::ok(NAME, "running")
        }
        (None, failure) => {
            let reason = failure.as_ref().map_or("", |failure| &failure.message);
            Check::problem(
                NAME,
                ErrorKind::DaemonUnreachable,
                format!("it is there, but does not work: {reason}"),
                format!("run `{CLI} service restart`"),
            )
        }
    }
}

/// A line for each check, followed by its remedy.
fn describe(diagnosis: &Diagnosis) -> String {
    let mut lines = Vec::new();
    for check in &diagnosis.checks {
        let status = match check.status {
            CheckStatus::Ok => "ok",
            CheckStatus::Warning => "warning",
            CheckStatus::Problem => "PROBLEM",
            CheckStatus::Unknown => "unknown",
        };
        let name = match check.check {
            CheckName::Versions => "versions",
            CheckName::Daemon => "daemon",
            CheckName::Autostart => "start at login",
            CheckName::Configuration => "configuration",
            CheckName::Permission => "permission",
            CheckName::Microphone => "microphone",
            CheckName::Model => "default model",
            CheckName::Gpu => "GPU",
            CheckName::Paths => "paths",
        };
        let remedy = check.remedy.iter().map(|remedy| format!("-> {remedy}"));
        let text = check.message.lines().map(Into::into).chain(remedy);
        for (index, line) in text.enumerate() {
            let (status, name) = if index == 0 { (status, name) } else { ("", "") };
            lines.push(format!("{status:7}  {name:14}  {line}"));
        }
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_has_the_remedy_under_the_problem() {
        let checks = vec![
            Check::ok(CheckName::Daemon, "running"),
            Check::problem(CheckName::Gpu, ErrorKind::ModelUnavailable, "a\nb", "c"),
        ];
        let paths = FilePaths {
            configuration: String::new(),
            models: String::new(),
            log: String::new(),
        };
        assert_eq!(
            describe(&Diagnosis { checks, paths }),
            "ok       daemon          running\n\
             PROBLEM  GPU             a\n\
             \x20                        b\n\
             \x20                        -> c"
        );
    }
}
