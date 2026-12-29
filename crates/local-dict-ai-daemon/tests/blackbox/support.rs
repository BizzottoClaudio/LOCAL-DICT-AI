//! Runs the real `local-dict-ai-daemon` and `local-dict-ai` and observes them
//! from outside.

use std::fs;
use std::io::{PipeReader, PipeWriter, Read, Write, pipe};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::thread;
use std::time::{Duration, Instant};

use ldict_ipc::{Connection, NativeTransport, Transport};
use ldict_proto::codec::{Decoder, encode};
use ldict_proto::{Reply, Request, StatusReport};
use serde_json::{Value, json};
use tempfile::TempDir;

/// Generous: it only bounds how long a broken test takes to fail.
const DEADLINE: Duration = Duration::from_secs(60);

/// What the plan calls "within a second".
pub const PROMPTLY: Duration = Duration::from_secs(1);

/// The model file of all the sessions. The scripted engine never opens it.
pub const MODEL: &str = if cfg!(windows) {
    r"C:\models\scripted.gguf"
} else {
    "/models/scripted.gguf"
};

/// Bytes written by a process, collected by a thread as they come.
#[derive(Clone, Default)]
pub struct Stream(Arc<(Mutex<Collected>, Condvar)>);

#[derive(Default)]
struct Collected {
    bytes: Vec<u8>,
    ended: bool,
}

impl Stream {
    fn collect(mut input: impl Read + Send + 'static) -> Self {
        let stream = Self::default();
        let same = stream.clone();
        thread::spawn(move || {
            let mut buffer = [0; 4096];
            loop {
                let count = input.read(&mut buffer).unwrap_or(0);
                let (collected, changed) = &*same.0;
                let mut collected = collected.lock().unwrap();
                collected.bytes.extend(&buffer[..count]);
                collected.ended = count == 0;
                changed.notify_all();
                if count == 0 {
                    return;
                }
            }
        });
        stream
    }

    /// Waits until `find` finds something in the output so far. It also
    /// receives whether the output is complete.
    ///
    /// # Panics
    ///
    /// At the deadline, or at the end of the output.
    fn wait<T>(&self, what: &str, find: impl Fn(&[u8], bool) -> Option<T>) -> T {
        let start = Instant::now();
        let (collected, changed) = &*self.0;
        let mut collected = collected.lock().unwrap();
        loop {
            if let Some(found) = find(&collected.bytes, collected.ended) {
                return found;
            }
            assert!(
                !collected.ended && start.elapsed() < DEADLINE,
                "waiting for {what}, found: {}",
                String::from_utf8_lossy(&collected.bytes)
            );
            collected = changed.wait_timeout(collected, DEADLINE).unwrap().0;
        }
    }

    /// Like [`wait`](Self::wait), for conditions that need no name.
    pub fn wait_for<T>(&self, find: impl Fn(&[u8], bool) -> Option<T>) -> T {
        self.wait("an output", find)
    }

    /// Whether the output so far contains this.
    pub fn contains(&self, text: &str) -> bool {
        let collected = self.0.0.lock().unwrap();
        String::from_utf8_lossy(&collected.bytes).contains(text)
    }

    pub fn all(&self) -> Vec<u8> {
        self.wait("the end", |bytes, ended| ended.then(|| bytes.to_vec()))
    }

    /// Complete lines so far.
    fn lines(bytes: &[u8]) -> Vec<String> {
        bytes
            .split_inclusive(|byte| *byte == b'\n')
            .filter_map(|line| line.strip_suffix(b"\n"))
            .map(|line| String::from_utf8(line.to_vec()).unwrap())
            .collect()
    }

    /// Waits until at least `count` lines start with `prefix`.
    fn wait_lines(&self, prefix: &str, count: usize) {
        let what = format!("{count} times {prefix:?}");
        self.wait(&what, |bytes, _| {
            let lines = Self::lines(bytes);
            let found = lines.iter().filter(|line| line.starts_with(prefix));
            (found.count() >= count).then_some(())
        });
    }
}

