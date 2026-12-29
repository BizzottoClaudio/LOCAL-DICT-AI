//! `ldict service`: the life of the daemon.

use ldict_proto::ExitCode;

use crate::arguments::ServiceCommand;
use crate::fail;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::start;

#[cfg(windows)]
pub fn run(command: ServiceCommand) -> ExitCode {
    match windows::run(command) {
        Ok(()) => ExitCode::Success,
        Err(failure) => fail(&failure),
    }
}

#[cfg(not(windows))]
pub fn run(_command: ServiceCommand) -> ExitCode {
    let message = if cfg!(target_os = "macos") {
        "`service` is not available on macOS yet: use scripts/macos/bundle.sh"
    } else {
        "`service` is not available on this system"
    };
    fail(&crate::link::Failure {
        error_kind: ldict_proto::ErrorKind::Usage,
        message: message.into(),
    })
}
