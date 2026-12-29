//! The threads that talk to the clients.

use std::io::{self, Read};
use std::mem;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use ldict_core::session::ClientId;
use ldict_ipc::{Connection, ConnectionWriter, Listener, SHUT_DOWN};
use ldict_proto::codec::{DecodeError, Decoder, encode};
use ldict_proto::{ErrorKind, Reply, Request};

use super::Message;

/// How long a client that sent something unreadable has to read about it.
const REFUSAL_TIMEOUT: Duration = Duration::from_secs(1);

/// Sent by the daemon to itself to end [`accept`]: a request for nothing.
pub const NOTHING: &[u8] = b"\n";

/// What a client can ask for.
enum Asked {
    Request(Request),
    /// [`SHUT_DOWN`].
    ShutDown,
    /// [`NOTHING`], or it left without asking.
    Nothing,
}

/// Accepts connections until the listener fails or, once it is `stopping`,
/// finds one that asks for [`NOTHING`]. Those that came before it are served.
pub fn accept(mut listener: Box<dyn Listener>, stopping: &AtomicBool, inbox: &Sender<Message>) {
    let outcome = accept_until_stopped(&mut *listener, stopping, inbox);
    // From now on clients are told that there is no daemon.
    drop(listener);
    let _ = inbox.send(Message::AcceptEnded(outcome));
}

fn accept_until_stopped(
    listener: &mut dyn Listener,
    stopping: &AtomicBool,
    inbox: &Sender<Message>,
) -> io::Result<()> {
    for number in 0.. {
        let connection = listener.accept()?;
        let client = ClientId(number);
        let _ = inbox.send(Message::Connected(client));
        if stopping.load(Ordering::SeqCst) {
            // On this thread, to know whether it is the last one. No session
            // can start any more: there is no need to watch the connection.
            let asked = forward_request(client, connection, inbox).is_some();
            let _ = inbox.send(Message::ClientGone(client));
            if !asked {
                break;
            }
            continue;
        }
        let inbox_ = inbox.clone();
        let reader = thread::Builder::new()
            .name("client".into())
            .spawn(move || read(client, connection, &inbox_));
        if let Err(error) = reader {
            log::error!("client {number}: {error}");
            let _ = inbox.send(Message::ClientGone(client));
        }
    }
    Ok(())
}

/// Forwards the request, then waits for the end of the connection.
fn read(client: ClientId, connection: Connection, inbox: &Sender<Message>) {
    if let Some(mut reader) = forward_request(client, connection, inbox) {
        // One request per connection: anything else is ignored.
        let _ = io::copy(&mut reader, &mut io::sink());
    }
    let _ = inbox.send(Message::ClientGone(client));
}

/// Returns the half that tells when the client leaves, or `None` if it asked
/// for nothing.
fn forward_request(
    client: ClientId,
    connection: Connection,
    inbox: &Sender<Message>,
) -> Option<Box<dyn Read + Send>> {
    let Connection {
        mut reader,
        mut writer,
    } = connection;
    match read_request(&mut *reader) {
        Ok(Asked::Request(request)) => {
            let _ = inbox.send(Message::Request {
                client,
                request,
                writer,
            });
        }
        Ok(Asked::ShutDown) => {
            log::info!("client {}: asks to shut down", client.0);
            let _ = inbox.send(Message::Shutdown);
        }
        Ok(Asked::Nothing) => return None,
        Err(error) => {
            log::warn!("client {}: {error}", client.0);
            let refusal = Reply::Error {
                // Whatever the defect, the two peers do not understand each
                // other and nothing was started.
                error_kind: ErrorKind::ProtocolMismatch,
                message: error.to_string(),
            };
            let _ = write_all(&mut *writer, &encode(&refusal), Some(REFUSAL_TIMEOUT));
            writer.shutdown();
        }
    }
    Some(reader)
}

fn read_request(reader: &mut dyn Read) -> Result<Asked, DecodeError> {
    let mut decoder = Decoder::new();
    let mut buffer = [0; 4096];
    let mut starting = true;
    loop {
        let count = match reader.read(&mut buffer) {
            Ok(0) | Err(_) => return decoder.finish().map(|()| Asked::Nothing),
            Ok(count) => count,
        };
        // These two are so short that they always come in one piece.
        if mem::take(&mut starting) {
            match &buffer[..count] {
                NOTHING => return Ok(Asked::Nothing),
                SHUT_DOWN => return Ok(Asked::ShutDown),
                _ => {}
            }
        }
        if let Some(first) = decoder.feed(&buffer[..count]).into_iter().next() {
            return first.map(Asked::Request);
        }
    }
}

/// Writes the replies until the control thread closes the queue, then closes
/// the connection. A client that does not read them in time is considered gone,
/// except during a download, which has no reason to end for that.
pub fn write(
    client: ClientId,
    mut writer: Box<dyn ConnectionWriter>,
    timeout: Duration,
    replies: &Receiver<Reply>,
    inbox: &Sender<Message>,
) {
    let outcome = replies.iter().try_for_each(|reply| {
        let timeout = match reply {
            Reply::Pull(_) => None,
            _ => Some(timeout),
        };
        write_all(&mut *writer, &encode(&reply), timeout)
    });
    if let Err(error) = outcome {
        log::warn!("client {}: {error}", client.0);
        let _ = inbox.send(Message::ClientGone(client));
    }
    writer.shutdown();
}

/// Writes a whole message within the timeout, if any. Limiting the single
/// writes would not be enough: a client that reads a few bytes now and then
/// could make a message last forever.
fn write_all(
    writer: &mut dyn ConnectionWriter,
    mut bytes: &[u8],
    timeout: Option<Duration>,
) -> io::Result<()> {
    let start = Instant::now();
    while !bytes.is_empty() {
        let left = timeout.map(|timeout| timeout.saturating_sub(start.elapsed()));
        if left.is_some_and(|left| left.is_zero()) {
            return Err(io::ErrorKind::TimedOut.into());
        }
        writer.set_write_timeout(left)?;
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
        let error = write_all(&mut *daemon.writer, &[0; 1_000], Some(timeout)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        daemon.writer.shutdown();
        slow.join().unwrap();
    }
}
