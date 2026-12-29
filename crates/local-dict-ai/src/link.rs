//! One request to the daemon, and its replies.

use std::io::{Read, Write};
use std::time::Duration;

use ldict_ipc::paths::Paths;
use ldict_ipc::{ConnectError, Connection, ConnectionWriter, NativeTransport, Transport};
use ldict_proto::codec::{DecodeError, Decoder, encode};
use ldict_proto::{ErrorKind, Reply, Request};

/// How long a daemon that exists can take to accept the connection, and then
/// to read the request.
pub const TIMEOUT: Duration = Duration::from_secs(5);

/// What to do if the daemon is not running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    /// Start it. On macOS only the installed one: the microphone would be
    /// granted to the terminal instead of a daemon started by this process.
    IfNeeded,
    /// Fail.
    Never,
}

/// Why there is no reply.
#[derive(Debug)]
pub struct Failure {
    pub error_kind: ErrorKind,
    pub message: String,
}

impl From<ConnectError> for Failure {
    fn from(error: ConnectError) -> Self {
        Self::unreachable(error.to_string())
    }
}

impl Failure {
    pub fn unreachable(message: impl Into<String>) -> Self {
        Self {
            error_kind: ErrorKind::DaemonUnreachable,
            message: message.into(),
        }
    }
}

/// The replies to a request.
pub struct Replies {
    reader: Box<dyn Read + Send>,
    decoder: Decoder<Reply>,
    /// Decoded, not yet returned.
    pending: std::vec::IntoIter<Result<Reply, DecodeError>>,
    /// The daemon may not have received the whole request.
    undelivered: bool,
}

/// The locations for this process.
pub fn paths() -> Result<Paths, Failure> {
    Paths::from_env().map_err(|error| Failure {
        error_kind: ErrorKind::Usage,
        message: error.to_string(),
    })
}

/// Connects, possibly after starting the daemon, and sends the request. The
/// connection stays open until both the returned values are dropped, or the
/// writer is shut down.
pub fn send(
    request: &Request,
    start: Start,
) -> Result<(Replies, Box<dyn ConnectionWriter>), Failure> {
    let paths = paths()?;
    let transport = NativeTransport::new(&paths.data);
    let connection = match transport.connect(TIMEOUT) {
        Err(ConnectError::NotRunning) if start == Start::IfNeeded => {
            crate::service::start(&transport, &paths)?
        }
        result => result?,
    };
    Ok(self::request(connection, request))
}

/// Sends the request on a new connection, open for as long as in [`send`].
pub fn request(connection: Connection, request: &Request) -> (Replies, Box<dyn ConnectionWriter>) {
    let Connection { reader, mut writer } = connection;
    let delivered = writer
        .set_write_timeout(Some(TIMEOUT))
        .and_then(|()| writer.write_all(&encode(request)));
    let replies = Replies {
        // Not yet a failure: the daemon may have answered before closing.
        undelivered: delivered.is_err(),
        ..Replies::new(reader)
    };
    (replies, writer)
}

impl Replies {
    /// Replies to be read from here.
    pub fn new(reader: Box<dyn Read + Send>) -> Self {
        Self {
            reader,
            decoder: Decoder::new(),
            pending: Vec::new().into_iter(),
            undelivered: false,
        }
    }

    /// Waits for the next reply. After the last one there is only a failure.
    pub fn next(&mut self) -> Result<Reply, Failure> {
        loop {
            if let Some(reply) = self.pending.next() {
                return reply.map_err(|error| Failure {
                    error_kind: match error {
                        DecodeError::VersionMismatch { .. } => ErrorKind::ProtocolMismatch,
                        _ => ErrorKind::Internal,
                    },
                    message: format!("cannot understand the daemon: {error}"),
                });
            }
            let mut buffer = [0; 4096];
            // Closed or broken, the daemon is not there any more.
            let count = self.reader.read(&mut buffer).unwrap_or(0);
            if count == 0 {
                return Err(if self.undelivered {
                    Failure {
                        error_kind: ErrorKind::DaemonUnreachable,
                        message: "the daemon did not accept the request".into(),
                    }
                } else {
                    Failure {
                        error_kind: ErrorKind::Internal,
                        message: "the daemon ended unexpectedly".into(),
                    }
                });
            }
            self.pending = self.decoder.feed(&buffer[..count]).into_iter();
        }
    }
}
