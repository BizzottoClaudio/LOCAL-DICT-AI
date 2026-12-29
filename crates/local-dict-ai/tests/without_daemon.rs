//! `local-dict-ai` with no daemon, or with one that misbehaves.

use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Output};
use std::thread;

use ldict_ipc::{NativeTransport, Transport};
use ldict_proto::codec::encode;
use ldict_proto::{CloseReason, ListenEvent, Reply};
use serde_json::Value;

fn client(home: &Path, arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_local-dict-ai"))
        .env("LOCAL_DICT_AI_HOME", home)
        .args(arguments)
        .output()
        .unwrap()
}

fn assert_output(output: &Output, code: i32, stdout: &str) {
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), stdout);
}

/// Runs `local-dict-ai` against a daemon that answers every request with these
/// bytes and closes.
fn answered_with(answer: Vec<u8>, arguments: &[&str]) -> Output {
    let home = tempfile::tempdir().unwrap();
    let mut listener = NativeTransport::new(home.path()).bind().unwrap();
    let daemon = thread::spawn(move || {
        let mut connection = listener.accept().unwrap();
        let mut buffer = [0; 4096];
        assert_ne!(connection.reader.read(&mut buffer).unwrap(), 0);
        connection.writer.write_all(&answer).unwrap();
    });
    let output = client(home.path(), arguments);
    daemon.join().unwrap();
    output
}

fn segment(text: &str) -> Vec<u8> {
    encode(&Reply::Event(ListenEvent::Segment {
        text: text.into(),
        close_reason: CloseReason::Silence,
        gap_ms: 0,
    }))
}

#[test]
fn paths_are_printed_even_if_nothing_is_there() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path().join("è vuota");
    for (command, file) in [("config", "config.toml"), ("logs", "logs/daemon.log")] {
        let path: std::path::PathBuf = home.join(file).components().collect();
        let output = client(&home, &[command, "path"]);
        assert_output(&output, 0, &format!("{}\n", path.display()));
        assert_output(&client(&home, &[command]), 2, "");
    }
    assert!(!home.exists());
}

#[test]
fn usage_errors_exit_2_with_nothing_on_stdout() {
    let home = tempfile::tempdir().unwrap();
    for arguments in [
        &[][..],
        &["dictate"],
        &["listen", "--timeout", "soon"],
        &["listen", "--device"],
        &["devices"],
        &["devices", "list", "--format", "jsonl"],
        &["stop", "--session"],
        &["status", "--format", "jsonl"],
        &["models"],
        &["models", "pull"],
        &["models", "rm", "a", "b"],
        &["service"],
        &["service", "status"],
        &["doctor", "--format", "jsonl"],
        &["doctor", "--no-start"],
        &["update", "now"],
        &["update", "--format", "jsonl"],
    ] {
        let output = client(home.path(), arguments);
        assert_output(&output, 2, "");
        assert!(!output.stderr.is_empty());
    }
    for command in ["status", "doctor"] {
        let output = client(Path::new("relative"), &[command]);
        assert_output(&output, 2, "");
    }
}

#[test]
fn missing_daemon_exits_3() {
    let home = tempfile::tempdir().unwrap();
    for arguments in [
        &["listen", "--no-start"][..],
        &["stop"],
        &["cancel"],
        &["status"],
        &["devices", "list", "--no-start"],
        &["models", "list", "--no-start"],
        &["models", "pull", "whisper-small", "--no-start"],
        &["models", "rm", "whisper-small", "--no-start"],
        &["models", "default", "whisper-small", "--no-start"],
    ] {
        let output = client(home.path(), arguments);
        assert_output(&output, 3, "");
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert_eq!(stderr, "local-dict-ai: the daemon is not running\n");
    }

    let output = client(home.path(), &["listen", "--no-start", "--format", "jsonl"]);
    assert_eq!(output.status.code(), Some(3));
    let end: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(end["event"], "end");
    assert_eq!(end["error_kind"], "daemon_unreachable");
}

#[test]
fn protocol_version_mismatch_exit_3() {
    for arguments in [&["listen"][..], &["status"], &["stop"]] {
        let newer = b"{\"v\":999,\"body\":{\"unknown\":true}}\n".to_vec();
        let output = answered_with(newer, arguments);
        assert_output(&output, 3, "");
        assert!(String::from_utf8(output.stderr).unwrap().contains("999"));
    }
}

#[test]
fn daemon_that_dies_exits_70_with_the_text_received() {
    let answer = [segment("Uno,"), segment("due.")].concat();
    let output = answered_with(answer.clone(), &["listen"]);
    assert_output(&output, 70, "Uno, due.\n");

    // In the middle of a message, or in a state of confusion.
    let truncated = [&answer[..], b"{\"v\":1,\"bo"].concat();
    assert_output(&answered_with(truncated, &["listen"]), 70, "Uno, due.\n");
    let confused = [&answer[..], b"?\n"].concat();
    assert_output(&answered_with(confused, &["listen"]), 70, "Uno, due.\n");
    let unexpected = [&answer[..], &encode(&Reply::Done)].concat();
    assert_output(&answered_with(unexpected, &["listen"]), 70, "Uno, due.\n");

    assert_output(&answered_with(Vec::new(), &["status"]), 70, "");
}

/// Before anything else: these commands must not reach the daemon that may be
/// installed on this computer.
#[test]
#[cfg(target_os = "macos")]
fn installed_daemon_is_not_used_with_the_home_variable() {
    let home = tempfile::tempdir().unwrap();
    for (code, arguments) in [
        (2, &["service", "install"][..]),
        (2, &["service", "uninstall"]),
        (2, &["service", "start"]),
        (2, &["service", "stop"]),
        (2, &["service", "restart"]),
        (3, &["listen"]),
        (3, &["devices", "list"]),
        (3, &["models", "list"]),
    ] {
        let output = client(home.path(), arguments);
        assert_output(&output, code, "");
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(stderr.contains("LOCAL_DICT_AI_HOME is set"), "{stderr}");
    }
    assert_eq!(home.path().read_dir().unwrap().count(), 0);
}

/// As when the id of a daemon has been given to another process.
#[test]
#[cfg(windows)]
fn stop_does_not_touch_a_process_that_is_not_the_daemon() {
    for command in ["stop", "restart"] {
        let home = tempfile::tempdir().unwrap();
        // The process that listens is this one.
        let _listener = NativeTransport::new(home.path()).bind().unwrap();
        let output = client(home.path(), &["service", command]);
        assert_output(&output, 70, "");
        let stderr = String::from_utf8(output.stderr).unwrap();
        let id = std::process::id();
        assert!(stderr.contains(&format!("process {id} is not")), "{stderr}");
    }
}
