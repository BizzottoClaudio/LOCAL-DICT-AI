//! What the CLI prints, byte by byte.

use std::process::Command;

use serde_json::json;

use crate::support::{Daemon, Process, dictation, eventually, mute};

const TEXT: &str = "perché è già più così, città 😀";

fn daemon(texts: &[&str]) -> Daemon {
    let decodes: Vec<_> = texts.iter().map(|text| json!({"text": text})).collect();
    Daemon::start(&json!({
        "sessions": [{"steps": dictation(texts.len(), &[])}],
        "decodes": decodes,
    }))
}

/// Runs `listen` as prepared by `wrap`, and compares stdout and stderr.
fn assert_utf8(wrap: impl Fn(&mut Command) -> Command) {
    for format in ["text", "jsonl"] {
        // The error is caused by a keyword that stderr has to quote.
        let daemon = daemon(&[TEXT, "Così è."]);
        let arguments = ["listen", "--format", format, "--stop-keyword", "così è"];
        let finished = Process::spawn(&mut wrap(&mut daemon.home.cli(&arguments))).finish();
        assert_eq!(finished.code, Some(0), "{finished:?}");
        if format == "text" {
            assert_eq!(finished.stdout.as_bytes(), format!("{TEXT}\n").as_bytes());
        } else {
            assert!(finished.stdout.starts_with('{'));
            assert!(finished.stdout.contains(&format!("\"{TEXT}\"")));
            let end = finished.events().pop().unwrap();
            assert_eq!(
                (&end["text"], &end["keyword"]),
                (&json!(TEXT), &json!("così è"))
            );
        }

        let arguments = ["listen", "--format", format, "--stop-keyword", "«…»"];
        let finished = Process::spawn(&mut wrap(&mut daemon.home.cli(&arguments))).finish();
        assert_eq!(finished.code, Some(2));
        assert!(finished.stderr.starts_with("ldict: "), "{finished:?}");
        assert!(finished.stderr.contains("«…»"), "{finished:?}");
    }
}

/// The command itself.
fn as_is(command: &mut Command) -> Command {
    let mut same = Command::new(command.get_program());
    same.args(command.get_args());
    for (name, value) in command.get_envs() {
        match value {
            Some(value) => same.env(name, value),
            None => same.env_remove(name),
        };
    }
    same
}

/// Everywhere but on Windows there is nothing that could get in the way.
/// Together with `accented_keyword_argument_roundtrip_on_windows`, because the
/// keyword is accented.
#[test]
fn text_stdout_to_pipe_is_utf8() {
    assert_utf8(as_is);
}

#[cfg(windows)]
mod windows {
    use std::os::windows::process::CommandExt;

    use super::*;

    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    /// The command in a console of its own, invisible, with this code page.
    fn under_code_page(command: &mut Command, page: u32) -> Command {
        let quoted: Vec<String> = std::iter::once(command.get_program())
            .chain(command.get_args())
            .map(|argument| format!("\"{}\"", argument.to_str().unwrap()))
            .collect();
        let mut shell = as_is(command);
        let environment: Vec<_> = shell
            .get_envs()
            .map(|(name, value)| (name.to_owned(), value.map(ToOwned::to_owned)))
            .collect();
        shell = Command::new("cmd");
        for (name, value) in environment {
            match value {
                Some(value) => shell.env(name, value),
                None => shell.env_remove(name),
            };
        }
        shell.raw_arg(format!(
            "/d /s /c \"chcp {page} >nul & {}\"",
            quoted.join(" ")
        ));
        shell.creation_flags(CREATE_NO_WINDOW);
        shell
    }

    #[test]
    fn text_stdout_to_pipe_is_utf8_under_cp850_cp1252_and_no_console() {
        assert_utf8(|command| under_code_page(command, 850));
        assert_utf8(|command| under_code_page(command, 1252));
        assert_utf8(|command| {
            let mut command = as_is(command);
            command.creation_flags(DETACHED_PROCESS);
            command
        });
    }

