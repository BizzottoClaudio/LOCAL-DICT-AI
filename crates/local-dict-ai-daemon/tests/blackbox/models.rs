//! The commands on the models, with a server of files on this machine.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use ldict_models::find;
use ldict_proto::ModelState;
use serde_json::{Value, json};

use crate::sessions::{INTERRUPTIONS, in_its_own_console, interrupt};
use crate::support::{Daemon, Finished, Home, Process, dictation, eventually, mute, promptly};

const ID: &str = "whisper-small";
const OTHER_ID: &str = "parakeet-tdt-0.6b-v3";

/// The file of all the models: this many times the same byte.
const SIZE: usize = 3_000_000;
const BYTE: u8 = b'm';
const SHA256: &str = "07c18a460aaa7e931a8bc1fedabf1f22ff7f699c7383375470b65e6a781b4655";

/// How the server answers a request.
#[derive(Clone, Copy)]
enum Answer {
    /// Correctly.
    Whole,
    /// With this many bytes of what was asked for, then nothing more, on a
    /// connection that stays open.
    Hang(usize),
    /// With nothing at all, on a connection that stays open.
    Mute,
    /// With a file of the right size and the wrong contents.
    Wrong,
    /// That there is no such file.
    Missing,
}

/// Serves one request at a time. Stops when dropped.
struct Server {
    address: SocketAddr,
    stopped: Arc<AtomicBool>,
    /// The first byte asked for by each request.
    starts: Arc<Mutex<Vec<usize>>>,
}

impl Server {
    /// Gives each answer in turn; the last one is repeated.
    fn start(answers: &[Answer]) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let server = Self {
            address: listener.local_addr().unwrap(),
            stopped: Arc::default(),
            starts: Arc::default(),
        };
        let (stopped, starts) = (server.stopped.clone(), server.starts.clone());
        let mut answers = answers.to_vec();
        thread::spawn(move || {
            let mut open = Vec::new();
            for stream in listener.incoming() {
                if stopped.load(Ordering::SeqCst) {
                    return;
                }
                let mut stream = stream.unwrap();
                let Some(start) = read_start(&stream) else {
                    continue;
                };
                starts.lock().unwrap().push(start);
                let answer = answers[0];
                if answers.len() > 1 {
                    answers.remove(0);
                }
                // The client may have gone away in the meantime.
                let _ = reply(&mut stream, start, answer);
                if let Answer::Hang(_) | Answer::Mute = answer {
                    open.push(stream);
                }
            }
        });
        server
    }

    fn starts(&self) -> Vec<usize> {
        self.starts.lock().unwrap().clone()
    }

    fn wait_requests(&self, count: usize) {
        eventually("a request", || self.starts().len() >= count);
    }

    /// Adds the server to a script.
    fn script(&self, mut script: Value) -> Value {
        script["models"] = json!({
            "url": format!("http://{}", self.address),
            "size": SIZE,
            "sha256": SHA256,
        });
        script
    }

    /// A daemon with a microphone that hears nothing.
    fn daemon(&self) -> Daemon {
        Daemon::start(&self.script(json!({"sessions": [mute()]})))
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::SeqCst);
        // Wakes up the thread that accepts.
        let _ = TcpStream::connect(self.address);
    }
}

fn read_start(stream: &TcpStream) -> Option<usize> {
    let mut start = 0;
    for line in BufReader::new(stream).lines() {
        let line = line.ok()?.to_ascii_lowercase();
        if line.is_empty() {
            return Some(start);
        }
        if let Some(range) = line.strip_prefix("range: bytes=") {
            start = range.strip_suffix('-')?.parse().ok()?;
        }
    }
    None
}

