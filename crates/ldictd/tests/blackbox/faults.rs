//! Fault injection: one test for each row of the table in `TEST-PLAN.md`.

use serde_json::{Value, json};

use crate::support::{Daemon, Process, dictation, mute, promptly};

/// Speech that ends with a fault, then the same speech without it.
fn broken_capture(fault: &str) -> Daemon {
    Daemon::start(&json!({
        "sessions": [
            // The second segment is still open when the capture breaks.
            {"steps": dictation(1, &[json!({"speech": 500}), json!({"fail": fault})])},
            {"steps": dictation(1, &[])},
            mute(),
        ],
        "decodes": [{"text": "Uno."}, {"text": "Due"}, {"text": "fine"}, {"text": ""}],
    }))
}

fn assert_partial_text_and_exit_8(fault: &str, explanation: &str) {
    let mut daemon = broken_capture(fault);
    let finished = daemon.home.run(&["listen"]);
    finished.assert(8, "Uno. Due\n");
    assert!(finished.stderr.contains(explanation), "{finished:?}");
    daemon.wait("closed", 1);

    let next = daemon.home.run(&["listen", "--stop-keyword", "fine"]);
    next.assert(0, "");
    daemon.assert_reusable();
}

#[test]
fn device_lost_during_a_session_exits_8_with_partial_text() {
    assert_partial_text_and_exit_8("device_lost", "disconnected");
}

#[test]
fn stalled_source_ends_the_session() {
    assert_partial_text_and_exit_8("stalled", "stopped delivering");
}

#[test]
fn permission_denied_exits_5() {
    for error in ["denied", "unavailable"] {
        let mut daemon = Daemon::start(&json!({
            "sessions": [{"open_error": error}, mute()],
        }));
        let finished = daemon.home.run(&["listen", "--format", "jsonl"]);
        assert_eq!(finished.code, Some(5));
        // A refused session has an end too, and no `ready`.
        let events = finished.events();
        assert!(events.iter().all(|event| event["event"] != "ready"));
        assert_eq!(events.last().unwrap()["stop_reason"], "error");
        assert_eq!(daemon.count("opened"), 0);
        daemon.assert_reusable();
    }
}

#[test]
fn hung_decode_does_not_hold_cancel() {
    let mut daemon = Daemon::start(&json!({
        "sessions": [{"steps": dictation(2, &[])}, {"steps": dictation(1, &[])}, mute()],
        // The second segment of the first session is never decoded.
        "decodes": [{"text": "vecchio", "after": "never"}, {"text": "Nuovo. Fine."}],
    }));
    let hung = daemon.home.listen(&[]);
    daemon.wait("decode", 1);
    promptly(|| {
        daemon.home.run(&["cancel"]).assert(0, "");
        assert_eq!(hung.finish().code, Some(130));
        daemon.wait("closed", 1);
    });

    let next = daemon.home.run(&["listen", "--stop-keyword", "fine"]);
    next.assert(0, "Nuovo.\n");
    daemon.assert_reusable();
}

#[test]
fn hung_load_does_not_hold_cancel() {
    let mut daemon = Daemon::start(&json!({
        "sessions": [{"steps": dictation(1, &[])}, {"steps": dictation(1, &[])}, mute()],
        "loads": [{"after": "load"}],
        "decodes": [{"text": "Nuovo. Fine."}],
    }));
    let hung = daemon.home.listen(&[]);
    hung.event("ready");
    promptly(|| {
        daemon.home.run(&["cancel"]).assert(0, "");
        assert_eq!(hung.finish().code, Some(130));
        daemon.wait("closed", 1);
    });

    let mut next = daemon.home.cli(&["listen", "--stop-keyword", "fine"]);
    let next = Process::spawn(&mut next);
    daemon.wait("opened", 2);
    daemon.open("load");
    next.finish().assert(0, "Nuovo.\n");
    assert_eq!(daemon.count("load "), 1);
    daemon.assert_reusable();
}

