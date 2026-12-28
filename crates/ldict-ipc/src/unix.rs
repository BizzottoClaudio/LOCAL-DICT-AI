//! Unix domain socket.
//!
//! What makes a daemon the only one is a lock on a file next to the socket,
//! held as long as the listener lives and released by the system if the
//! process dies. The socket file alone cannot do it: between finding out that
//! nobody answers and removing the file, another daemon may have replaced it.

use std::fs::{self, DirBuilder, File, OpenOptions, Permissions, TryLockError};
use std::io::{self, ErrorKind, Read, Write};
use std::net::Shutdown;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fs::Mode;
use rustix::io::{Errno, FdFlags, fcntl_setfd};
use rustix::net::{self, AddressFamily, SendFlags, SocketAddrUnix, SocketType};
use rustix::process::{Flock, FlockType, fcntl_getlk, geteuid, umask};

use crate::{BindError, ConnectError, Connection, ConnectionWriter, Listener, Transport};

/// Clients that can wait for `accept`; the others retry in `connect`.
const BACKLOG: i32 = 64;

/// Pause between two attempts to connect to a daemon whose queue is full.
const RETRY_INTERVAL: Duration = Duration::from_millis(5);

/// Longest single `poll`, to stay within what every system accepts.
const LONGEST_POLL: Duration = Duration::from_secs(3600);

/// How often a blocked write checks whether the peer is still there. On macOS,
/// if there is unread input when `poll` starts, it does not wake up for a
/// `shutdown` of the peer.
const PEER_CHECK_INTERVAL: Duration = Duration::from_millis(100);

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
    directory: PathBuf,
    socket: PathBuf,
    /// Locked by the daemon and never removed: a daemon that locks a file and
    /// one that locks its replacement would both believe to be the only one.
    lock: PathBuf,
}

impl UnixTransport {
    /// The address that belongs to a data directory
    /// ([`Paths::data`](crate::paths::Paths::data)). Does not touch the disk.
    pub fn new(data: &Path) -> Self {
        let directory = data.join("run");
        Self {
            socket: directory.join("ldictd.sock"),
            lock: directory.join("ldictd.lock"),
            directory,
        }
    }

    fn address(&self) -> io::Result<SocketAddrUnix> {
        SocketAddrUnix::new(&self.socket).map_err(|error| match error {
            Errno::NAMETOOLONG => io::Error::new(
                ErrorKind::InvalidInput,
                format!(
                    "the path of the socket is too long for the system ({} bytes), \
                     use a shorter data directory: {}",
                    self.socket.as_os_str().len(),
                    self.socket.display()
                ),
            ),
            error => error.into(),
        })
    }

    /// Creates the `run` directory, or checks and tightens the existing one.
    fn secure_directory(&self) -> Result<(), BindError> {
        let mut builder = DirBuilder::new();
        builder.mode(0o700);
        if let Some(data) = self.directory.parent() {
            builder.recursive(true).create(data)?;
        }
        match builder.recursive(false).create(&self.directory) {
            Err(error) if error.kind() != ErrorKind::AlreadyExists => return Err(error.into()),
            _ => {}
        }

        let metadata = fs::symlink_metadata(&self.directory)?;
        let insecure =
            |problem| BindError::Insecure(format!("{} {problem}", self.directory.display()));
        if !metadata.is_dir() {
            return Err(insecure("is not a real directory"));
        }
        if metadata.uid() != geteuid().as_raw() {
            return Err(insecure("belongs to another user"));
        }
        if metadata.mode() & 0o777 != 0o700 {
            fs::set_permissions(&self.directory, Permissions::from_mode(0o700))?;
        }
        Ok(())
    }

    /// Removes the socket of a dead daemon. The caller holds the lock, so no
    /// other daemon can create one in the meantime.
    fn remove_orphan(&self, address: &SocketAddrUnix) -> Result<(), BindError> {
        let metadata = match fs::symlink_metadata(&self.socket) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            metadata => metadata?,
        };
        if !metadata.file_type().is_socket() || metadata.uid() != geteuid().as_raw() {
            return Err(BindError::Insecure(format!(
                "{} is not a socket of the current user",
                self.socket.display()
            )));
        }
        // The lock already says that nobody is there, unless someone deleted
        // the lock file under a living daemon.
        match dial(address) {
            Ok(_) => Err(BindError::AlreadyRunning),
            Err(error) => match error.kind() {
                ErrorKind::WouldBlock => Err(BindError::AlreadyRunning),
                ErrorKind::ConnectionRefused => Ok(fs::remove_file(&self.socket)?),
                _ => Err(error.into()),
            },
        }
    }

    /// Whether a refused connection comes from a living daemon.
    ///
    /// macOS refuses connections also when the queue is full; there `fcntl`
    /// sees the lock of the daemon, without taking one that a starting daemon
    /// could trip over. Linux refuses only if nobody is listening, and there
    /// the two kinds of lock ignore each other: the answer is always no.
    fn is_locked(&self) -> io::Result<bool> {
        let lock = match File::open(&self.lock) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
            lock => lock?,
        };
        Ok(fcntl_getlk(&lock, &Flock::from(FlockType::WriteLock))?.is_some())
    }
}