fn reply(stream: &mut TcpStream, start: usize, answer: Answer) -> std::io::Result<()> {
    let left = SIZE - start;
    let (byte, count) = match answer {
        Answer::Whole => (BYTE, left),
        Answer::Hang(count) => (BYTE, count),
        Answer::Wrong => (b'x', left),
        Answer::Mute => return Ok(()),
        Answer::Missing => {
            return stream.write_all(b"HTTP/1.1 404 No\r\nContent-Length: 0\r\n\r\n");
        }
    };
    let status = if start == 0 { "200 OK" } else { "206 Part" };
    write!(
        stream,
        "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {left}\r\n\
         Content-Range: bytes {start}-{}/{SIZE}\r\n\r\n",
        SIZE - 1
    )?;
    stream.write_all(&vec![byte; count])
}

/// Where the file of a model has to be.
fn file(home: &Home, id: &str) -> PathBuf {
    home.path().join("models").join(find(id).unwrap().file)
}

/// The size of an unfinished download.
fn part(home: &Home, id: &str) -> Option<u64> {
    let part = file(home, id).with_extension("gguf.part");
    fs::metadata(part).ok().map(|metadata| metadata.len())
}

/// As if it had been downloaded.
fn install(home: &Home, id: &str) {
    let file = file(home, id);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, vec![BYTE; SIZE]).unwrap();
}

#[track_caller]
fn assert_downloaded(home: &Home, id: &str) {
    assert!(fs::read(file(home, id)).unwrap() == vec![BYTE; SIZE]);
    assert_eq!(part(home, id), None);
}

#[track_caller]
fn assert_failed(finished: &Finished, code: i32, explanation: &str) {
    finished.assert(code, "");
    assert!(finished.stderr.contains(explanation), "{finished:?}");
}

/// The line of a model in `models list --format json`.
fn listed(home: &Home, id: &str) -> Value {
    let finished = home.run(&["models", "list", "--format", "json"]);
    assert_eq!(finished.code, Some(0), "{finished:?}");
    let models: Vec<Value> = serde_json::from_str(&finished.stdout).unwrap();
    models.into_iter().find(|model| model["id"] == id).unwrap()
}

/// Starts a download and waits until it has received `bytes`.
fn hanging_pull(home: &Home, id: &str, bytes: usize) -> Process {
    let pull = Process::spawn(&mut home.cli(&["models", "pull", id, "--format", "json"]));
    eventually("the first bytes", || part(home, id) == Some(bytes as u64));
    pull
}

#[test]
fn pulled_model_becomes_the_default_without_a_restart() {
    let server = Server::start(&[Answer::Whole]);
    let script = server.script(json!({
        "sessions": [{"steps": dictation(1, &[])}],
        "decodes": [{"text": "fine"}, {"text": "fine"}],
    }));
    let home = Home::new();
    home.configure("# mine\nlanguage = 'en' # not it");
    let daemon = Daemon::start_in(home, &script);
    let home = &daemon.home;

    // Nothing is downloaded unless asked for.
    let hint = "local-dict-ai models pull whisper-small";
    assert_failed(&home.run(&["listen", "--model", ID]), 6, hint);
    assert_failed(&home.run(&["models", "default", ID]), 6, hint);
    assert_eq!(listed(home, ID)["state"], "absent");
    assert!(server.starts().is_empty());
    assert_eq!(daemon.count("opened"), 0);

    let pull = home.run(&["models", "pull", ID, "--format", "json"]);
    assert_eq!((pull.code, &*pull.stderr), (Some(0), ""));
    let steps: Vec<Value> = pull
        .stdout
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let step = |state, bytes| json!({"state": state, "bytes": bytes, "total_bytes": SIZE});
    assert_eq!(steps[0], step("downloading", 0));
    assert!(steps.contains(&step("downloading", SIZE)));
    assert_eq!(steps.last(), Some(&step("verifying", SIZE)));
    assert_downloaded(home, ID);

    let before = fs::read_to_string(home.path().join("config.toml")).unwrap();
    assert_eq!(listed(home, ID)["default"], false);
    home.run(&["models", "default", ID]).assert(0, "");
    let model = listed(home, ID);
    assert_eq!(
        (&model["default"], &model["state"]),
        (&json!(true), &json!("downloaded"))
    );
    // Only the value changed.
    let after = fs::read_to_string(home.path().join("config.toml")).unwrap();
    let (old, new) = (before.lines().next(), format!("model = \"{ID}\""));
    assert_eq!(after, before.replace(old.unwrap(), &new));

    let listen = ["listen", "--stop-keyword", "fine"];
    let load = format!("load {}", file(home, ID).display());
    home.run(&listen).assert(0, "");
    assert!(daemon.observed().contains(&load), "{:?}", daemon.observed());

    let daemon = daemon.replace(&script);
    daemon.home.run(&listen).assert(0, "");
    assert!(daemon.observed().contains(&load));
}

