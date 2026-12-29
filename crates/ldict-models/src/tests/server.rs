//! An HTTP server that answers as a closure tells it to.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use rustls::{ServerConfig, ServerConnection, StreamOwned};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub path: String,
    pub user_agent: String,
    /// First byte asked for with `Range`.
    pub start: Option<usize>,
}

#[derive(Debug, Clone)]
pub struct Reply {
    pub status: u16,
    pub headers: Vec<String>,
    pub body: Vec<u8>,
    /// Keep the connection open and silent after the body.
    pub hang: bool,
}

impl Reply {
    pub fn new(status: u16, headers: &[String], body: &[u8]) -> Self {
        Self {
            status,
            headers: headers.to_vec(),
            body: body.to_vec(),
            hang: false,
        }
    }

    /// What a correct server answers.
    pub fn honest(request: &Request, file: &[u8]) -> Self {
        match request.start {
            None => Self::new(200, &[format!("Content-Length: {}", file.len())], file),
            Some(start) if start < file.len() => {
                let (length, last) = (file.len(), file.len() - 1);
                let headers = [
                    format!("Content-Length: {}", length - start),
                    format!("Content-Range: bytes {start}-{last}/{length}"),
                ];
                Self::new(206, &headers, &file[start..])
            }
            Some(_) => Self::new(
                416,
                &[format!("Content-Range: bytes */{}", file.len())],
                b"",
            ),
        }
    }

    /// Sends only `length` bytes of the promised body.
    pub fn cut(mut self, length: usize) -> Self {
        self.body.truncate(length);
        self
    }

    pub fn hang(mut self) -> Self {
        self.hang = true;
        self
    }
}

/// Stops when dropped: the tests start hundreds, and macOS allows a process
/// only 256 open files by default.
pub struct Server {
    pub url: String,
    address: SocketAddr,
    stopped: Arc<AtomicBool>,
    requests: Arc<Mutex<Vec<Request>>>,
}

impl Server {
    pub fn start(answer: impl FnMut(&Request) -> Reply + Send + 'static) -> Self {
        Self::listen(None, answer)
    }

    pub fn start_tls(
        config: ServerConfig,
        answer: impl FnMut(&Request) -> Reply + Send + 'static,
    ) -> Self {
        Self::listen(Some(Arc::new(config)), answer)
    }

    fn listen(
        tls: Option<Arc<ServerConfig>>,
        mut answer: impl FnMut(&Request) -> Reply + Send + 'static,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let stopped = Arc::new(AtomicBool::new(false));
        let stop = stopped.clone();
        let scheme = if tls.is_some() { "https" } else { "http" };
        let requests = Arc::new(Mutex::new(Vec::new()));
        let log = requests.clone();
        thread::spawn(move || {
            let mut open = Vec::new();
            for stream in listener.incoming() {
                if stop.load(Ordering::SeqCst) {
                    return;
                }
                let stream = stream.expect("the test server cannot accept");
                let mut stream: Box<dyn Stream> = match &tls {
                    None => Box::new(stream),
                    Some(config) => {
                        let connection = ServerConnection::new(config.clone()).unwrap();
                        Box::new(StreamOwned::new(connection, stream))
                    }
                };
                let Some(request) = read_request(&mut stream) else {
                    continue;
                };
                log.lock().unwrap().push(request.clone());
                let reply = answer(&request);
                // The client may have gone away in the meantime.
                let _ = write_reply(&mut stream, &reply);
                if reply.hang {
                    open.push(stream);
                }
            }
        });
        Self {
            url: format!("{scheme}://{address}"),
            address,
            stopped,
            requests,
        }
    }

    pub fn requests(&self) -> Vec<Request> {
        self.requests.lock().unwrap().clone()
    }

    /// The first byte asked for by each request.
    pub fn starts(&self) -> Vec<Option<usize>> {
        self.requests()
            .iter()
            .map(|request| request.start)
            .collect()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::SeqCst);
        // Wakes up the thread that accepts.
        let _ = TcpStream::connect(self.address);
    }
}

trait Stream: Read + Write + Send {}
impl<T: Read + Write + Send> Stream for T {}

fn read_request(stream: &mut impl Read) -> Option<Request> {
    let mut lines = BufReader::new(stream).lines().map_while(Result::ok);
    let path = lines.next()?.split(' ').nth(1)?.to_owned();
    let mut request = Request {
        path,
        user_agent: String::new(),
        start: None,
    };
    for line in lines.take_while(|line| !line.is_empty()) {
        let (name, value) = line.split_once(": ")?;
        match name.to_ascii_lowercase().as_str() {
            "user-agent" => value.clone_into(&mut request.user_agent),
            "range" => {
                let start = value.strip_prefix("bytes=")?.strip_suffix('-')?;
                request.start = Some(start.parse().ok()?);
            }
            _ => {}
        }
    }
    Some(request)
}

fn write_reply(stream: &mut impl Write, reply: &Reply) -> std::io::Result<()> {
    let mut head = format!(
        "HTTP/1.1 {} Scripted\r\nConnection: close\r\n",
        reply.status
    );
    for header in &reply.headers {
        head += header;
        head += "\r\n";
    }
    head += "\r\n";
    stream.write_all(head.as_bytes())?;
    stream.write_all(&reply.body)?;
    stream.flush()
}