/// On macOS a pipe being created can leak into a process being started by
/// another thread, which would then keep it open: written to create pipes, read
/// to start processes.
static PIPES: RwLock<()> = RwLock::new(());

/// The standard streams of a process to be started.
pub struct Pipes {
    stdin: Stdio,
    /// The other end of `stdin`, if it is ours.
    input: Option<PipeWriter>,
    /// Stdout and stderr.
    outputs: [(PipeReader, PipeWriter); 2],
}

impl Pipes {
    pub fn new() -> Self {
        let (stdin, input) = new_pipe();
        Self {
            input: Some(input),
            ..Self::with_stdin(stdin)
        }
    }

    /// With this stdin instead of a pipe that stays open.
    pub fn with_stdin(stdin: impl Into<Stdio>) -> Self {
        Self {
            stdin: stdin.into(),
            input: None,
            outputs: [new_pipe(), new_pipe()],
        }
    }
}

pub fn new_pipe() -> (PipeReader, PipeWriter) {
    let _guard = PIPES.write().unwrap();
    pipe().unwrap()
}

/// Starts a process on its own, without pipes.
pub fn start(command: &mut Command) -> Child {
    let _guard = PIPES.read().unwrap();
    command
        .spawn()
        .unwrap_or_else(|error| panic!("{command:?}: {error}"))
}

/// A process with all its output collected. Killed when dropped.
pub struct Process {
    child: Child,
    /// Closed when dropped, unless the process was given another one.
    pub stdin: Option<PipeWriter>,
    pub stdout: Stream,
    pub stderr: Stream,
}

/// How a process ended.
#[derive(Debug)]
pub struct Finished {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl Process {
    pub fn spawn(command: &mut Command) -> Self {
        Self::spawn_with(command, Pipes::new())
    }

    pub fn spawn_with(command: &mut Command, pipes: Pipes) -> Self {
        let (mut process, stdout) = Self::spawn_unread_with(command, pipes);
        process.stdout = Stream::collect(stdout);
        process
    }

    /// Leaves stdout to the caller.
    pub fn spawn_unread(command: &mut Command) -> (Self, PipeReader) {
        Self::spawn_unread_with(command, Pipes::new())
    }

    fn spawn_unread_with(command: &mut Command, pipes: Pipes) -> (Self, PipeReader) {
        let Pipes {
            stdin,
            input,
            outputs: [(output, stdout), (errors, stderr)],
        } = pipes;
        let child = start(command.stdin(stdin).stdout(stdout).stderr(stderr));
        // The command still owns the ends of the process.
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let process = Self {
            child,
            stdin: input,
            stdout: Stream::collect(std::io::empty()),
            stderr: Stream::collect(errors),
        };
        (process, output)
    }

    pub fn id(&self) -> u32 {
        self.child.id()
    }

    /// Abruptly, without a chance to clean up.
    pub fn kill(&mut self) {
        self.child.kill().unwrap();
        self.child.wait().unwrap();
    }

    pub fn finish(mut self) -> Finished {
        // The output ends when the process does.
        let (stdout, stderr) = (self.stdout.all(), self.stderr.all());
        Finished {
            code: self.child.wait().unwrap().code(),
            stdout: String::from_utf8(stdout).unwrap(),
            stderr: String::from_utf8(stderr).unwrap(),
        }
    }

    /// Closes its stdin and waits for its end. Does not panic.
    #[cfg(target_os = "macos")]
    pub fn release(mut self) {
        self.stdin = None;
        let _ = self.child.wait();
    }

