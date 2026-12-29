//! The threads that talk to the clients.

use std::io::{self, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use ldict_core::session::ClientId;
use ldict_ipc::{Connection, ConnectionWriter, Listener};
use ldict_proto::codec::{DecodeError, Decoder, encode};
use ldict_proto::{ErrorKind, Reply, Request};

use super::Message;

/// How long a client that sent something unreadable has to read about it.
const REFUSAL_TIMEOUT: Duration = Duration::from_secs(1);

/// Accepts connections until the listener fails or, if it is `stopping`,
/// returns for any reason.
pub fn accept(mut listener: Box<dyn Listener>, stopping: &AtomicBool, inbox: &Sender<Message>) {
    for number in 0.. {
        let accepted = listener.accept();
        if stopping.load(Ordering::SeqCst) {
            return;
        }
        match accepted {
            Ok(connection) => {
                let client = ClientId(number);
                let inbox = inbox.clone();
                let reader = thread::Builder::new()
                    .name("client".into())
                    .spawn(move || read(client, connection, &inbox));
                if let Err(error) = reader {
                    log::error!("client {number}: {error}");
                }
            }
            Err(error) => {
                let _ = inbox.send(Message::AcceptFailed(error));
                return;
            }
        }
    }
}

/// Forwards the request, then waits for the end of the connection.
fn read(client: ClientId, connection: Connection, inbox: &Sender<Message>) {
    let Connection {
        mut reader,
        mut writer,
    } = connection;
    match read_request(&mut *reader) {
        Ok(Some(request)) => {
            let _ = inbox.send(Message::Request {
                client,
                request,
                writer,
            });
        }
        Ok(None) => return,
        Err(error) => {
            log::warn!("client {}: {error}", client.0);
            let refusal = Reply::Error {
                // Whatever the defect, the two peers do not understand each
                // other and nothing was started.
                error_kind: ErrorKind::ProtocolMismatch,
                message: error.to_string(),
            };
            let _ = write_all(&mut *writer, &encode(&refusal), REFUSAL_TIMEOUT);
            writer.shutdown();
            return;
        }
    }
    // One request per connection: anything else is ignored.
    let _ = io::copy(&mut reader, &mut io::sink());
    let _ = inbox.send(Message::ClientGone(client));
}

/// `None` if the client leaves without asking anything.
fn read_request(reader: &mut dyn Read) -> Result<Option<Request>, DecodeError> {
    let mut decoder = Decoder::new();
    let mut buffer = [0; 4096];
    loop {
        let count = match reader.read(&mut buffer) {
            Ok(0) | Err(_) => return decoder.finish().map(|()| None),
            Ok(count) => count,
        };
        if let Some(first) = decoder.feed(&buffer[..count]).into_iter().next() {
            return first.map(Some);
        }
    }
}

/// Writes the replies until the control thread closes the queue, then closes
/// the connection.
pub fn write(
    client: ClientId,
    mut writer: Box<dyn ConnectionWriter>,
    timeout: Duration,
    replies: &Receiver<Reply>,
    inbox: &Sender<Message>,
) {
    let outcome = replies
        .iter()
        .try_for_each(|reply| write_all(&mut *writer, &encode(&reply), timeout));
    if let Err(error) = outcome {
        log::warn!("client {}: {error}", client.0);
        let _ = inbox.send(Message::ClientGone(client));
    }
    writer.shutdown();
}

/// Writes a whole message within the timeout. Limiting the single writes would
/// not be enough: a client that reads a few bytes now and then could make a
/// message last forever.
fn write_all(
    writer: &mut dyn ConnectionWriter,
    mut bytes: &[u8],
    timeout: Duration,
) -> io::Result<()> {
    let start = Instant::now();
    while !bytes.is_empty() {
        let left = timeout.saturating_sub(start.elapsed());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        writer.set_write_timeout(Some(left))?;
        match writer.write(bytes) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(count) => bytes = &bytes[count..],
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use ldict_ipc::memory::connection_pair;

    use super::*;

    #[test]
    fn timeout_covers_the_whole_message() {
        let (mut client, mut daemon) = connection_pair(1);
        // Every single write finds room soon enough.
        let slow = thread::spawn(move || {
            let mut byte = [0];
            while client.reader.read(&mut byte).unwrap() == 1 {
                thread::sleep(Duration::from_millis(10));
            }
        });
        let timeout = Duration::from_millis(100);
        let error = write_all(&mut *daemon.writer, &[0; 1_000], timeout).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        daemon.writer.shutdown();
        slow.join().unwrap();
    }
}
