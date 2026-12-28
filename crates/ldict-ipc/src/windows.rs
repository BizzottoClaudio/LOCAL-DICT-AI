//! Windows named pipe.

#![expect(
    unused_variables,
    dead_code,
    reason = "stub: remove when implementing the pipe transport"
)]

use std::path::Path;
use std::time::Duration;

use crate::{BindError, ConnectError, Connection, Listener, Transport};

/// Listens on a named pipe whose name is derived from the data directory, so
/// that each `LDICT_HOME` has its own daemon.
///
/// - Created with `FILE_FLAG_FIRST_PIPE_INSTANCE` and
///   `PIPE_REJECT_REMOTE_CLIENTS`, and a DACL for the current user only.
/// - The next instance is created before the connected one is handed over, so
///   an instance is always listening and a client that retries
///   `ERROR_PIPE_BUSY` always gets in.
/// - Opened for overlapped I/O: on a synchronous pipe a blocked read would
///   also block the writes of the other thread.
#[derive(Debug, Clone)]
pub struct PipeTransport {
    name: String,
}

impl PipeTransport {
    /// The address that belongs to a data directory
    /// ([`Paths::data`](crate::paths::Paths::data)). Does not touch the
    /// system. Must give the same name in the CLI and in the daemon, and
    /// ignore case, as Windows paths do.
    pub fn new(data: &Path) -> Self {
        todo!("pipe transport")
    }
}

impl Transport for PipeTransport {
    fn bind(&self) -> Result<Box<dyn Listener>, BindError> {
        todo!("pipe transport")
    }

    fn connect(&self, timeout: Duration) -> Result<Connection, ConnectError> {
        todo!("pipe transport")
    }
}