    /// Waits for an event of `listen --format jsonl`.
    pub fn event(&self, name: &str) -> Value {
        self.stdout.wait(name, |bytes, _| {
            events(&Stream::lines(bytes))
                .into_iter()
                .find(|event| event["event"] == name)
        })
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn events(lines: &[String]) -> Vec<Value> {
    lines
        .iter()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

impl Finished {
    /// The events of `listen --format jsonl`.
    pub fn events(&self) -> Vec<Value> {
        assert!(self.stdout.is_empty() || self.stdout.ends_with('\n'));
        events(&self.stdout.lines().map(str::to_owned).collect::<Vec<_>>())
    }

    /// Exit code and stdout, for the comparisons. On failure stderr helps.
    #[track_caller]
    pub fn assert(&self, code: i32, stdout: &str) {
        assert_eq!((self.code, &*self.stdout), (Some(code), stdout), "{self:?}");
    }
}

/// A data directory, and the ways to use it.
pub struct Home(TempDir);

impl Home {
    /// The model is configured, everything else is at its default.
    pub fn new() -> Self {
        let home = Self(tempfile::tempdir().unwrap());
        home.configure("");
        home
    }

    /// Adds lines to the configuration.
    pub fn configure(&self, lines: &str) {
        let text = format!("model = '{MODEL}'\n{lines}\n");
        fs::write(self.path().join("config.toml"), text).unwrap();
    }

    pub fn path(&self) -> &Path {
        self.0.path()
    }

    /// The log file of the daemon.
    pub fn log(&self) -> String {
        fs::read_to_string(self.path().join("logs").join("daemon.log")).unwrap()
    }

    /// A program that uses this directory.
    pub fn command(&self, program: &Path) -> Command {
        let mut command = Command::new(program);
        command.env("LOCAL_DICT_AI_HOME", self.path());
        command.env_remove("LOCAL_DICT_AI_LOG");
        command
    }

    /// A daemon that follows a script.
    pub fn daemon(&self, script: &Value) -> Command {
        // Not in the directory: two daemons may start together.
        let file = tempfile::Builder::new().tempfile_in(self.path()).unwrap();
        fs::write(file.path(), script.to_string()).unwrap();
        let (_, path) = file.keep().unwrap();
        let mut command = self.command(Path::new(env!("CARGO_BIN_EXE_local-dict-ai-daemon")));
        command.arg("--script").arg(path);
        command
    }

    /// `local-dict-ai` with these arguments.
    pub fn cli(&self, arguments: &[&str]) -> Command {
        let mut command = self.command(&cli_program());
        command.args(arguments);
        command
    }

    pub fn run(&self, arguments: &[&str]) -> Finished {
        Process::spawn(&mut self.cli(arguments)).finish()
    }

    /// Starts `listen --format jsonl`.
    pub fn listen(&self, arguments: &[&str]) -> Process {
        let arguments = [&["listen", "--format", "jsonl"], arguments].concat();
        Process::spawn(&mut self.cli(&arguments))
    }

    /// Sends a request without the CLI.
    pub fn send(&self, request: &Request) -> Connection {
        let mut connection = NativeTransport::new(self.path()).connect(DEADLINE).unwrap();
        connection.writer.write_all(&encode(request)).unwrap();
        connection
    }

    /// The single reply to a request sent without the CLI.
    pub fn ask(&self, request: &Request) -> Reply {
        let mut line = Vec::new();
        let mut connection = self.send(request);
        connection.reader.read_to_end(&mut line).unwrap();
        Decoder::new().feed(&line).remove(0).unwrap()
    }

    pub fn status(&self) -> StatusReport {
        match self.ask(&Request::Status) {
            Reply::Status(status) => status,
            other => panic!("not a status: {other:?}"),
        }
    }

    /// Waits until no session is in progress.
    pub fn wait_idle(&self) {
        eventually("the end of the session", || self.status().session.is_none());
    }
}

/// Waits for something that can only be polled.
#[track_caller]
pub fn eventually(what: &str, condition: impl Fn() -> bool) {
    let start = Instant::now();
    while !condition() {
        assert!(start.elapsed() < DEADLINE, "waiting for {what}");
        thread::sleep(Duration::from_millis(2));
    }
}

/// Cargo builds `local-dict-ai` next to `local-dict-ai-daemon` when the whole
/// workspace is tested.
pub fn cli_program() -> PathBuf {
    let name = format!("local-dict-ai{}", std::env::consts::EXE_SUFFIX);
    let program = Path::new(env!("CARGO_BIN_EXE_local-dict-ai-daemon")).with_file_name(name);
    assert!(
        program.exists(),
        "{} is missing: test with --workspace",
        program.display()
    );
    program
}

/// A running daemon with its own directory.
pub struct Daemon {
    pub home: Home,
    pub process: Process,
}

impl Daemon {
    pub fn start(script: &Value) -> Self {
        Self::start_in(Home::new(), script)
    }

    pub fn start_in(home: Home, script: &Value) -> Self {
        let command = home.daemon(script);
        Self::spawn(home, command)
    }

    /// With the real engine and voice detector, listening to a WAV.
    #[cfg(feature = "transcribe-cpp")]
    pub fn start_real(home: Home, wav: &Path) -> Self {
        let mut command = home.command(Path::new(env!("CARGO_BIN_EXE_local-dict-ai-daemon")));
        command.arg("--wav").arg(wav);
        Self::spawn(home, command)
    }

    fn spawn(home: Home, mut command: Command) -> Self {
        let process = Process::spawn(&mut command);
        process.stdout.wait_lines("listening", 1);
        Self { home, process }
    }

    /// Kills it and starts another in the same directory.
    pub fn replace(self, script: &Value) -> Self {
        let Self { home, mut process } = self;
        process.kill();
        Self::start_in(home, script)
    }

    fn command(&mut self, line: &str) {
        let stdin = self.process.stdin.as_mut().unwrap();
        writeln!(stdin, "{line}").unwrap();
    }

    /// Opens a gate of the script.
    pub fn open(&mut self, gate: &str) {
        self.command(&format!("open {gate}"));
    }

    /// Connects these microphones instead of the current ones.
    pub fn connect(&mut self, devices: &Value) {
        let before = self.count("devices");
        self.command(&format!("devices {devices}"));
        self.wait("devices", before + 1);
    }

    /// Moves the clock. The timers that expire have fired when it returns.
    pub fn advance(&mut self, duration: Duration) {
        let before = self.count("advanced");
        self.command(&format!("advance {}", duration.as_millis()));
        self.wait("advanced", before + 1);
    }

    /// Asks for an orderly shutdown and waits for it.
    pub fn stop(self) -> (Home, Finished) {
        let Self { home, mut process } = self;
        process.stdin = None;
        (home, process.finish())
    }

    /// Waits until the daemon has reported something `count` times.
    pub fn wait(&self, prefix: &str, count: usize) {
        self.process.stdout.wait_lines(prefix, count);
    }

    /// What the daemon has reported so far. The latest lines may still be on
    /// their way, even after a client has seen their effects: to look for a line
    /// that must be there, [`wait`](Self::wait) for it first.
    pub fn observed(&self) -> Vec<String> {
        self.process
            .stdout
            .wait("", |bytes, _| Some(Stream::lines(bytes)))
    }

    pub fn count(&self, prefix: &str) -> usize {
        let observed = self.observed();
        observed.iter().filter(|l| l.starts_with(prefix)).count()
    }

    /// The device is closed, no session is left and the next one works. The
    /// next session of the script must be [`mute`].
    pub fn assert_reusable(&mut self) {
        self.home.wait_idle();
        self.wait("closed", self.count("opened"));
        let next = self.home.listen(&["--session-id", "next"]);
        next.event("ready");
        assert_eq!(self.home.run(&["cancel"]).code, Some(0));
        assert_eq!(next.finish().code, Some(130));
        self.wait("closed", self.count("opened"));
    }
}

/// A session with a microphone that works and hears nothing.
pub fn mute() -> Value {
    json!({"steps": [{"silence": 100}]})
}

/// One second of speech and the pause that closes the segment.
pub fn segment() -> [Value; 2] {
    [json!({"speech": 1000}), json!({"silence": 700})]
}

/// Steps in which `segments` are dictated, followed by others.
pub fn dictation(segments: usize, after: &[Value]) -> Vec<Value> {
    let mut steps: Vec<Value> = (0..segments).flat_map(|_| segment()).collect();
    steps.extend_from_slice(after);
    steps
}

/// Fails if `operation` is slower than [`PROMPTLY`].
#[track_caller]
pub fn promptly<T>(operation: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let result = operation();
    let elapsed = start.elapsed();
    assert!(elapsed < PROMPTLY, "it took {elapsed:?}");
    result
}
