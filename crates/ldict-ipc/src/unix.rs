//! Unix domain socket.

#![expect(
    unused_variables,
    dead_code,
    reason = "stub: remove when implementing the Unix transport"
)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::{BindError, ConnectError, Connection, Listener, Transport};

/// Listens on `<data>/run/ldictd.sock`.
///
/// - The `run` directory is created with mode 0700. At every `bind` it must
///   be a real directory, not a symlink, owned by the current user; wider
///   permissions are tightened.
/// - The socket has mode 0600.
/// - An existing socket file is removed only if nobody answers on it. Two
///   daemons starting together must not remove each other's socket.
#[derive(Debug, Clone)]
pub struct UnixTransport {
    socket: PathBuf,
}

impl UnixTransport {
    /// The address that belongs to a data directory
    /// ([`Paths::data`](crate::paths::Paths::data)). Does not touch the disk.
    pub fn new(data: &Path) -> Self {
        todo!("Unix transport")
    }
}

impl Transport for UnixTransport {
    fn bind(&self) -> Result<Box<dyn Listener>, BindError> {
        todo!("Unix transport")
    }

    fn connect(&self, timeout: Duration) -> Result<Connection, ConnectError> {
        todo!("Unix transport")
    }
}