#[test]
fn engine_error_or_panic_keeps_the_previous_segments() {
    for failure in ["fail", "panic"] {
        let mut daemon = Daemon::start(&json!({
            "sessions": [{"steps": dictation(3, &[])}, {"steps": dictation(1, &[])}, mute()],
            "decodes": [
                {"text": "Uno."},
                {"text": "Due."},
                {failure: "scripted failure"},
                {"text": "Ancora. Fine."},
            ],
        }));
        let finished = daemon.home.run(&["listen", "--format", "jsonl"]);
        assert_eq!(finished.code, Some(70));
        let events = finished.events();
        let segments: Vec<_> = events.iter().filter(|e| e["event"] == "segment").collect();
        assert_eq!(segments.len(), 2, "{events:?}");
        let end = events.last().unwrap();
        assert_eq!(
            (&end["text"], &end["error_kind"]),
            (&json!("Uno. Due."), &json!("engine"))
        );
        daemon.wait("closed", 1);

        // The broken model is replaced.
        let next = daemon.home.run(&["listen", "--stop-keyword", "fine"]);
        next.assert(0, "Ancora.\n");
        daemon.wait("load ", 2);
        assert_eq!((daemon.count("unload"), daemon.count("load ")), (1, 2));
        daemon.assert_reusable();
    }
}

#[test]
fn failed_load_exits_6() {
    let mut daemon = Daemon::start(&json!({
        "sessions": [{"steps": dictation(1, &[])}, {"steps": dictation(1, &[])}, mute()],
        "loads": [{"fail": "scripted failure", "after": "load"}],
        "decodes": [{"text": "Ancora. Fine."}],
    }));
    let listen = Process::spawn(&mut daemon.home.cli(&["listen"]));
    // A session that ends before the microphone is opened never opens it, and
    // would leave its part of the script to the next one.
    daemon.wait("opened", 1);
    daemon.open("load");
    let finished = listen.finish();
    finished.assert(6, "");
    assert!(finished.stderr.contains("scripted failure"), "{finished:?}");

    let next = daemon.home.run(&["listen", "--stop-keyword", "fine"]);
    next.assert(0, "Ancora.\n");
    daemon.assert_reusable();
}

/// A daemon with a session in each of the states of the plan, and its client.
fn in_every_state() -> impl Iterator<Item = (&'static str, Daemon, Process)> {
    ["loading", "listening", "decoding", "draining"]
        .into_iter()
        .map(|state| {
            let hold = |here: bool| {
                if here {
                    json!({"after": "never"})
                } else {
                    json!({})
                }
            };
            let mut second: Value = hold(state != "listening");
            second["text"] = "Due.".into();
            let daemon = Daemon::start(&json!({
                "sessions": [{"steps": dictation(if state == "listening" { 1 } else { 2 }, &[])}, mute()],
                "loads": [hold(state == "loading")],
                "decodes": [{"text": "Uno."}, second],
            }));
            let client = daemon.home.listen(&[]);
            client.event("ready");
            if state != "loading" {
                client.event("segment");
            }
            if matches!(state, "decoding" | "draining") {
                daemon.wait("decode", 2);
            }
            if state == "draining" {
                daemon.home.run(&["stop"]).assert(0, "");
                daemon.wait("closed", 1);
            }
            assert!(daemon.home.status().session.is_some(), "{state}");
            (state, daemon, client)
        })
}

#[test]
fn killed_daemon_makes_the_cli_exit_70_with_the_text_received() {
    for (state, mut daemon, client) in in_every_state() {
        daemon.process.kill();
        let finished = promptly(|| client.finish());
        assert_eq!(finished.code, Some(70), "{state}");
        let end = finished.events().pop().unwrap();
        let text = if state == "loading" { "" } else { "Uno." };
        assert_eq!(end["text"], text, "{state}");
        assert_eq!(end["error_kind"], "internal", "{state}");

        let mut next = daemon.replace(&json!({"sessions": [mute()]}));
        next.assert_reusable();
    }
}

#[test]
fn killed_cli_closes_the_microphone_within_a_second() {
    for (state, mut daemon, mut client) in in_every_state() {
        client.kill();
        promptly(|| {
            daemon.wait("closed", 1);
            daemon.home.wait_idle();
        });
        assert_eq!(daemon.count("opened"), 1, "{state}");
        // With the load still held, the next session has to do without.
        daemon.assert_reusable();
    }
}
