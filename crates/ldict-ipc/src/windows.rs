//! Windows named pipe.

use std::io::{self, Read, Write};
use std::os::windows::io::AsHandle;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_BROKEN_PIPE, ERROR_FILE_NOT_FOUND, ERROR_NO_DATA,
    ERROR_OPERATION_ABORTED, ERROR_PIPE_BUSY, ERROR_PIPE_NOT_CONNECTED,
};

use crate::{BindError, ConnectError, Connection, ConnectionWriter, Listener, Transport};
use sys::{Event, Pipe};

mod stop;
mod sys;
#[cfg(test)]
mod tests;

pub use stop::{StopError, Stopped};
pub use sys::Process;

/// Most bytes handed to the system in one write.
///
/// It must not exceed the buffer of the pipe. A write that does not fit waits,
/// and is cancelled when the timeout expires; the system does not tell how
/// much of a cancelled write the peer has read. If the write is no larger than
/// the buffer the answer is always "nothing": to reach its first byte the peer
/// must have emptied the buffer, and then the write fitted and was completed.
const WRITE_CHUNK: usize = sys::BUFFER_SIZE / 4;

/// How often a client waiting for its turn checks that the daemon is alive.
const LIVENESS_CHECK: Duration = Duration::from_millis(50);

/// Listens on a named pipe whose name is derived from the data directory, so
/// that each `LOCAL_DICT_AI_HOME` has its own daemon.
///
/// - Created with `FILE_FLAG_FIRST_PIPE_INSTANCE` and
///   `PIPE_REJECT_REMOTE_CLIENTS`, and a DACL for the current user only.
/// - The next instance is created before the connected one is handed over, so
///   an instance is always listening and a client that retries
///   `ERROR_PIPE_BUSY` always gets in.
/// - Opened for overlapped I/O: on a synchronous pipe a blocked read would
///   also block the writes of the other thread.
/// - The client checks that the pipe belongs to the current user before using
///   it, and lets the server identify it but not act on its behalf.
/// - The daemon also holds a second pipe, the guard, to which nobody connects.
///   The name of the first one stays taken as long as a connection is open,
///   even without a listener; the guard exists exactly as long as the listener.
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
        // Collecting the components makes separators uniform.
        let data: PathBuf = data.components().collect();
        let hash = fnv1a(
            sys::uppercase(data.as_os_str())
                .into_iter()
                .flat_map(u16::to_le_bytes),
        );
        Self {
            name: format!(r"\\.\pipe\local-dict-ai-{hash:032x}"),
        }
    }

    fn guard_name(&self) -> String {
        format!("{}-guard", self.name)
    }

    /// Why the guard cannot be created, given that its name is taken.
    fn occupied_by(&self, user: &str, security: &str) -> BindError {
        // An additional instance of the existing pipe tells whose it is
        // without connecting to it.
        match Pipe::create(&self.guard_name(), security, false).and_then(|pipe| pipe.owner()) {
            Ok(owner) if owner == user => BindError::AlreadyRunning,
            Ok(owner) => BindError::Insecure(format!("the pipe belongs to {owner}")),
            Err(error) if is_taken(&error) => {
                BindError::Insecure("the pipe belongs to another program".into())
            }
            Err(error) => error.into(),
        }
    }

    /// The first listening instance, for the holder of the guard.
    fn first_instance(&self, guard: &Pipe, security: &str) -> Result<Pipe, BindError> {
        match Pipe::create(&self.name, security, true) {
            Err(error) if is_taken(&error) => {}
            result => return Ok(result?),
        }
        // Holding the guard, the only legitimate reason is that connections of
        // a previous listener are still open. Their pipe can be shared if it
        // is protected exactly like a new one.
        match Pipe::create(&self.name, security, false) {
            Ok(pipe) if pipe.security()? == guard.security()? => Ok(pipe),
            Err(error) if !is_taken(&error) => Err(error.into()),
            _ => Err(BindError::Insecure(
                "the pipe was created by another program".into(),
            )),
        }
    }

    /// The client side of a new connection, to a daemon of the current user.
    fn open(&self, timeout: Duration) -> Result<Pipe, ConnectError> {
        // `None` is a deadline too far to be represented.
        let deadline = Instant::now().checked_add(timeout);
        loop {
            match Pipe::open(&self.name) {
                Ok(pipe) => {
                    let owner = pipe.owner()?;
                    if owner != sys::current_user()? {
                        let message = format!("the pipe of the daemon belongs to {owner}");
                        return Err(io::Error::new(io::ErrorKind::PermissionDenied, message).into());
                    }
                    return Ok(pipe);
                }
                Err(error) => match code(&error) {
                    Some(ERROR_FILE_NOT_FOUND) => return Err(ConnectError::NotRunning),
                    Some(ERROR_PIPE_BUSY) => {}
                    _ => return Err(error.into()),
                },
            }
            // Either other clients are in front of this one, or only the
            // connections of a daemon that no longer listens are left.
            if !sys::exists(&self.guard_name()) {
                return Err(ConnectError::NotRunning);
            }
            let left = deadline.map_or(LIVENESS_CHECK, |deadline| {
                deadline.saturating_duration_since(Instant::now())
            });
            if left.is_zero() {
                return Err(ConnectError::TimedOut);
            }
            sys::wait_for_instance(&self.name, left.min(LIVENESS_CHECK));
        }
    }
}