#[test]
fn downloaded_models_are_kept_and_switched_without_a_restart() {
    let server = Server::start(&[Answer::Whole]);
    let daemon = Daemon::start(&server.script(json!({
        "sessions": vec![json!({"steps": dictation(1, &[])}); 4],
        "decodes": vec![json!({"text": "fine"}); 4],
    })));
    let home = &daemon.home;
    for id in [ID, OTHER_ID] {
        home.run(&["models", "pull", id]).assert(0, "");
    }

    let listen = ["listen", "--stop-keyword", "fine"];
    let mut expected = Vec::new();
    for id in [ID, OTHER_ID, ID] {
        home.run(&["models", "default", id]).assert(0, "");
        home.run(&listen).assert(0, "");
        expected.push(format!("load {}", file(home, id).display()));
        for listed_id in [ID, OTHER_ID] {
            let model = listed(home, listed_id);
            assert_eq!(model["state"], "downloaded");
            assert_eq!(model["default"], listed_id == id);
        }
    }

    // For one session only: the default model stays the same.
    let once = ["listen", "--stop-keyword", "fine", "--model", OTHER_ID];
    home.run(&once).assert(0, "");
    expected.push(format!("load {}", file(home, OTHER_ID).display()));
    assert_eq!(listed(home, ID)["default"], true);

    let loads: Vec<String> = daemon
        .observed()
        .into_iter()
        .filter(|line| line.starts_with("load "))
        .collect();
    assert_eq!(loads, expected);
    for id in [ID, OTHER_ID] {
        assert_downloaded(home, id);
    }
}

#[test]
fn text_reports_are_for_a_person() {
    let server = Server::start(&[Answer::Whole]);
    let daemon = server.daemon();
    let pull = daemon.home.run(&["models", "pull", ID]);
    pull.assert(0, "");
    assert!(pull.stderr.contains("verifying: 100%"), "{pull:?}");
    let list = daemon.home.run(&["models", "list"]);
    assert_eq!(list.stdout.lines().count(), 4);
    assert!(list.stdout.contains("whisper-small"), "{list:?}");
}

#[test]
fn unusable_requests_say_why() {
    let server = Server::start(&[Answer::Missing]);
    let daemon = server.daemon();
    let home = &daemon.home;
    for command in ["pull", "rm", "default"] {
        let unknown = home.run(&["models", command, "whisper-smal"]);
        assert_failed(&unknown, 2, "whisper-smal");
    }
    assert_failed(&home.run(&["models", "rm", ID]), 6, "not downloaded");
    assert_failed(&home.run(&["models", "pull", ID]), 6, "404");

    install(home, ID);
    let broken = "silense_ms = 700";
    fs::write(home.path().join("config.toml"), broken).unwrap();
    let default = home.run(&["models", "default", ID]);
    assert_failed(&default, 2, "silense_ms");
    let left = fs::read_to_string(home.path().join("config.toml")).unwrap();
    assert_eq!(left, broken);
}

#[test]
fn hash_mismatch_leaves_no_final_file() {
    let server = Server::start(&[Answer::Wrong, Answer::Whole]);
    let daemon = server.daemon();
    let pull = daemon.home.run(&["models", "pull", ID]);
    assert_eq!(pull.code, Some(6));
    assert!(pull.stderr.contains("SHA-256"), "{pull:?}");
    assert!(!file(&daemon.home, ID).exists());
    assert_eq!(listed(&daemon.home, ID)["state"], "absent");

    let again = daemon.home.run(&["models", "pull", ID]);
    assert_eq!(again.code, Some(0), "{again:?}");
    assert_downloaded(&daemon.home, ID);
}

