//! Local transport between `local-dict-ai` and `local-dict-ai-daemon`: byte
//! streams between processes of the same user. It knows nothing about messages.
//!
//! | Module | Transport |
//! |---|---|
//! | `unix` | Unix domain socket |
//! | `windows` | Named pipe |
//! | [`memory`] | In-process, for tests |
//!
//! All I/O is blocking: a connection is meant to be served by a thread that
//! reads and one that writes.

use std::io::{self, Read, Write};
use std::time::Duration;

#[cfg(not(any(target_os = "macos", windows)))]
compile_error!("only macOS and Windows are supported");

pub mod memory;
pub mod paths;
#[cfg(unix)]
pub mod unix;
#[cfg(windows)]
pub mod windows;

/// The transport of this system.
#[cfg(unix)]
pub type NativeTransport = unix::UnixTransport;
/// The transport of this system.
#[cfg(windows)]
pub type NativeTransport = windows::PipeTransport;

/// Written instead of a request, asks the daemon to shut down.
///
/// It does not belong to the protocol, and must never change: this way a client
/// can stop a daemon of any other version.
pub const SHUT_DOWN: &[u8] = b"shut down\n";

/// An address where one daemon listens and clients connect.
pub trait Transport: Send + Sync {
    /// Becomes the only daemon at this address.
    ///
    /// Leftovers of a dead daemon are cleaned up. Of several concurrent calls
    /// exactly one succeeds. Only the current user can connect.
    ///
    /// # Errors
    ///
    /// See [`BindError`].
    fn bind(&self) -> Result<Box<dyn Listener>, BindError>;

    /// Connects to the daemon, without trying to start it.
    ///
    /// Fails at once if there is no daemon. If there is one but it is
    /// momentarily unable to accept, retries for at most `timeout`.
    ///
    /// # Errors
    ///
    /// See [`ConnectError`].
    fn connect(&self, timeout: Duration) -> Result<Connection, ConnectError>;
}

/// The listening side. Dropping it frees the address.
pub trait Listener: Send {
    /// Blocks until a client connects.
    ///
    /// Clients that connect between two calls are queued, not refused. A
    /// client that connects and vanishes is not an error: it is returned as a
    /// closed connection or skipped.
    ///
    /// # Errors
    ///
    /// Any error is fatal for the listener.
    fn accept(&mut self) -> io::Result<Connection>;
}

/// A bidirectional byte stream, split so that one thread can block reading
/// while another writes.
///
/// It closes when [`ConnectionWriter::shutdown`] is called or when *both*
/// halves have been dropped; dropping only one has no visible effect. Beware
/// that a `move` closure using `connection.writer` takes just that half. When
/// it closes, or when the process dies, the peer reads what was already written
/// and then the end of the stream.
pub struct Connection {
    /// Incoming bytes. `Ok(0)` is the end of the stream: a closed connection
    /// is never reported as an error, whichever side closed it.
    pub reader: Box<dyn Read + Send>,
    /// Outgoing bytes.
    pub writer: Box<dyn ConnectionWriter>,
}

/// The outgoing half of a [`Connection`].
///
/// Writing to a connection closed by the peer fails with
/// [`io::ErrorKind::BrokenPipe`].
pub trait ConnectionWriter: Write + Send {
    /// Limits how long one `write` can wait for a peer that does not read,
    /// after which it fails with [`io::ErrorKind::TimedOut`]. The default,
    /// `None`, waits forever.
    ///
    /// # Errors
    ///
    /// If the system refuses the value; zero is always refused.
    fn set_write_timeout(&mut self, timeout: Option<Duration>) -> io::Result<()>;

    /// Closes the connection in both directions and wakes up a local thread
    /// blocked in `read`. Bytes already written still reach the peer. Calling
    /// it again has no effect.
    fn shutdown(&mut self);
}

/// Why a daemon cannot listen.
#[derive(Debug, thiserror::Error)]
pub enum BindError {
    /// Another daemon is alive at this address.
    #[error("another daemon is already running")]
    AlreadyRunning,
    /// The address is not under the exclusive control of the user, for
    /// example because its directory belongs to someone else or is a symlink.
    #[error("the address is not safe: {0}")]
    Insecure(String),
    /// Anything else.
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// Why a client cannot connect.
#[derive(Debug, thiserror::Error)]
pub enum ConnectError {
    /// Nobody is listening.
    #[error("the daemon is not running")]
    NotRunning,
    /// The daemon exists but did not accept in time.
    #[error("the daemon did not answer in time")]
    TimedOut,
    /// Anything else.
    #[error(transparent)]
    Io(#[from] io::Error),
}
