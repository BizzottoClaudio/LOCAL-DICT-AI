//! One request to the daemon, and its replies.

use std::io::{Read, Write};
use std::time::Duration;

use ldict_ipc::paths::Paths;
use ldict_ipc::{Connection, ConnectionWriter, NativeTransport, Transport};
use ldict_proto::codec::{DecodeError, Decoder, encode};
use ldict_proto::{ErrorKind, Reply, Request};

/// How long a daemon that exists can take to accept the connection, and then
/// to read the request.
const TIMEOUT: Duration = Duration::from_secs(5);

/// Why there is no reply.
#[derive(Debug)]
pub struct Failure {
    pub error_kind: ErrorKind,
    pub message: String,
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

/// Connects and sends the request. The connection stays open until both the
/// returned values are dropped, or the writer is shut down.
pub fn send(request: &Request) -> Result<(Replies, Box<dyn ConnectionWriter>), Failure> {
    let paths = Paths::from_env().map_err(|error| Failure {
        error_kind: ErrorKind::Usage,
        message: error.to_string(),
    })?;
    let Connection { reader, mut writer } = NativeTransport::new(&paths.data)
        .connect(TIMEOUT)
        .map_err(|error| Failure {
            error_kind: ErrorKind::DaemonUnreachable,
            message: error.to_string(),
        })?;
    let delivered = writer
        .set_write_timeout(Some(TIMEOUT))
        .and_then(|()| writer.write_all(&encode(request)));
    let replies = Replies {
        reader,
        decoder: Decoder::new(),
        pending: Vec::new().into_iter(),
        // Not yet a failure: the daemon may have answered before closing.
        undelivered: delivered.is_err(),
    };
    Ok((replies, writer))
}

impl Replies {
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