    #[test]
    fn accented_keyword_argument_roundtrip_on_windows() {
        let daemon = daemon(&["Va bene. Così è."]);
        let arguments = ["listen", "--stop-keyword", "così è"];
        daemon.home.run(&arguments).assert(0, "Va bene.\n");
    }
}

#[test]
fn keyword_only_utterance_exits_0_with_empty_text() {
    let daemon = daemon(&["Fine dettatura."]);
    let arguments = ["listen", "--stop-keyword", "fine dettatura"];
    let finished = daemon.home.run(&arguments);
    finished.assert(0, "");
    assert_eq!(finished.stderr, "");
}

#[test]
fn keep_keyword_leaves_it_in_the_text() {
    let daemon = daemon(&["Ciao. Fine dettatura."]);
    let arguments = ["listen", "--keep-keyword", "--stop-keyword=fine dettatura"];
    daemon
        .home
        .run(&arguments)
        .assert(0, "Ciao. Fine dettatura.\n");
}

#[test]
fn jsonl_segments_concat_equals_end_text() {
    let daemon = daemon(&["Uno,", "", "due", "tre. Fine."]);
    let finished = daemon.home.listen(&["--stop-keyword=fine"]).finish();
    assert_eq!(finished.code, Some(0));
    let events = finished.events();
    let segments: Vec<_> = events
        .iter()
        .filter(|event| event["event"] == "segment")
        .map(|event| event["text"].as_str().unwrap())
        .collect();
    assert_eq!(segments, ["Uno,", "due", "tre."]);
    let end = events.last().unwrap();
    assert_eq!(end["text"], segments.join(" "));
    assert_eq!(
        events
            .iter()
            .filter(|event| event["event"] == "end")
            .count(),
        1
    );
}

#[test]
fn jsonl_lines_come_out_at_once() {
    let mut daemon = Daemon::start(&json!({
        "sessions": [{"steps": dictation(1, &[
            json!({"wait": "more"}), json!({"speech": 1000}), json!({"silence": 700}),
        ])}],
        "decodes": [{"text": "Uno."}, {"text": "Fine."}],
    }));
    let listen = daemon.home.listen(&["--stop-keyword=fine"]);
    // It arrives although the session is waiting for the test.
    let segment = listen.event("segment");
    assert_eq!(
        segment,
        json!({"event": "segment", "text": "Uno.", "close_reason": "silence", "gap_ms": 0})
    );
    daemon.open("more");
    assert_eq!(listen.finish().code, Some(0));
}

#[test]
fn status_reports_the_session() {
    let mut daemon = Daemon::start(&json!({"sessions": [mute()]}));
    let status = |daemon: &Daemon| daemon.home.run(&["status", "--format", "json"]);
    status(&daemon).assert(
        0,
        "{\"session\":null,\"model\":\"unloaded\",\"model_device\":null}\n",
    );
    let text = daemon.home.run(&["status"]);
    text.assert(0, "session: none\nmodel: not loaded\n");

    let listen = daemon.home.listen(&["--session-id", "a1"]);
    listen.event("ready");
    listen.event("model_ready");
    daemon.advance(std::time::Duration::from_millis(61_500));
    // The clock moves on another thread than the one that answers.
    eventually("the clock", || {
        daemon.home.status().session.unwrap().age_ms > 0
    });
    let pid = listen.id();
    status(&daemon).assert(
        0,
        &format!(
            "{{\"session\":{{\"id\":\"a1\",\"client_pid\":{pid},\"age_ms\":61500}},\
             \"model\":\"loaded\",\"model_device\":\"CPU\"}}\n"
        ),
    );
    let text = format!("session: a1, process {pid}, 61 s\nmodel: loaded on CPU\n");
    daemon.home.run(&["status"]).assert(0, &text);
}
