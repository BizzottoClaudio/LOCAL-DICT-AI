//! Stopping the daemon, whatever its version and its state.

use std::io::{self, Write};
use std::path::PathBuf;
use std::time::Duration;

use super::sys::{self, Pipe, Process};
use super::{PipeTransport, connection};
use crate::{ConnectError, Connection, SHUT_DOWN};

/// The file name of the daemon.
const PROGRAM: &str = "local-dict-ai-daemon.exe";

/// How long the daemon can take to accept a connection.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// How long an orderly shutdown can take: twice the one of the daemon, which
/// has its own limits.
const PATIENCE: Duration = Duration::from_secs(5);

/// How long the system can take to end a process.
const TERMINATION: Duration = Duration::from_secs(5);

/// How the daemon ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stopped {
    /// There was none.
    NotRunning,
    /// It shut down on request.
    Orderly,
    /// It did not react, and was terminated.
    Terminated,
}

/// Why the daemon was not stopped.
#[derive(Debug, thiserror::Error)]
pub enum StopError {
    /// It cannot be reached.
    #[error(transparent)]
    Connect(#[from] ConnectError),
    /// Whoever listens is not the daemon of this user, and was left alone.
    #[error("process {id} is not the daemon of this user: {}", program.display())]
    Stranger {
        /// Its id.
        id: u32,
        /// What it executes.
        program: PathBuf,
    },
    /// Its process cannot be examined or ended.
    #[error("process {id} of the daemon: {error}")]
    Process {
        /// Its id.
        id: u32,
        /// The reason.
        error: io::Error,
    },
}

impl PipeTransport {
    /// Stops the daemon and waits for the end of its process: an orderly
    /// shutdown or, if it does not react, a termination.
    ///
    /// # Errors
    ///
    /// See [`StopError`].
    pub fn stop(&self) -> Result<Stopped, StopError> {
        let process = match self.open(CONNECT_TIMEOUT) {
            Ok(pipe) => {
                let Some(process) = server(&pipe)? else {
                    return Ok(Stopped::Orderly);
                };
                // If it cannot be written, the wait expires.
                let _ = request(pipe);
                if process.wait(PATIENCE) {
                    return Ok(Stopped::Orderly);
                }
                process
            }
            Err(ConnectError::NotRunning) => return Ok(Stopped::NotRunning),
            Err(ConnectError::TimedOut) => {
                // Not even accepting. The guard has the same server, and
                // nobody has used it up. It must be closed before the daemon
                // ends, or its name would stay taken.
                match server(&Pipe::open(&self.guard_name()).map_err(ConnectError::Io)?)? {
                    Some(process) => process,
                    None => return Ok(Stopped::Orderly),
                }
            }
            Err(error) => return Err(error.into()),
        };
        // An error may only mean that it has just ended on its own.
        let outcome = process.terminate();
        if process.wait(TERMINATION) {
            return Ok(Stopped::Terminated);
        }
        Err(StopError::Process {
            id: process.id(),
            error: outcome.err().unwrap_or(io::ErrorKind::TimedOut.into()),
        })
    }
}

/// The daemon at the other end, or `None` if it has ended in the meantime.
fn server(pipe: &Pipe) -> Result<Option<Process>, StopError> {
    let id = pipe.server_id().map_err(ConnectError::Io)?;
    let examined = Process::open(id).and_then(|process| {
        let ours = process.user()? == sys::current_user()?;
        Ok((process.program()?, ours, process))
    });
    // As long as the other end is open the id cannot have been reused, so what
    // was examined is the server.
    if pipe.peer_is_gone() {
        return Ok(None);
    }
    let (program, ours, process) = examined.map_err(|error| StopError::Process { id, error })?;
    let named = program.file_name().is_some_and(|name| {
        // The daemon may be a different installation: only the name counts.
        name.eq_ignore_ascii_case(PROGRAM)
    });
    if ours && named {
        Ok(Some(process))
    } else {
        Err(StopError::Stranger { id, program })
    }
}

fn request(pipe: Pipe) -> io::Result<()> {
    let Connection { mut writer, .. } = connection(pipe)?;
    writer.set_write_timeout(Some(CONNECT_TIMEOUT))?;
    writer.write_all(SHUT_DOWN)
}
