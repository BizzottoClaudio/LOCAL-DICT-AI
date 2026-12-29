//! On Windows the daemon is a normal process of the user, started at login by
//! a value in the registry. A real service would not see the microphone.

use std::path::{Path, PathBuf};

use ldict_ipc::NativeTransport;
use ldict_ipc::windows::{Process, Stopped};
use windows_registry::CURRENT_USER;

use super::{internal, start_if_needed};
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

/// The daemon that belongs to this program.
fn daemon_program() -> Result<PathBuf, Failure> {
    std::env::current_exe()
        .map(|program| program.with_file_name("ldictd.exe"))
        .map_err(internal)
}

/// A daemon started by this process.
pub struct Launched(Process);

/// Starts the daemon, even if there is already one.
pub fn launch() -> Result<Launched, Failure> {
    let program = daemon_program()?;
    match Process::launch(&program) {
        Ok(process) => Ok(Launched(process)),
        Err(error) => {
            let program = program.display();
            Err(Failure::unreachable(format!(
                "cannot start {program}: {error}"
            )))
        }
    }
}

impl Launched {
    pub fn id(&self) -> u32 {
        self.0.id()
    }

    /// How it ended, if it did.
    pub fn outcome(&self) -> Option<String> {
        self.0.exit_code().map(|code| format!("exit code {code}"))
    }
}
