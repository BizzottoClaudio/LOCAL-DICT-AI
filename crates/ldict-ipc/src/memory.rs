//! In-process transport for tests, with the same observable behaviour as the
//! real ones: bounded buffers, write timeouts, queued clients.

use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use crate::{BindError, ConnectError, Connection, ConnectionWriter, Listener, Transport};

/// Bytes each direction holds before a write blocks, unless chosen with
/// [`MemoryTransport::with_capacity`].
pub const DEFAULT_CAPACITY: usize = 64 * 1024;

/// An address inside the process. Clones share the address.
#[derive(Clone)]
pub struct MemoryTransport {
    capacity: usize,
    bound: Arc<Mutex<Option<Bound>>>,
}

/// The daemon at the address, if `alive` can still be upgraded.
struct Bound {
    clients: Sender<Connection>,
    alive: Weak<()>,
}

impl MemoryTransport {
    /// A new address, unrelated to any other.
    pub fn new() -> Self {
        Self::with_capacity(DEFAULT_CAPACITY)
    }

    /// Like [`new`](Self::new), with a small buffer to exercise peers that do
    /// not read.
    ///
    /// # Panics
    ///
    /// If `capacity` is zero.
    pub fn with_capacity(capacity: usize) -> Self {
        assert!(capacity > 0, "a connection needs a buffer");
        Self {
            capacity,
            bound: Arc::default(),
        }
    }
}

impl Default for MemoryTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl Transport for MemoryTransport {
    fn bind(&self) -> Result<Box<dyn Listener>, BindError> {
        let mut bound = lock(&self.bound);
        if bound.as_ref().is_some_and(|b| b.alive.strong_count() > 0) {
            return Err(BindError::AlreadyRunning);
        }
        let (clients, queue) = mpsc::channel();
        let alive = Arc::new(());
        *bound = Some(Bound {
            clients,
            alive: Arc::downgrade(&alive),
        });
        Ok(Box::new(MemoryListener {
            queue,
            _alive: alive,
        }))
    }

    fn connect(&self, _timeout: Duration) -> Result<Connection, ConnectError> {
        let (client, server) = connection_pair(self.capacity);
        match &*lock(&self.bound) {
            Some(bound) if bound.clients.send(server).is_ok() => Ok(client),
            _ => Err(ConnectError::NotRunning),
        }
    }
}

struct MemoryListener {
    queue: Receiver<Connection>,
    _alive: Arc<()>,
}

impl Listener for MemoryListener {
    /// Fails once every clone of the transport is gone, since nobody can
    /// connect any more.
    fn accept(&mut self) -> io::Result<Connection> {
        self.queue
            .recv()
            .map_err(|_| io::Error::other("the in-memory address was dropped"))
    }
}

/// Two connected ends, without an address.
///
/// # Panics
///
/// If `capacity` is zero.
pub fn connection_pair(capacity: usize) -> (Connection, Connection) {
    assert!(capacity > 0, "a connection needs a buffer");
    let a_to_b = Arc::new(Pipe::new(capacity));
    let b_to_a = Arc::new(Pipe::new(capacity));
    (
        connection(b_to_a.clone(), a_to_b.clone()),
        connection(a_to_b, b_to_a),
    )
}

fn connection(incoming: Arc<Pipe>, outgoing: Arc<Pipe>) -> Connection {
    let end = Arc::new(End { incoming, outgoing });
    Connection {
        reader: Box::new(MemoryReader(end.clone())),
        writer: Box::new(MemoryWriter { end, timeout: None }),
    }
}

/// One end of a connection, shared by its two halves and closed with the last.
struct End {
    incoming: Arc<Pipe>,
    outgoing: Arc<Pipe>,
}

impl End {
    fn close(&self) {
        // What the peer has not read yet stays readable; what this end has
        // not read yet is of no use to anyone.
        self.outgoing.close(false);
        self.incoming.close(true);
    }
}

impl Drop for End {
    fn drop(&mut self) {
        self.close();
    }
}

/// One direction of a connection.
struct Pipe {
    capacity: usize,
    state: Mutex<PipeState>,
    changed: Condvar,
}

#[derive(Default)]
struct PipeState {
    bytes: VecDeque<u8>,
    closed: bool,
}

impl Pipe {
    fn new(capacity: usize) -> Self {
        Self {
            capacity,
            state: Mutex::default(),
            changed: Condvar::new(),
        }
    }

    fn close(&self, discard: bool) {
        let mut state = lock(&self.state);
        state.closed = true;
        if discard {
            state.bytes.clear();
        }
        self.changed.notify_all();
    }

    fn read(&self, buffer: &mut [u8]) -> usize {
        if buffer.is_empty() {
            return 0;
        }
        let mut state = lock(&self.state);
        while state.bytes.is_empty() && !state.closed {
            state = self
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
        let count = buffer.len().min(state.bytes.len());
        for (slot, byte) in buffer.iter_mut().zip(state.bytes.drain(..count)) {
            *slot = byte;
        }
        self.changed.notify_all();
        count
    }

    fn write(&self, bytes: &[u8], timeout: Option<Duration>) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        let deadline = timeout.map(|timeout| Instant::now() + timeout);
        let mut state = lock(&self.state);
        while state.bytes.len() == self.capacity && !state.closed {
            state = match deadline {
                None => self
                    .changed
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner),
                Some(deadline) => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Err(io::ErrorKind::TimedOut.into());
                    }
                    self.changed
                        .wait_timeout(state, left)
                        .unwrap_or_else(PoisonError::into_inner)
                        .0
                }
            };
        }
        if state.closed {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        let count = bytes.len().min(self.capacity - state.bytes.len());
        state.bytes.extend(&bytes[..count]);
        self.changed.notify_all();
        Ok(count)
    }
}