#[test]
fn concurrent_pull_same_id_single_writer() {
    let server = Server::start(&[Answer::Hang(1000), Answer::Whole]);
    let daemon = server.daemon();
    let home = &daemon.home;
    let first = hanging_pull(home, ID, 1000);
    for command in ["pull", "rm"] {
        let second = home.run(&["models", command, ID]);
        assert_failed(&second, 4, "in progress");
    }
    assert_eq!(part(home, ID), Some(1000));
    let state = listed(home, ID);
    assert_eq!(
        (&state["state"], &state["received_bytes"]),
        (&json!("partial"), &json!(1000))
    );

    // Other models are independent.
    let other = home.run(&["models", "pull", OTHER_ID]);
    assert_eq!(other.code, Some(0), "{other:?}");
    home.run(&["models", "rm", OTHER_ID]).assert(0, "");
    assert!(!file(home, OTHER_ID).exists());
    drop(first);
}

/// Every way of closing the connection.
#[test]
fn interrupted_pull_is_resumed_by_the_next_one() {
    let ways = [None].into_iter().chain(INTERRUPTIONS.iter().map(Some));
    for interruption in ways {
        let server = Server::start(&[Answer::Hang(1000), Answer::Whole]);
        let daemon = server.daemon();
        let home = &daemon.home;
        let mut pull = home.cli(&["models", "pull", ID]);
        in_its_own_console(&mut pull);
        let mut pull = Process::spawn(&mut pull);
        eventually("the first bytes", || part(home, ID) == Some(1000));
        match interruption {
            None => pull.kill(),
            Some(keys) => {
                interrupt(keys, pull.id());
                pull.finish().assert(130, "");
            }
        }

        // The thread of the first one may need a moment to notice.
        eventually("the end of the first download", || {
            let next = home.run(&["models", "pull", ID]);
            assert!(matches!(next.code, Some(0 | 4)), "{next:?}");
            next.code == Some(0)
        });
        assert_eq!(server.starts(), [0, 1000]);
        assert_downloaded(home, ID);
    }
}

#[test]
fn pull_does_not_block_a_session() {
    let server = Server::start(&[Answer::Hang(1000)]);
    let mut daemon = Daemon::start(&server.script(json!({
        "sessions": [{"steps": dictation(1, &[])}, mute()],
        "decodes": [{"text": "Ciao. Fine."}],
    })));
    let _pull = hanging_pull(&daemon.home, ID, 1000);
    promptly(|| {
        let listen = daemon.home.run(&["listen", "--stop-keyword", "fine"]);
        listen.assert(0, "Ciao.\n");
    });
    promptly(|| daemon.home.run(&["models", "list"]));
    daemon.assert_reusable();
    assert_eq!(part(&daemon.home, ID), Some(1000));
}

#[test]
fn shutdown_during_pull_is_prompt_and_resumable() {
    // Silent in the middle of the file, or before the first byte.
    for (answer, received) in [(Answer::Hang(1000), 1000), (Answer::Mute, 0)] {
        let server = Server::start(&[answer, Answer::Whole]);
        let daemon = server.daemon();
        let pull = hanging_pull(&daemon.home, ID, received);
        server.wait_requests(1);
        let home = promptly(|| {
            let (home, finished) = daemon.stop();
            assert_eq!(finished.code, Some(0), "{finished:?}");
            home
        });
        let pull = pull.finish();
        assert_eq!(pull.code, Some(70));
        assert!(pull.stderr.contains("shutting down"), "{pull:?}");
        assert!(!file(&home, ID).exists());
        assert_eq!(part(&home, ID), Some(received as u64));

        let script = server.script(json!({"sessions": [mute()]}));
        let daemon = Daemon::start_in(home, &script);
        let again = daemon.home.run(&["models", "pull", ID]);
        assert_eq!(again.code, Some(0), "{again:?}");
        assert_eq!(server.starts(), [0, received]);
        assert_downloaded(&daemon.home, ID);
    }
}

