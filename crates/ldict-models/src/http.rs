//! One HTTP request on a thread of its own.
//!
//! A blocking read cannot be interrupted, so the caller waits on a channel
//! instead and can give up at any moment. A thread left behind owns nothing
//! but its connection, and ends at the next chunk or timeout.

use std::io::Read;
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::thread;
use std::time::Duration;

use ureq::Agent;
use ureq::http::Response;
use ureq::http::header::{CONTENT_LENGTH, CONTENT_RANGE, RANGE};
use ureq::tls::{RootCerts, TlsConfig};

use crate::Error;

/// Says nothing about the user, the machine or this program.
const USER_AGENT: &str = "model-downloader/1.0";
const CHUNK: usize = 128 * 1024;
/// Chunks received but not yet written.
const QUEUE: usize = 8;
/// How long a cancellation can go unnoticed while the network is silent.
const CANCEL_POLL: Duration = Duration::from_millis(50);

#[derive(Debug, Clone)]
pub(crate) struct Options {
    /// Refuse plain HTTP, also as the target of a redirect.
    pub https_only: bool,
    /// For the name lookup and, separately, for the connection.
    pub connect_timeout: Duration,
    /// Longest wait for the next bytes.
    pub stall_timeout: Duration,
    pub roots: RootCerts,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            https_only: true,
            connect_timeout: Duration::from_secs(15),
            stall_timeout: Duration::from_secs(30),
            roots: RootCerts::WebPki,
        }
    }
}

/// What the thread sends: one `Head`, any number of `Data`, one `End`. An
/// error is always the last message.
pub(crate) enum Message {
    Head(Head),
    Data(Vec<u8>),
    End,
}

pub(crate) struct Head {
    pub status: u16,
    pub length: Option<u64>,
    /// First byte and total size from `Content-Range: bytes 5-9/10`.
    pub range: Option<(u64, u64)>,
}

/// Requests `url` from byte `start` on.
pub(crate) fn get(url: String, start: u64, options: &Options) -> Receiver<Result<Message, Error>> {
    let agent = agent(options);
    let (sender, receiver) = sync_channel(QUEUE);
    thread::spawn(move || {
        let last = transfer(&agent, &url, start, &sender).map(|()| Message::End);
        // Nobody listens any more if the caller gave up.
        let _ = sender.send(last);
    });
    receiver
}

/// Waits for the next message of [`get`].
pub(crate) fn next(
    messages: &Receiver<Result<Message, Error>>,
    cancelled: &dyn Fn() -> bool,
) -> Result<Message, Error> {
    loop {
        if cancelled() {
            return Err(Error::Cancelled);
        }
        match messages.recv_timeout(CANCEL_POLL) {
            Ok(message) => return message,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                return Err(Error::Network("the transfer thread ended".to_owned()));
            }
        }
    }
}

/// Requests the whole of `url` and hands over its bytes as they come. For the
/// files that are not models.
///
/// `cancelled` is polled, also while the network is silent.
///
/// # Errors
///
/// See [`Error`], and whatever `receive` returns.
pub fn fetch(
    url: &str,
    https_only: bool,
    receive: &mut dyn FnMut(&[u8]) -> Result<(), Error>,
    cancelled: &dyn Fn() -> bool,
) -> Result<(), Error> {
    let options = Options {
        https_only,
        ..Options::default()
    };
    let messages = get(url.to_owned(), 0, &options);
    let mut expected = None;
    let mut received = 0;
    loop {
        match next(&messages, cancelled)? {
            Message::Head(head) if head.status == 200 => expected = head.length,
            Message::Head(head) => return Err(Error::Status(head.status)),
            Message::Data(chunk) => {
                received += chunk.len() as u64;
                receive(&chunk)?;
            }
            Message::End if expected.is_none_or(|expected| expected == received) => return Ok(()),
            Message::End => {
                return Err(Error::Network(format!(
                    "the connection closed after {received} bytes"
                )));
            }
        }
    }
}

fn agent(options: &Options) -> Agent {
    let tls = TlsConfig::builder()
        .root_certs(options.roots.clone())
        .build();
    Agent::config_builder()
        .https_only(options.https_only)
        .http_status_as_error(false)
        .user_agent(USER_AGENT)
        .tls_config(tls)
        .timeout_resolve(Some(options.connect_timeout))
        .timeout_connect(Some(options.connect_timeout))
        .timeout_per_read(Some(options.stall_timeout))
        .timeout_per_write(Some(options.stall_timeout))
        .build()
        .new_agent()
}

fn transfer(
    agent: &Agent,
    url: &str,
    start: u64,
    sender: &SyncSender<Result<Message, Error>>,
) -> Result<(), Error> {
    let mut request = agent.get(url);
    if start > 0 {
        request = request.header(RANGE, format!("bytes={start}-"));
    }
    let response = request.call().map_err(|error| match error {
        ureq::Error::RequireHttpsOnly(_) => Error::NotHttps,
        other => Error::Network(other.to_string()),
    })?;
    if sender.send(Ok(Message::Head(head(&response)))).is_err() {
        return Ok(());
    }

    let mut body = response.into_body().into_reader();
    loop {
        let mut chunk = vec![0; CHUNK];
        let read = body
            .read(&mut chunk)
            .map_err(|error| Error::Network(error.to_string()))?;
        chunk.truncate(read);
        if read == 0 || sender.send(Ok(Message::Data(chunk))).is_err() {
            return Ok(());
        }
    }
}

fn head<T>(response: &Response<T>) -> Head {
    let header = |name| response.headers().get(name)?.to_str().ok();
    Head {
        status: response.status().as_u16(),
        length: header(CONTENT_LENGTH).and_then(|value| value.parse().ok()),
        range: header(CONTENT_RANGE).and_then(parse_range),
    }
}

fn parse_range(value: &str) -> Option<(u64, u64)> {
    let (range, total) = value.strip_prefix("bytes ")?.split_once('/')?;
    let (first, _) = range.split_once('-')?;
    Some((first.parse().ok()?, total.parse().ok()?))
}