impl Transport for UnixTransport {
    fn bind(&self) -> Result<Box<dyn Listener>, BindError> {
        let address = self.address()?;
        self.secure_directory()?;
        let lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(&self.lock)?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(BindError::AlreadyRunning),
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }
        self.remove_orphan(&address)?;

        let listener = UnixListener::from(new_socket()?);
        bind_private(&listener, &address)?;
        fs::set_permissions(&self.socket, Permissions::from_mode(0o600))?;
        let file = file_id(&self.socket)?;
        // Until now clients were refused.
        net::listen(&listener, BACKLOG).map_err(io::Error::from)?;
        Ok(Box::new(SocketListener {
            listener,
            path: self.socket.clone(),
            file,
            lock,
        }))
    }

    fn connect(&self, timeout: Duration) -> Result<Connection, ConnectError> {
        let address = self.address()?;
        let deadline = Instant::now().checked_add(timeout);
        loop {
            let error = match dial(&address) {
                Ok(stream) => return Ok(connection(stream)),
                Err(error) => error,
            };
            match error.kind() {
                ErrorKind::NotFound => return Err(ConnectError::NotRunning),
                ErrorKind::ConnectionRefused if !self.is_locked()? => {
                    return Err(ConnectError::NotRunning);
                }
                ErrorKind::ConnectionRefused | ErrorKind::WouldBlock => {}
                _ => return Err(error.into()),
            }
            let left = time_left(deadline);
            if left.is_zero() {
                return Err(ConnectError::TimedOut);
            }
            thread::sleep(left.min(RETRY_INTERVAL));
        }
    }
}

struct SocketListener {
    listener: UnixListener,
    path: PathBuf,
    /// The socket file created by this listener.
    file: (u64, u64),
    lock: File,
}

impl Listener for SocketListener {
    fn accept(&mut self) -> io::Result<Connection> {
        loop {
            match self.listener.accept() {
                Ok((stream, _)) => {
                    stream.set_nonblocking(true)?;
                    return Ok(connection(stream));
                }
                // The client vanished while it was in the queue.
                Err(error) if error.kind() == ErrorKind::ConnectionAborted => {}
                Err(error) => return Err(error),
            }
        }
    }
}

impl Drop for SocketListener {
    fn drop(&mut self) {
        // If someone deleted the directory, the path may now belong to another
        // daemon.
        if file_id(&self.path).is_ok_and(|file| file == self.file) {
            let _ = fs::remove_file(&self.path);
        }
        // Closing the file would not be enough if another thread is starting a
        // process, which briefly holds a copy of it. Must come last.
        let _ = self.lock.unlock();
    }
}

/// Device and inode of a file, without following symlinks.
fn file_id(path: &Path) -> io::Result<(u64, u64)> {
    let metadata = fs::symlink_metadata(path)?;
    Ok((metadata.dev(), metadata.ino()))
}

/// A stream socket not inherited by child processes and, where it is a
/// property of the socket, without SIGPIPE. Accepted sockets inherit the
/// latter.
fn new_socket() -> io::Result<rustix::fd::OwnedFd> {
    let socket = net::socket(AddressFamily::UNIX, SocketType::STREAM, None)?;
    fcntl_setfd(&socket, FdFlags::CLOEXEC)?;
    #[cfg(target_vendor = "apple")]
    net::sockopt::set_socket_nosigpipe(&socket, true)?;
    Ok(socket)
}

/// Creates the socket file without permissions for other users.
fn bind_private(listener: &UnixListener, address: &SocketAddrUnix) -> io::Result<()> {
    // The mask belongs to the whole process: two threads that swapped it
    // together could restore the wrong one.
    static UMASK: Mutex<()> = Mutex::new(());
    let _guard = UMASK.lock().unwrap_or_else(PoisonError::into_inner);
    let previous = umask(Mode::RWXG | Mode::RWXO);
    let result = net::bind(listener, address);
    umask(previous);
    Ok(result?)
}