#[test]
fn rm_loaded_model_unloads_first() {
    let server = Server::start(&[Answer::Whole]);
    let daemon = Daemon::start(&server.script(json!({
        "sessions": [{"steps": dictation(1, &[])}],
        "decodes": [{"text": "fine"}],
    })));
    let home = &daemon.home;
    install(home, ID);
    let listen = home.run(&["listen", "--model", ID, "--stop-keyword", "fine"]);
    listen.assert(0, "");
    // Between the end of the session and the idle timer.
    assert_eq!(home.status().model, ModelState::Loaded);

    home.run(&["models", "rm", ID]).assert(0, "");
    assert!(!file(home, ID).exists());
    daemon.wait("unload", 1);
    assert_eq!(home.status().model, ModelState::Unloaded);
    let listen = home.run(&["listen", "--model", ID]);
    assert_failed(&listen, 6, "local-dict-ai models pull");
    assert_failed(&home.run(&["models", "rm", ID]), 6, "not downloaded");
}

#[test]
fn rm_during_session_is_busy() {
    let server = Server::start(&[Answer::Whole]);
    for loading in [true, false] {
        let mut daemon = Daemon::start(&server.script(json!({
            "sessions": [mute()],
            "loads": [if loading { json!({"after": "load"}) } else { json!({}) }],
        })));
        for id in [ID, OTHER_ID] {
            install(&daemon.home, id);
        }
        let home = &daemon.home;
        // The same file, however it is written.
        let path = home.path().join("models/../models");
        let path = path.join(find(ID).unwrap().file);
        for model in [ID, path.to_str().unwrap()] {
            let listen = home.listen(&["--model", model]);
            listen.event(if loading { "ready" } else { "model_ready" });
            assert_failed(&home.run(&["models", "rm", ID]), 4, "using this model");
            assert!(file(home, ID).exists());
            assert_eq!(home.run(&["cancel"]).code, Some(0));
            assert_eq!(listen.finish().code, Some(130));
        }
        assert_eq!(daemon.count("load "), 1);
        assert_eq!(daemon.count("unload"), 0);

        if loading {
            // Nobody waits for it any more, but the file is still being read.
            let mut rm = home.cli(&["models", "rm", ID]);
            let rm = Process::spawn(&mut rm);
            eventually("the removal", || {
                home.status().model == ModelState::Unloaded
            });
            assert!(file(home, ID).exists());
            daemon.open("load");
            rm.finish().assert(0, "");
        } else {
            home.run(&["models", "rm", ID]).assert(0, "");
        }
        assert!(!file(&daemon.home, ID).exists());
        assert!(file(&daemon.home, OTHER_ID).exists());
        daemon.wait("unload", 1);
    }
}

#[test]
fn unused_model_is_removed_during_a_session() {
    let server = Server::start(&[Answer::Whole]);
    let daemon = server.daemon();
    let home = &daemon.home;
    install(home, ID);
    let listen = home.listen(&[]);
    listen.event("model_ready");
    home.run(&["models", "rm", ID]).assert(0, "");
    assert!(!file(home, ID).exists());
    assert_eq!(daemon.count("unload"), 0);
    assert_eq!(home.run(&["cancel"]).code, Some(0));
}

#[test]
fn relative_model_path_resolved_by_cli() {
    let server = Server::start(&[Answer::Whole]);
    let daemon = Daemon::start(&server.script(json!({
        "sessions": [{"steps": dictation(1, &[])}],
        "decodes": [{"text": "fine"}],
    })));
    install(&daemon.home, ID);
    let file = file(&daemon.home, ID);
    let relative = Path::new("models").join(file.file_name().unwrap());
    let mut listen = daemon
        .home
        .cli(&["listen", "--stop-keyword=fine", "--model"]);
    listen.arg(&relative).current_dir(daemon.home.path());
    Process::spawn(&mut listen).finish().assert(0, "");
    let expected = format!("load {}", file.display());
    assert!(daemon.observed().contains(&expected));
}