impl Transport for PipeTransport {
    fn bind(&self) -> Result<Box<dyn Listener>, BindError> {
        let user = sys::current_user()?;
        // The owner is explicit because that of an elevated process would be
        // the Administrators group.
        let security = format!("O:{user}D:P(A;;FA;;;{user})");
        let guard = match Pipe::create(&self.guard_name(), &security, true) {
            Err(error) if is_taken(&error) => return Err(self.occupied_by(&user, &security)),
            result => result?,
        };
        Ok(Box::new(PipeListener {
            next: self.first_instance(&guard, &security)?,
            connected: Event::new()?,
            name: self.name.clone(),
            security,
            _guard: guard,
        }))
    }

    fn connect(&self, timeout: Duration) -> Result<Connection, ConnectError> {
        Ok(connection(self.open(timeout)?)?)
    }
}

/// Whether nobody can read any more what is written to `output`: the standard
/// output of a process, for example. `None` if it is not a pipe, anonymous or
/// named, or if the system does not tell.
///
/// Nothing is written, so a reader that is there does not notice. If another
/// thread is blocked writing to `output`, waits for it.
pub fn reader_is_gone(output: impl AsHandle) -> Option<bool> {
    sys::peer_is_gone(output.as_handle())
}

struct PipeListener {
    /// The instance that clients find. Declared before the guard to be closed
    /// before it: who takes the guard must not find a dying instance.
    next: Pipe,
    connected: Event,
    name: String,
    security: String,
    _guard: Pipe,
}

impl Listener for PipeListener {
    fn accept(&mut self) -> io::Result<Connection> {
        self.next.accept(&mut self.connected)?;
        let next = Pipe::create(&self.name, &self.security, false)?;
        connection(std::mem::replace(&mut self.next, next))
    }
}

fn connection(pipe: Pipe) -> io::Result<Connection> {
    let shared = Arc::new(Shared {
        pipe: Mutex::new(Some(Arc::new(pipe))),
        closed: Event::new()?,
    });
    Ok(Connection {
        reader: Box::new(PipeReader {
            shared: shared.clone(),
            done: Event::new()?,
        }),
        writer: Box::new(PipeWriter {
            shared,
            done: Event::new()?,
            timeout: None,
        }),
    })
}