/// Tries once to connect, without waiting for room in the queue.
fn dial(address: &SocketAddrUnix) -> io::Result<UnixStream> {
    let stream = UnixStream::from(new_socket()?);
    stream.set_nonblocking(true)?;
    net::connect(&stream, address)?;
    Ok(stream)
}

/// Time until a deadline; `None` is a deadline too far to be represented.
fn time_left(deadline: Option<Instant>) -> Duration {
    deadline.map_or(Duration::MAX, |deadline| {
        deadline.saturating_duration_since(Instant::now())
    })
}

/// Waits for an event. Returns no flags if there was none, possibly before
/// `timeout`.
fn wait(stream: &UnixStream, events: PollFlags, timeout: Duration) -> io::Result<PollFlags> {
    let timeout = Timespec::try_from(timeout.min(LONGEST_POLL)).ok();
    let mut fds = [PollFd::new(stream, events)];
    match poll(&mut fds, timeout.as_ref()) {
        Ok(_) => Ok(fds[0].revents()),
        Err(Errno::INTR) => Ok(PollFlags::empty()),
        Err(error) => Err(error.into()),
    }
}

/// `stream` must be non-blocking.
fn connection(stream: UnixStream) -> Connection {
    let socket = Arc::new(Socket {
        stream,
        closed: AtomicBool::new(false),
    });
    Connection {
        reader: Box::new(SocketReader(socket.clone())),
        writer: Box::new(SocketWriter {
            socket,
            timeout: None,
        }),
    }
}

/// A connected socket, shared by the two halves and closed with the last.
struct Socket {
    stream: UnixStream,
    /// Closed by this side.
    closed: AtomicBool,
}

impl Socket {
    fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        // Fails only if the peer has already closed.
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}

impl Drop for Socket {
    fn drop(&mut self) {
        // Closing the descriptor would not be enough if a process being
        // started holds a copy of it.
        self.close();
    }
}

struct SocketReader(Arc<Socket>);

impl Read for SocketReader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let Socket { stream, closed } = &*self.0;
        if buffer.is_empty() {
            return Ok(0);
        }
        loop {
            // Linux would still return what had arrived before the close.
            if closed.load(Ordering::SeqCst) {
                return Ok(0);
            }
            match (&*stream).read(buffer) {
                Err(error) => match error.kind() {
                    ErrorKind::WouldBlock => {
                        wait(stream, PollFlags::IN, Duration::MAX)?;
                    }
                    ErrorKind::Interrupted => {}
                    // On Linux, the peer closed without reading everything.
                    ErrorKind::ConnectionReset => return Ok(0),
                    _ => return Err(error),
                },
                read => return read,
            }
        }
    }
}

struct SocketWriter {
    socket: Arc<Socket>,
    timeout: Option<Duration>,
}

impl Write for SocketWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        // On Apple systems it is an option of the socket.
        #[cfg(target_vendor = "apple")]
        const FLAGS: SendFlags = SendFlags::empty();
        #[cfg(not(target_vendor = "apple"))]
        const FLAGS: SendFlags = SendFlags::NOSIGNAL;

        if bytes.is_empty() {
            return Ok(0);
        }
        let stream = &self.socket.stream;
        let deadline = self
            .timeout
            .and_then(|timeout| Instant::now().checked_add(timeout));
        loop {
            let left = time_left(deadline);
            // macOS reports that the peer called `shutdown` only here, and only
            // if asked for: `send` would succeed, or never find room again.
            let events = PollFlags::OUT | PollFlags::HUP;
            let ready = wait(stream, events, left.min(PEER_CHECK_INTERVAL))?;
            if ready.contains(PollFlags::HUP) {
                return Err(ErrorKind::BrokenPipe.into());
            }
            if ready.is_empty() {
                if left.is_zero() {
                    return Err(ErrorKind::TimedOut.into());
                }
                continue;
            }
            match net::send(stream, bytes, FLAGS) {
                Err(Errno::AGAIN | Errno::INTR) => {}
                Err(Errno::PIPE | Errno::CONNRESET | Errno::NOTCONN) => {
                    return Err(ErrorKind::BrokenPipe.into());
                }
                sent => return Ok(sent?),
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl ConnectionWriter for SocketWriter {
    fn set_write_timeout(&mut self, timeout: Option<Duration>) -> io::Result<()> {
        if timeout.is_some_and(|timeout| timeout.is_zero()) {
            return Err(ErrorKind::InvalidInput.into());
        }
        self.timeout = timeout;
        Ok(())
    }

    fn shutdown(&mut self) {
        self.socket.close();
    }
}
