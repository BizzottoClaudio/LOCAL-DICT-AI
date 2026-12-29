//! `listen --cancel-on-stdin-eof`.

use std::fs::File;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};

use serde_json::json;

use crate::support::{Daemon, Finished, Pipes, Process, cli_program, dictation, mute, new_pipe};

const LISTEN: [&str; 4] = ["listen", "--format", "jsonl", "--cancel-on-stdin-eof"];

/// More than any pipe holds.
const MUCH: usize = 1_000_000;

fn one_segment() -> Daemon {
    Daemon::start(&json!({
        "sessions": [{"steps": dictation(1, &[])}, mute()],
        "decodes": [{"text": "parole"}],
    }))
}

#[track_caller]
fn assert_cancelled(finished: &Finished) {
    assert_eq!(
        (finished.code, &*finished.stderr),
        (Some(130), ""),
        "{finished:?}"
    );
}

#[test]
fn end_of_stdin_cancels_the_session() {
    let mut daemon = one_segment();
    let mut listen = Process::spawn(&mut daemon.home.cli(&LISTEN));
    listen.event("segment");
    // What it contains is read, and means nothing.
    let stdin = listen.stdin.as_mut().unwrap();
    stdin.write_all(&vec![b'\n'; MUCH]).unwrap();
    assert!(daemon.home.status().session.is_some());

    listen.stdin = None;
    let finished = listen.finish();
    assert_cancelled(&finished);
    let end = finished.events().pop().unwrap();
    assert_eq!(
        (&end["text"], &end["error_kind"]),
        (&json!(""), &json!("cancelled"))
    );
    daemon.assert_reusable();
}

#[test]
fn stdin_closed_from_the_start_cancels_at_once() {
    let mut daemon = Daemon::start(&json!({"sessions": [mute()]}));
    let file = daemon.home.path().join("input");
    std::fs::write(&file, vec![b'\n'; MUCH]).unwrap();
    let closed_pipe = new_pipe().0;
    for stdin in [
        Stdio::null(),
        File::open(file).unwrap().into(),
        closed_pipe.into(),
    ] {
        let pipes = Pipes::with_stdin(stdin);
        let listen = Process::spawn_with(&mut daemon.home.cli(&LISTEN), pipes);
        assert_cancelled(&listen.finish());
        daemon.assert_reusable();
    }
}

#[test]
fn open_stdin_does_not_hold_the_end_of_the_session() {
    let mut daemon = one_segment();
    let arguments = [&LISTEN[..], &["--stop-keyword=parole"]].concat();
    let listen = Process::spawn(&mut daemon.home.cli(&arguments));
    // Its stdin stays open until it has ended.
    assert_eq!(listen.finish().code, Some(0));
    daemon.assert_reusable();
}

#[test]
fn stdin_is_not_read_without_the_option() {
    let mut daemon = Daemon::start(&json!({"sessions": [mute()]}));
    let (mut stdin, mut input) = new_pipe();
    input.write_all(b"untouched").unwrap();
    drop(input);
    let pipes = Pipes::with_stdin(stdin.try_clone().unwrap());
    let listen = Process::spawn_with(&mut daemon.home.cli(&LISTEN[..3]), pipes);
    listen.event("ready");
    daemon.home.run(&["stop"]).assert(0, "");
    assert_eq!(listen.finish().code, Some(1));
    let mut left = String::new();
    stdin.read_to_string(&mut left).unwrap();
    assert_eq!(left, "untouched");
    daemon.assert_reusable();
}

const CALLER: &str = "LOCAL_DICT_AI_TEST_CALLER";

/// Not a test: the application of the next one, which starts `local-dict-ai`
/// and waits for it. Does nothing otherwise.
#[test]
fn caller() {
    let Some(program) = std::env::var_os(CALLER) else {
        return;
    };
    let mut listen = Command::new(PathBuf::from(program))
        .args(LISTEN)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    // `wait` would close it.
    let _stdin = listen.stdin.take();
    listen.wait().unwrap();
}

#[test]
fn killed_caller_cancels_the_session() {
    let mut daemon = one_segment();
    let mut caller = daemon.home.command(&std::env::current_exe().unwrap());
    caller.args(["--exact", "stdin::caller", "--nocapture"]);
    caller.env(CALLER, cli_program());
    let mut caller = Process::spawn(&mut caller);
    caller.stdout.wait_for(|bytes, _| {
        String::from_utf8_lossy(bytes)
            .contains("parole")
            .then_some(())
    });
    caller.kill();
    // The output is the one of `local-dict-ai` too: it ends when both have
    // ended.
    let output = String::from_utf8(caller.stdout.all()).unwrap();
    assert!(output.contains("\"error_kind\":\"cancelled\""), "{output}");
    daemon.assert_reusable();
}

#[cfg(windows)]
mod console {
    use std::os::windows::process::CommandExt;

    use super::*;
    use crate::sessions::{in_its_own_console, interrupt};

    /// `local-dict-ai`, reading from the invisible console of its own that it
    /// shares with a shell.
    fn listen(daemon: &Daemon) -> Process {
        let program = cli_program();
        let mut shell = daemon.home.command("cmd".as_ref());
        shell.raw_arg(format!(
            "/d /s /c \"\"{}\" {} < CONIN$\"",
            program.display(),
            LISTEN.join(" ")
        ));
        in_its_own_console(&mut shell);
        let listen = Process::spawn(&mut shell);
        listen.event("ready");
        listen
    }

    #[test]
    fn console_does_not_hold_the_end_of_the_session() {
        let mut daemon = one_segment();
        let listen = listen(&daemon);
        listen.event("segment");
        daemon.home.run(&["stop"]).assert(0, "");
        assert_eq!(listen.finish().code, Some(0));
        daemon.assert_reusable();
    }

    #[test]
    fn ctrl_z_in_the_console_cancels_the_session() {
        let mut daemon = one_segment();
        let listen = listen(&daemon);
        interrupt("Ctrl+Z", listen.id());
        assert_cancelled(&listen.finish());
        daemon.assert_reusable();
    }
}
