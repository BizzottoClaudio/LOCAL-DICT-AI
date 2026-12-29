//! `local-dict-ai service`: the life of the daemon.

use std::fmt::Display;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use ldict_ipc::paths::Paths;
use ldict_ipc::{BindError, ConnectError, Connection, NativeTransport, Transport};
use ldict_proto::names::{CLI, DAEMON};
use ldict_proto::{ErrorKind, ExitCode};

use crate::arguments::ServiceCommand;
use crate::link::{self, Failure};
use crate::{doctor, fail};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "macos")]
use macos as system;
#[cfg(windows)]
use windows as system;

pub use system::{autostart, daemon_program, stopped};
#[cfg(target_os = "macos")]
pub use system::{installed_bundle, permission, request_microphone};

/// How long the daemon can take to listen. Normally it takes a fraction of a
/// second, but a new program may have to wait for the antivirus.
const START_LIMIT: Duration = Duration::from_secs(20);

/// Between two attempts to connect to a daemon that is starting; doubled each
/// time.
const FIRST_PAUSE: Duration = Duration::from_millis(10);
const LONGEST_PAUSE: Duration = Duration::from_millis(250);

/// What to do if the two programs are not those of the same installation.
pub fn reinstall() -> String {
    format!("install {CLI} and {DAEMON} together, again")
}

pub fn run(command: ServiceCommand) -> ExitCode {
    match execute(command) {
        Ok(()) => {
            if matches!(command, ServiceCommand::Install) {
                doctor::suggest_model();
            }
            ExitCode::Success
        }
        Err(failure) => fail(&failure),
    }
}

/// Like [`run`], without telling the failure.
pub fn execute(command: ServiceCommand) -> Result<(), Failure> {
    system::run(command)
}

fn start_if_needed(transport: &NativeTransport, paths: &Paths) -> Result<(), Failure> {
    match transport.connect(link::TIMEOUT) {
        Err(ConnectError::NotRunning) => start(transport, paths).map(drop),
        result => Ok(result.map(drop)?),
    }
}

/// Starts the daemon, which was not running, and connects to it, or to another
/// one started by somebody else in the meantime.
pub fn start(transport: &NativeTransport, paths: &Paths) -> Result<Connection, Failure> {
    let log = paths.log_file();
    let logged = fs::metadata(&log).map_or(0, |metadata| metadata.len());
    let mut daemon = system::launch()?;
    let deadline = Instant::now() + START_LIMIT;
    let mut pause = FIRST_PAUSE;
    loop {
        // Before trying to connect: what it did before ending counts.
        let ended = daemon.outcome();
        let left = deadline.saturating_duration_since(Instant::now());
        match transport.connect(left) {
            Err(ConnectError::NotRunning) => {}
            result => return Ok(result?),
        }
        if left.is_zero() {
            return Err(Failure::unreachable(format!(
                "the daemon is not listening after {} seconds; its log is {}",
                START_LIMIT.as_secs(),
                log.display()
            )));
        }
        if let Some(outcome) = ended {
            let reason = reason(&added(&log, logged), daemon.id()).unwrap_or(outcome);
            // The other one is about to listen, or was about to end.
            if reason != BindError::AlreadyRunning.to_string() {
                return Err(Failure::unreachable(format!(
                    "the daemon ended at once: {reason}\nIts log is {}",
                    log.display()
                )));
            }
            daemon = system::launch()?;
        }
        thread::sleep(pause.min(left));
        pause = (pause * 2).min(LONGEST_PAUSE);
    }
}

/// What was written to the log since it was this long, as far as it can be read.
fn added(log: &Path, logged: u64) -> String {
    let mut added = Vec::new();
    let _ = File::open(log).and_then(|mut log| {
        log.seek(SeekFrom::Start(logged))?;
        log.read_to_end(&mut added)
    });
    String::from_utf8_lossy(&added).into_owned()
}

/// The last thing that a daemon logged with its id, which is why it ended. The
/// further lines of a message are indented.
fn reason(log: &str, id: u32) -> Option<String> {
    let (_, rest) = log.rsplit_once(&format!("] process {id}: "))?;
    let mut lines = rest.lines();
    let mut reason = lines.next()?.to_owned();
    for line in lines.map_while(|line| line.strip_prefix("    ")) {
        reason.push('\n');
        reason.push_str(line);
    }
    Some(reason.trim_end().into())
}

/// Windows never asks: nobody can be waiting for this.
#[cfg(windows)]
pub fn request_microphone() -> Result<(), Failure> {
    Ok(())
}

pub fn internal(message: impl Display) -> Failure {
    Failure {
        error_kind: ErrorKind::Internal,
        message: message.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reason_is_the_one_of_that_process() {
        let log = "[2026-12-29T10:00:00Z INFO  local-dict-ai-daemon] local-dict-ai-daemon 0.1.0 starting, process 12\n\
                   [2026-12-29T10:00:00Z ERROR local-dict-ai-daemon] process 12: config.toml:\n    \
                   unknown field `a`\n    \n    \
                     expected `b`\n\
                   [2026-12-29T10:00:00Z ERROR local-dict-ai-daemon] process 123: another\n";
        assert_eq!(
            reason(log, 12).as_deref(),
            Some("config.toml:\nunknown field `a`\n\nexpected `b`")
        );
        assert_eq!(reason(log, 123).as_deref(), Some("another"));
        assert_eq!(reason(log, 1), None);
    }
}
