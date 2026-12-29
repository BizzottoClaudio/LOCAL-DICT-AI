//! `local-dict-ai`, the command line client: the public interface of the
//! service.
//!
//! What it prints to stdout and its exit codes are a contract, defined in
//! [`ldict_proto`]. Everything else goes to stderr.

mod arguments;
mod devices;
mod doctor;
mod link;
mod listen;
mod models;
mod service;
mod update;
mod watch;

use std::fmt::Display;
use std::io::{self, Write};
use std::path::PathBuf;

use clap::Parser;
use ldict_ipc::paths::Paths;
use ldict_proto::names::CLI;
use ldict_proto::{ErrorKind, ExitCode, ModelState, Reply, Request, SessionId, StatusReport};
use serde::Serialize;

use arguments::{Arguments, Command, PathCommand, ReportFormat};
use link::{Failure, Start};

fn main() -> std::process::ExitCode {
    // On a usage error, prints it and exits with `ExitCode::Usage`.
    let code = match Arguments::parse().command {
        Command::Listen(arguments) => listen::run(arguments),
        Command::Stop { session } => {
            let session_id = session.map(SessionId);
            command(&Request::Stop { session_id }, Start::Never)
        }
        Command::Cancel { session } => {
            let session_id = session.map(SessionId);
            command(&Request::Cancel { session_id }, Start::Never)
        }
        Command::Status { format } => status(format),
        Command::Devices { start, command } => devices::run(command, start.into()),
        Command::Models { start, command } => models::run(command, start.into()),
        Command::Service(command) => service::run(command),
        Command::Config(PathCommand::Path) => print_path(|paths| paths.config),
        Command::Logs(PathCommand::Path) => print_path(|paths| paths.log_file()),
        Command::Doctor { format } => doctor::run(format),
        Command::Update { check, format } => update::run(check, format),
    };
    code.into()
}

/// Writes a message for a person to stderr.
fn diagnose(message: impl Display) {
    // `eprintln` panics if nobody can read it.
    let _ = writeln!(io::stderr(), "{CLI}: {message}");
}

/// Writes to stdout at once. The bytes are UTF-8 whatever the code page.
fn print(line: &str) -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "{line}")?;
    stdout.flush()
}

/// The exit code of a command whose stdout cannot be written. That nobody is
/// interested any longer is not worth a message.
fn output_failed(error: &io::Error) -> ExitCode {
    if error.kind() == io::ErrorKind::BrokenPipe {
        return ExitCode::Cancelled;
    }
    diagnose(format_args!("cannot write to stdout: {error}"));
    ExitCode::Internal
}

fn command(request: &Request, start: Start) -> ExitCode {
    match ask(request, start) {
        Ok(_) => ExitCode::Success,
        Err(failure) => fail(&failure),
    }
}

fn status(format: ReportFormat) -> ExitCode {
    match ask(&Request::Status, Start::Never) {
        Ok(Reply::Status(report)) => print_report(&report, format, describe),
        Ok(_) => fail(&Failure::unexpected_reply()),
        Err(failure) => fail(&failure),
    }
}

/// Prints the answer to a query, `described` for a person or in JSON.
fn print_report<T: Serialize>(
    report: &T,
    format: ReportFormat,
    described: impl FnOnce(&T) -> String,
) -> ExitCode {
    let text = match format {
        ReportFormat::Text => described(report),
        ReportFormat::Json => serde_json::to_string(report).expect("a report has a JSON form"),
    };
    match print(&text) {
        Ok(()) => ExitCode::Success,
        Err(error) => output_failed(&error),
    }
}

fn print_path(choose: impl FnOnce(Paths) -> PathBuf) -> ExitCode {
    match link::paths() {
        Ok(paths) => match print(&choose(paths).display().to_string()) {
            Ok(()) => ExitCode::Success,
            Err(error) => output_failed(&error),
        },
        Err(failure) => fail(&failure),
    }
}

/// Sends a request that has a single reply.
fn ask(request: &Request, start: Start) -> Result<Reply, Failure> {
    let (mut replies, _writer) = link::send(request, start)?;
    match replies.next()? {
        Reply::Error {
            error_kind,
            message,
        } => Err(Failure {
            error_kind,
            message,
        }),
        reply => Ok(reply),
    }
}

fn fail(failure: &Failure) -> ExitCode {
    diagnose(&failure.message);
    failure.error_kind.exit_code()
}

fn describe(report: &StatusReport) -> String {
    let session = report.session.as_ref().map_or_else(
        || "none".to_owned(),
        |session| {
            format!(
                "{}, process {}, {} s",
                session.id,
                session.client_pid,
                session.age_ms / 1000
            )
        },
    );
    let model = match (report.model, &report.model_device) {
        (ModelState::Unloaded, _) => "not loaded".into(),
        (ModelState::Loading, _) => "loading".into(),
        (ModelState::Loaded, None) => "loaded".into(),
        (ModelState::Loaded, Some(device)) => format!("loaded on {device}"),
    };
    format!("session: {session}\nmodel: {model}")
}

impl Failure {
    fn unexpected_reply() -> Self {
        Self {
            error_kind: ErrorKind::Internal,
            message: "unexpected reply from the daemon".into(),
        }
    }
}