struct MemoryReader(Arc<End>);

impl Read for MemoryReader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        Ok(self.0.incoming.read(buffer))
    }
}

struct MemoryWriter {
    end: Arc<End>,
    timeout: Option<Duration>,
}

impl Write for MemoryWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.end.outgoing.write(bytes, self.timeout)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl ConnectionWriter for MemoryWriter {
    fn set_write_timeout(&mut self, timeout: Option<Duration>) -> io::Result<()> {
        if timeout.is_some_and(|timeout| timeout.is_zero()) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.timeout = timeout;
        Ok(())
    }

    fn shutdown(&mut self) {
        self.end.close();
    }
}

/// A panic in one test thread must not hide behind a poisoned lock in another.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use std::thread;

    use super::*;

    const NO_WAIT: Duration = Duration::ZERO;

    fn read_all(connection: &mut Connection) -> Vec<u8> {
        let mut bytes = Vec::new();
        connection.reader.read_to_end(&mut bytes).unwrap();
        bytes
    }

    #[test]
    fn bytes_flow_both_ways() {
        let transport = MemoryTransport::new();
        let mut listener = transport.bind().unwrap();
        let mut client = transport.connect(NO_WAIT).unwrap();
        let mut server = listener.accept().unwrap();

        client.writer.write_all(b"ping").unwrap();
        let mut buffer = [0; 4];
        server.reader.read_exact(&mut buffer).unwrap();
        assert_eq!(&buffer, b"ping");

        server.writer.write_all(b"pong").unwrap();
        client.reader.read_exact(&mut buffer).unwrap();
        assert_eq!(&buffer, b"pong");
    }

    #[test]
    fn address_belongs_to_one_listener_at_a_time() {
        let transport = MemoryTransport::new();
        assert!(matches!(
            transport.connect(NO_WAIT),
            Err(ConnectError::NotRunning)
        ));

        let listener = transport.bind().unwrap();
        assert!(matches!(
            transport.clone().bind(),
            Err(BindError::AlreadyRunning)
        ));

        // A client still in the queue sees the daemon disappear.
        let mut queued = transport.connect(NO_WAIT).unwrap();
        drop(listener);
        assert_eq!(read_all(&mut queued), b"");
        assert!(matches!(
            transport.connect(NO_WAIT),
            Err(ConnectError::NotRunning)
        ));
        transport.bind().unwrap();
    }

    #[test]
    fn accept_fails_when_nobody_can_connect_any_more() {
        let transport = MemoryTransport::new();
        let mut listener = transport.bind().unwrap();
        let waiting = thread::spawn(move || listener.accept().is_err());
        drop(transport);
        assert!(waiting.join().unwrap());
    }

    #[test]
    fn peer_reads_what_was_written_before_the_close() {
        for shutdown in [true, false] {
            let (mut a, mut b) = connection_pair(16);
            a.writer.write_all(b"last words").unwrap();
            if shutdown {
                a.writer.shutdown();
            } else {
                drop(a);
            }
            assert_eq!(read_all(&mut b), b"last words");
            let error = b.writer.write(b"x").unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
        }
    }

    #[test]
    fn dropping_one_half_keeps_the_connection_open() {
        let (a, mut b) = connection_pair(16);
        let Connection { mut reader, writer } = a;
        drop(writer);
        b.writer.write_all(b"x").unwrap();
        let mut buffer = [0; 1];
        reader.read_exact(&mut buffer).unwrap();
        drop(reader);
        assert_eq!(read_all(&mut b), b"");
    }

    #[test]
    fn shutdown_wakes_up_the_local_reader() {
        let (a, _b) = connection_pair(16);
        let Connection {
            mut reader,
            mut writer,
        } = a;
        let blocked = thread::spawn(move || reader.read(&mut [0; 1]).unwrap());
        writer.shutdown();
        assert_eq!(blocked.join().unwrap(), 0);
    }

    #[test]
    fn write_times_out_when_the_peer_does_not_read() {
        let (mut a, mut b) = connection_pair(4);
        a.writer
            .set_write_timeout(Some(Duration::from_millis(1)))
            .unwrap();
        let error = a.writer.write_all(b"too much").unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);

        // The connection survives, with the bytes that fitted.
        let mut buffer = [0; 4];
        b.reader.read_exact(&mut buffer).unwrap();
        assert_eq!(&buffer, b"too ");
        a.writer.write_all(b"ok").unwrap();

        assert!(a.writer.set_write_timeout(Some(Duration::ZERO)).is_err());
    }

    #[test]
    fn blocked_write_resumes_when_the_peer_reads() {
        let (mut a, mut b) = connection_pair(3);
        let sent: Vec<u8> = (0..=255).collect();
        let expected = sent.clone();
        let writer = thread::spawn(move || {
            a.writer.write_all(&sent).unwrap();
            a.writer.shutdown();
        });
        assert_eq!(read_all(&mut b), expected);
        writer.join().unwrap();
    }
}
