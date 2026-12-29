//! On Windows the daemon is a normal process of the user, started at login by
//! a value in the registry. A real service would not see the microphone.

use std::fmt::Display;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use ldict_ipc::paths::Paths;
use ldict_ipc::windows::{Process, Stopped};
use ldict_ipc::{BindError, ConnectError, Connection, NativeTransport, Transport};
use ldict_proto::ErrorKind;
use windows_registry::CURRENT_USER;

use crate::arguments::ServiceCommand;
use crate::diagnose;
use crate::link::{self, Failure};

/// Its values are the commands that the system executes at login.
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// Name of our value.
const RUN_VALUE: &str = "ldict";

/// Replaces [`RUN_VALUE`], for the tests.
const RUN_VALUE_VARIABLE: &str = "LDICT_RUN_VALUE";

/// Longer commands are ignored at login.
const LONGEST_COMMAND: usize = 260;

/// `ERROR_FILE_NOT_FOUND`, as the registry reports it.
const NOT_FOUND: i32 = 0x8007_0002_u32.cast_signed();

/// How long the daemon can take to listen. Normally it takes a fraction of a
/// second, but a new program may have to wait for the antivirus.
const START_LIMIT: Duration = Duration::from_secs(20);

/// Between two attempts to connect to a daemon that is starting; doubled each
/// time.
const FIRST_PAUSE: Duration = Duration::from_millis(10);
const LONGEST_PAUSE: Duration = Duration::from_millis(250);

pub fn run(command: ServiceCommand) -> Result<(), Failure> {
    let paths = link::paths()?;
    let transport = NativeTransport::new(&paths.data);
    match command {
        ServiceCommand::Install => {
            register(&daemon_program()?)?;
            start_if_needed(&transport, &paths)
        }
        ServiceCommand::Uninstall => {
            // First, so that it is done even if the daemon does not stop.
            unregister()?;
            stop(&transport)
        }
        ServiceCommand::Start => start_if_needed(&transport, &paths),
        ServiceCommand::Stop => stop(&transport),
        ServiceCommand::Restart => {
            stop(&transport)?;
            start_if_needed(&transport, &paths)
        }
    }
}

fn run_value() -> String {
    std::env::var(RUN_VALUE_VARIABLE).unwrap_or_else(|_| RUN_VALUE.into())
}

/// Has the daemon started at login.
fn register(program: &Path) -> Result<(), Failure> {
    let command = program
        .to_str()
        .map(|program| format!("\"{program}\""))
        .filter(|command| command.encode_utf16().count() <= LONGEST_COMMAND)
        .ok_or_else(|| {
            let program = program.display();
            internal(format_args!(
                "Windows cannot start {program} at login: the path is too long, or not valid Unicode"
            ))
        })?;
    CURRENT_USER
        .create(RUN_KEY)
        .and_then(|key| key.set_string(run_value(), &command))
        .map_err(|error| internal(format_args!("cannot write to the registry: {error}")))
}

fn unregister() -> Result<(), Failure> {
    let removed = CURRENT_USER
        .create(RUN_KEY)
        .and_then(|key| key.remove_value(run_value()));
    match removed {
        Err(error) if error.code().0 != NOT_FOUND => Err(internal(format_args!(
            "cannot write to the registry: {error}"
        ))),
        _ => Ok(()),
    }
}

fn stop(transport: &NativeTransport) -> Result<(), Failure> {
    match transport.stop() {
        Ok(Stopped::NotRunning | Stopped::Orderly) => Ok(()),
        Ok(Stopped::Terminated) => {
            diagnose("the daemon did not react and was terminated");
            Ok(())
        }
        Err(error) => Err(internal(format_args!("cannot stop the daemon: {error}"))),
    }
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
    let program = daemon_program()?;
    let log = paths.log_file();
    let deadline = Instant::now() + START_LIMIT;
    let mut pause = FIRST_PAUSE;
    let mut daemon = Launched::new(&program, &log)?;
    loop {
        // Before trying to connect: what it did before ending counts.
        let ended = daemon.process.exit_code();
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
        if let Some(code) = ended {
            let reason = daemon.reason();
            // The other one is about to listen, or was about to end.
            if reason.as_deref() != Some(&*BindError::AlreadyRunning.to_string()) {
                let reason = reason.unwrap_or_else(|| format!("exit code {code}"));
                return Err(Failure::unreachable(format!(
                    "the daemon ended at once: {reason}\nIts log is {}",
                    log.display()
                )));
            }
            daemon = Launched::new(&program, &log)?;
        }
        thread::sleep(pause.min(left));
        pause = (pause * 2).min(LONGEST_PAUSE);
    }
}

/// The daemon that belongs to this program.
fn daemon_program() -> Result<PathBuf, Failure> {
    std::env::current_exe()
        .map(|program| program.with_file_name("ldictd.exe"))
        .map_err(internal)
}

/// A daemon started by this process.
struct Launched<'a> {
    process: Process,
    log: &'a Path,
    /// How long the log was before.
    logged: u64,
}

impl<'a> Launched<'a> {
    fn new(program: &Path, log: &'a Path) -> Result<Self, Failure> {
        let logged = fs::metadata(log).map_or(0, |metadata| metadata.len());
        let process = Process::launch(program).map_err(|error| {
            let program = program.display();
            Failure::unreachable(format!("cannot start {program}: {error}"))
        })?;
        Ok(Self {
            process,
            log,
            logged,
        })
    }

    /// Why it ended, if it managed to write it.
    fn reason(&self) -> Option<String> {
        let mut added = Vec::new();
        let read = File::open(self.log).and_then(|mut log| {
            log.seek(SeekFrom::Start(self.logged))?;
            log.read_to_end(&mut added)
        });
        read.ok()?;
        reason(&String::from_utf8_lossy(&added), self.process.id())
    }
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

fn internal(message: impl Display) -> Failure {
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
        let log = "[2026-12-29T10:00:00Z INFO  ldictd] ldictd 0.1.0 starting, process 12\n\
                   [2026-12-29T10:00:00Z ERROR ldictd] process 12: config.toml:\n    \
                   unknown field `a`\n    \n    \
                     expected `b`\n\
                   [2026-12-29T10:00:00Z ERROR ldictd] process 123: another\n";
        assert_eq!(
            reason(log, 12).as_deref(),
            Some("config.toml:\nunknown field `a`\n\nexpected `b`")
        );
        assert_eq!(reason(log, 123).as_deref(), Some("another"));
        assert_eq!(reason(log, 1), None);
    }
}