/// A connection, shared by its two halves and closed with the last.
///
/// An operation in progress keeps its own reference to the pipe, so the handle
/// is closed only when no operation can be using it. Closing the handle, unlike
/// `DisconnectNamedPipe`, leaves what was written readable by the peer.
struct Shared {
    pipe: Mutex<Option<Arc<Pipe>>>,
    /// Interrupts the operations in progress. It stays set, so one that is
    /// about to start cannot miss it.
    closed: Event,
}

impl Shared {
    fn pipe(&self) -> Option<Arc<Pipe>> {
        self.lock().clone()
    }

    fn close(&self) {
        self.closed.set();
        self.lock().take();
    }

    fn lock(&self) -> MutexGuard<'_, Option<Arc<Pipe>>> {
        self.pipe.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

struct PipeReader {
    shared: Arc<Shared>,
    done: Event,
}

impl Read for PipeReader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        while let Some(pipe) = self.shared.pipe() {
            match pipe.read(buffer, &mut self.done, &self.shared.closed) {
                // According to the documentation, an empty write of the peer and
                // not the end of the stream. In practice a byte pipe ignores it.
                Ok(0) => {}
                Ok(count) => return Ok(count),
                // Interrupted by a local shutdown.
                Err(error) if code(&error) == Some(ERROR_OPERATION_ABORTED) => break,
                Err(error) if is_closed(&error) => {
                    // Nothing can be read or written any more.
                    self.shared.close();
                    break;
                }
                Err(error) => return Err(error),
            }
        }
        Ok(0)
    }
}

struct PipeWriter {
    shared: Arc<Shared>,
    done: Event,
    timeout: Option<Duration>,
}

impl Write for PipeWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        // Even on a closed connection, like the other transports.
        if bytes.is_empty() {
            return Ok(0);
        }
        let Some(pipe) = self.shared.pipe() else {
            return Err(io::ErrorKind::BrokenPipe.into());
        };
        let chunk = &bytes[..bytes.len().min(WRITE_CHUNK)];
        pipe.write(chunk, &mut self.done, &self.shared.closed, self.timeout)
            .map_err(|error| match code(&error) {
                // `shutdown` needs this same half, so it was the timeout,
                // unless the reader found the connection closed.
                Some(ERROR_OPERATION_ABORTED) if self.shared.pipe().is_some() => {
                    io::ErrorKind::TimedOut.into()
                }
                Some(ERROR_OPERATION_ABORTED) => io::ErrorKind::BrokenPipe.into(),
                _ if is_closed(&error) => io::Error::new(io::ErrorKind::BrokenPipe, error),
                _ => error,
            })
    }

    /// Written bytes are already in the pipe. `FlushFileBuffers` would wait
    /// for the peer to read them.
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl ConnectionWriter for PipeWriter {
    fn set_write_timeout(&mut self, timeout: Option<Duration>) -> io::Result<()> {
        if timeout.is_some_and(|timeout| timeout.is_zero()) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.timeout = timeout;
        Ok(())
    }

    fn shutdown(&mut self) {
        self.shared.close();
    }
}

fn code(error: &io::Error) -> Option<u32> {
    error.raw_os_error().map(i32::cast_unsigned)
}

/// Whether a pipe could not be created because the name is in use, by a pipe
/// that refuses new instances or, for a first instance, by any pipe.
fn is_taken(error: &io::Error) -> bool {
    matches!(code(error), Some(ERROR_ACCESS_DENIED | ERROR_PIPE_BUSY))
}

fn is_closed(error: &io::Error) -> bool {
    matches!(
        code(error),
        Some(ERROR_BROKEN_PIPE | ERROR_NO_DATA | ERROR_PIPE_NOT_CONNECTED)
    )
}

/// 128-bit FNV-1a. The hashes of the standard library may change between
/// versions of Rust, and CLI and daemon must agree.
fn fnv1a(bytes: impl Iterator<Item = u8>) -> u128 {
    bytes.fold(0x6c62_272e_07bb_0142_62b8_2175_6295_c58d, |hash, byte| {
        (hash ^ u128::from(byte)).wrapping_mul(0x0100_0000_0000_0000_0000_013b)
    })
}
