//! The named pipe between real processes. The children are this same test
//! binary, started again to run only [`child`].

#![cfg(windows)]

use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use ldict_ipc::windows::PipeTransport;
use ldict_ipc::{BindError, ConnectError, Connection, Transport};

const DATA: &str = "LOCAL_DICT_AI_TEST_CHILD_DATA";

/// Enough for a slow machine; reached only by a failing test.
const LONG: Duration = Duration::from_secs(30);

/// How long a connection may outlive the process at its other end.
const ONE_SECOND: Duration = Duration::from_secs(1);

/// A data directory that no other test uses. Nothing is created on disk.
fn data(test: &str) -> PathBuf {
    PathBuf::from(format!(
        r"C:\local-dict-ai-test\processes\{}\{test}",
        std::process::id()
    ))
}

/// A process that executes one command per line and answers each.
struct Process {
    child: Child,
    commands: ChildStdin,
    answers: BufReader<ChildStdout>,
}

impl Process {
    fn start(test: &str) -> Self {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "child", "--nocapture"])
            .env(DATA, data(test))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        Self {
            commands: child.stdin.take().unwrap(),
            answers: BufReader::new(child.stdout.take().unwrap()),
            child,
        }
    }

    fn send(&mut self, command: &str) {
        writeln!(self.commands, "{command}").unwrap();
    }

    fn answer(&mut self) -> String {
        loop {
            let mut line = String::new();
            let count = self.answers.read_line(&mut line).unwrap();
            assert_ne!(count, 0, "the child has died");
            // The rest is the output of the test harness.
            if let Some(answer) = line.trim_end().strip_prefix('@') {
                return answer.into();
            }
        }
    }

    fn ask(&mut self, command: &str) -> String {
        self.send(command);
        self.answer()
    }

    fn kill(&mut self) {
        self.child.kill().unwrap();
        self.child.wait().unwrap();
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        // Fails if the test has already killed it.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Not a test: what the child processes execute. Does nothing otherwise.
#[test]
fn child() {
    let Some(data) = std::env::var_os(DATA) else {
        return;
    };
    let transport = PipeTransport::new(data.as_ref());
    let mut listener = None;
    let mut connections: Vec<Connection> = Vec::new();
    for command in io::stdin().lines() {
        let answer = match command.unwrap().as_str() {
            "bind" => match transport.bind() {
                Ok(bound) => {
                    listener = Some(bound);
                    "won".into()
                }
                Err(BindError::AlreadyRunning) => "lost".into(),
                Err(error) => format!("{error}"),
            },
            "unbind" => {
                listener = None;
                "done".into()
            }
            "accept" => {
                connections.push(listener.as_mut().unwrap().accept().unwrap());
                "done".into()
            }
            "connect" => {
                connections.push(transport.connect(LONG).unwrap());
                "done".into()
            }
            "say bye" => {
                let connection = connections.last_mut().unwrap();
                connection.writer.write_all(b"bye").unwrap();
                "done".into()
            }
            command => panic!("unknown command {command}"),
        };
        // The harness may have left a line unfinished.
        println!("\n@{answer}");
    }
}

/// Reads to the end and returns how long it took after `start`.
fn time_to_end(connection: &mut Connection, start: Instant, expected: &[u8]) -> Duration {
    let mut bytes = Vec::new();
    connection.reader.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, expected);
    start.elapsed()
}

#[test]
fn two_daemons_race_exactly_one_survives() {
    let mut daemons = [Process::start("race"), Process::start("race")];
    let mut wins = [0; 2];
    for round in 0..300 {
        // Neither has a systematic advantage.
        if round % 2 == 0 {
            daemons.iter_mut().for_each(|daemon| daemon.send("bind"));
        } else {
            daemons
                .iter_mut()
                .rev()
                .for_each(|daemon| daemon.send("bind"));
        }
        let answers = daemons.each_mut().map(Process::answer);
        let winner = match answers.each_ref().map(String::as_str) {
            ["won", "lost"] => 0,
            ["lost", "won"] => 1,
            _ => panic!("round {round}: {answers:?}"),
        };
        wins[winner] += 1;
        daemons[winner].ask("unbind");
    }
    println!("wins: {wins:?}");
}

#[test]
fn killed_daemon_frees_the_address_even_if_clients_have_not_noticed() {
    let transport = PipeTransport::new(&data("killed-daemon"));
    let mut daemon = Process::start("killed-daemon");
    for _ in 0..10 {
        assert_eq!(daemon.ask("bind"), "won");
        let mut client = transport.connect(LONG).unwrap();
        daemon.ask("accept");
        daemon.ask("say bye");
        // This one is never accepted.
        let mut queued = transport.connect(LONG).unwrap();
        let mut next = Process::start("killed-daemon");
        assert_eq!(next.ask("bind"), "lost");

        let start = Instant::now();
        daemon.kill();
        assert!(matches!(
            transport.connect(LONG),
            Err(ConnectError::NotRunning)
        ));
        assert_eq!(next.ask("bind"), "won");
        next.ask("unbind");
        assert!(time_to_end(&mut client, start, b"bye") < ONE_SECOND);
        assert!(time_to_end(&mut queued, start, b"") < ONE_SECOND);
        daemon = next;
    }
}

#[test]
fn killed_client_closes_the_connection_within_a_second() {
    let mut listener = PipeTransport::new(&data("killed-client")).bind().unwrap();
    let mut client = Process::start("killed-client");
    let mut accept = || {
        client.ask("connect");
        listener.accept().unwrap()
    };
    let (mut reading, mut writing, mut talking) = (accept(), accept(), accept());
    client.ask("say bye");

    let reading = thread::spawn(move || {
        time_to_end(&mut reading, Instant::now(), b"");
        Instant::now()
    });
    let writing = thread::spawn(move || {
        let error = loop {
            if let Err(error) = writing.writer.write(&[0; 1000]) {
                break error;
            }
        };
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
        Instant::now()
    });
    // Long enough for both to be blocked.
    thread::sleep(Duration::from_millis(100));
    assert!(!reading.is_finished() && !writing.is_finished());

    let start = Instant::now();
    client.kill();
    assert!(reading.join().unwrap() - start < ONE_SECOND);
    assert!(writing.join().unwrap() - start < ONE_SECOND);
    assert!(time_to_end(&mut talking, start, b"bye") < ONE_SECOND);
}
