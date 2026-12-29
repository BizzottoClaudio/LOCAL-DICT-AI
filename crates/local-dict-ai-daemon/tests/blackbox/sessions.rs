//! Sessions and concurrency.

use std::io::Read;
use std::sync::Barrier;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

use ldict_proto::{ListenRequest, ModelState, Reply, Request, SessionId};
use serde_json::json;

use crate::support::{Daemon, Finished, Home, MODEL, Pipes, Process, dictation, eventually, mute};

const CLIENTS: usize = 8;
const ITERATIONS: usize = 200;

/// Starts all the clients together and hands each to `play`, on its thread.
fn race<T: Send>(daemon: &Daemon, play: impl Fn(Process) -> T + Sync) -> Vec<T> {
    let barrier = Barrier::new(CLIENTS);
    thread::scope(|scope| {
        let clients: Vec<_> = (0..CLIENTS)
            .map(|_| {
                scope.spawn(|| {
                    let mut command = daemon.home.cli(&["listen", "--format", "jsonl"]);
                    let pipes = Pipes::new();
                    barrier.wait();
                    play(Process::spawn_with(&mut command, pipes))
                })
            })
            .collect();
        clients.into_iter().map(|c| c.join().unwrap()).collect()
    })
}

fn is_ready(finished: &Finished) -> bool {
    finished.events().iter().any(|e| e["event"] == "ready")
}

/// In every iteration one client gets the session and holds it until all the
/// others have been refused.
fn exactly_one_wins(daemon: &Daemon) {
    for iteration in 1..=ITERATIONS {
        let refused = AtomicUsize::new(0);
        let finished = race(daemon, |client| {
            // The first line tells the winner from the others.
            client
                .stdout
                .wait_for(|bytes, _| bytes.contains(&b'\n').then_some(()));
            if client.stdout.contains("\"busy\"") {
                let finished = client.finish();
                refused.fetch_add(1, Ordering::SeqCst);
                return finished;
            }
            client.event("ready");
            eventually("the other clients", || {
                refused.load(Ordering::SeqCst) == CLIENTS - 1
            });
            let cancel = Request::Cancel { session_id: None };
            assert_eq!(daemon.home.ask(&cancel), Reply::Done);
            client.finish()
        });

        assert_eq!(finished.iter().filter(|f| is_ready(f)).count(), 1);
        let mut codes: Vec<_> = finished.iter().map(|f| f.code.unwrap()).collect();
        codes.sort_unstable();
        assert_eq!(codes, [4, 4, 4, 4, 4, 4, 4, 130], "{finished:?}");
        daemon.wait("opened", iteration);
        assert_eq!(daemon.count("opened"), iteration);
    }
}

#[test]
fn n_simultaneous_listens_exactly_one_ready_rest_busy() {
    let mut daemon = Daemon::start(&json!({"sessions": [mute()]}));
    exactly_one_wins(&daemon);
    daemon.assert_reusable();
}

#[test]
fn n_simultaneous_listens_exactly_one_ready_rest_busy_with_load_held() {
    let mut daemon = Daemon::start(&json!({
        "sessions": [mute()],
        "loads": [{"after": "load"}],
    }));
    // The same load serves all the sessions: it never completes.
    exactly_one_wins(&daemon);
    assert_eq!(daemon.home.status().model, ModelState::Loading);
    daemon.wait("load ", 1);
    assert_eq!(daemon.count("load "), 1);
    daemon.open("load");
    daemon.assert_reusable();
}

#[test]
fn n_simultaneous_listens_exactly_one_ready_rest_busy_and_winner_disconnects() {
    let mut daemon = Daemon::start(&json!({"sessions": [mute()]}));
    let mut sessions = 0;
    for _ in 0..ITERATIONS {
        let won = race(&daemon, |mut client| {
            client.stdout.wait_for(|bytes, _| {
                let text = String::from_utf8_lossy(bytes);
                (text.contains("\"ready\"") || text.contains("\"end\"")).then_some(())
            });
            if client.stdout.contains("\"ready\"") {
                client.kill();
                return true;
            }
            assert_eq!(client.finish().code, Some(4));
            false
        });
        // Whoever comes after the disconnection of the winner can win too.
        let won = won.into_iter().filter(|won| *won).count();
        assert!(won >= 1);
        sessions += won;
    }
    daemon.home.wait_idle();
    daemon.wait("opened", sessions);
    assert_eq!(daemon.count("opened"), sessions);
    daemon.assert_reusable();
}

#[test]
fn stop_with_stale_session_id_is_rejected() {
    let mut daemon = Daemon::start(&json!({
        "sessions": [{"steps": dictation(1, &[])}, {"steps": dictation(1, &[])}, mute()],
        "decodes": [{"text": "prima"}, {"text": "seconda"}],
    }));
    for (id, text) in [("a", "prima\n"), ("b", "seconda\n")] {
        let mut listen = daemon.home.cli(&["listen", "--session-id", id]);
        let listen = Process::spawn(&mut listen);
        daemon.wait("decode", if id == "a" { 1 } else { 2 });
        if id == "b" {
            for command in ["stop", "cancel"] {
                let late = daemon.home.run(&[command, "--session", "a"]);
                late.assert(9, "");
            }
            assert_eq!(daemon.home.status().session.unwrap().id.0, "b");
        }
        daemon.home.run(&["stop", "--session", id]).assert(0, "");
        listen.finish().assert(0, text);
    }
    daemon.assert_reusable();
}

#[test]
fn stop_in_the_middle_of_a_sentence_returns_it() {
    let mut daemon = Daemon::start(&json!({
        "sessions": [{"steps": [{"speech": 1000}]}, mute()],
        "decodes": [{"text": "parole in corso"}],
    }));
    let listen = daemon.home.listen(&[]);
    // The first block of audio is already speech.
    listen.event("ready");
    daemon.home.run(&["stop"]).assert(0, "");
    let finished = listen.finish();
    assert_eq!(finished.code, Some(0), "{finished:?}");
    let end = finished.events().pop().unwrap();
    assert_eq!(
        (&end["text"], &end["stop_reason"]),
        (&json!("parole in corso"), &json!("stop"))
    );
    daemon.assert_reusable();
}

#[test]
fn stop_without_session_exits_9() {
    let daemon = Daemon::start(&json!({"sessions": [mute()]}));
    for arguments in [["stop"], ["cancel"]] {
        let finished = daemon.home.run(&arguments);
        finished.assert(9, "");
        assert!(!finished.stderr.is_empty());
    }
}

#[test]
fn cancel_by_session_id_frees_orphan_session() {
    let mut daemon = Daemon::start(&json!({"sessions": [mute()]}));
    // A caller that has forgotten about its session, but is still connected.
    let orphan = daemon.home.listen(&["--session-id", "orphan"]);
    orphan.event("ready");
    let busy = daemon.home.run(&["listen"]);
    busy.assert(4, "");

    let cancel = ["cancel", "--session", "orphan"];
    daemon.home.run(&cancel).assert(0, "");
    let orphan = orphan.finish();
    assert_eq!(orphan.code, Some(130));
    let end = orphan.events().pop().unwrap();
    assert_eq!(
        (&end["text"], &end["error_kind"]),
        (&json!(""), &json!("cancelled"))
    );
    daemon.assert_reusable();
}

#[test]
fn ready_emitted_on_first_chunk_not_on_model_load() {
    let mut daemon = Daemon::start(&json!({
        "sessions": [mute()],
        "loads": [{"after": "load"}],
    }));
    let listen = daemon.home.listen(&["--session-id", "a1"]);
    let ready = listen.event("ready");
    assert_eq!(ready["session_id"], "a1");
    assert_eq!(ready["device"]["name"], "Scripted microphone");
    assert_eq!(daemon.home.status().model, ModelState::Loading);

    daemon.open("load");
    listen.event("model_ready");
    daemon.home.run(&["cancel"]).assert(0, "");
    let events = listen.finish().events();
    let names: Vec<_> = events
        .iter()
        .map(|e| e["event"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["ready", "model_ready", "end"]);
}

#[test]
fn speech_during_model_load_is_transcribed() {
    let mut daemon = Daemon::start(&json!({
        "sessions": [{"steps": dictation(2, &[])}],
        "loads": [{"after": "load"}],
        "decodes": [{"text": "Detto subito."}, {"text": "Fine dettatura."}],
    }));
    let listen = daemon.home.listen(&["--stop-keyword", "fine dettatura"]);
    listen.event("ready");
    assert_eq!(daemon.count("decode"), 0);
    daemon.open("load");
    let finished = listen.finish();
    assert_eq!(finished.code, Some(0));
    assert_eq!(finished.events().pop().unwrap()["text"], "Detto subito.");
    // From the first sample: 1 s of speech and 600 ms of silence.
    daemon.wait("decode it 25600", 1);
}

#[test]
fn slow_first_chunk_delays_ready() {
    let mut daemon = Daemon::start(&json!({
        "sessions": [{"steps": [{"wait": "audio"}, {"silence": 100}]}],
    }));
    let listen = daemon.home.listen(&[]);
    listen.event("model_ready");
    daemon.wait("opened", 1);
    // The daemon has nothing left to do, and still no `ready`.
    assert!(daemon.home.status().session.is_some());
    assert!(!listen.stdout.contains("\"ready\""));
    daemon.open("audio");
    listen.event("ready");
}

#[test]
fn slow_microphone_opening_blocks_nothing_else() {
    let mut daemon = Daemon::start(&json!({
        "sessions": [{"open_after": "microphone"}, mute()],
    }));
    let listen = daemon.home.listen(&[]);
    listen.event("model_ready");
    daemon.home.run(&["cancel"]).assert(0, "");
    assert_eq!(listen.finish().code, Some(130));

    // The next session waits for the microphone, not in vain.
    let next = daemon.home.listen(&[]);
    next.event("model_ready");
    assert!(!next.stdout.contains("\"ready\""));
    daemon.open("microphone");
    next.event("ready");
    daemon.home.run(&["stop"]).assert(0, "");
    assert_eq!(next.finish().code, Some(1));
    daemon.assert_reusable();
}

#[test]
fn permission_not_determined_exits_5_without_opening() {
    let mut daemon = Daemon::start(&json!({
        "sessions": [{"open_error": "not_determined"}, mute()],
    }));
    let finished = daemon.home.run(&["listen"]);
    finished.assert(5, "");
    assert!(
        finished.stderr.contains("local-dict-ai doctor"),
        "{finished:?}"
    );
    assert_eq!(daemon.count("opened"), 0);
    daemon.assert_reusable();
}

/// More than any pipe or socket holds, less than the longest message.
fn endless() -> String {
    "parole ".repeat(100_000)
}

#[test]
fn blocked_client_is_cancelled_after_write_timeout_and_audio_keeps_flowing() {
    let mut daemon = Daemon::start(&json!({
        "write_timeout_ms": 1500,
        "sessions": [{"steps": dictation(3, &[])}, mute()],
        "decodes": [{"text": endless()}, {"text": "due"}, {"text": "tre"}],
    }));
    let request = Request::Listen(ListenRequest {
        session_id: SessionId("blocked".into()),
        client_pid: 1,
        stop_keywords: Vec::new(),
        keep_keyword: false,
        device: None,
        model: None,
        language: None,
        vocabulary: Vec::new(),
        max_duration_ms: None,
        no_speech_timeout_ms: None,
        silence_timeout_ms: None,
    });
    let blocked = daemon.home.send(&request);
    // The write of the first segment is stuck, everything else goes on.
    daemon.wait("decode", 3);
    assert_eq!(daemon.home.status().session.unwrap().id.0, "blocked");
    assert_eq!(daemon.count("closed"), 0);

    daemon.wait("closed", 1);
    daemon.assert_reusable();
    drop(blocked);
}

#[test]
fn cli_with_a_blocked_stdout_is_cancelled_after_write_timeout() {
    let mut daemon = Daemon::start(&json!({
        "write_timeout_ms": 300,
        "sessions": [{"steps": dictation(2, &[])}, mute()],
        "decodes": [{"text": endless()}, {"text": endless()}],
    }));
    let mut listen = daemon.home.cli(&["listen", "--format", "jsonl"]);
    let (listen, mut stdout) = Process::spawn_unread(&mut listen);
    daemon.wait("closed", 1);
    daemon.assert_reusable();

    // What it could not write was not lost.
    let mut output = String::new();
    stdout.read_to_string(&mut output).unwrap();
    assert_eq!(listen.finish().code, Some(70));
    assert!(output.contains(&endless()[..1000]));
}

#[test]
fn stdout_closed_by_consumer_is_silent_cancel() {
    for without_events in [false, true] {
        for format in ["text", "jsonl"] {
            let mut daemon = Daemon::start(&json!({
                "sessions": [
                    {"steps": dictation(0, &[
                        json!({"silence": 10}),
                        json!({"wait": "speech"}),
                        json!({"speech": 1000}),
                        json!({"silence": 700}),
                    ])},
                    mute(),
                ],
                "decodes": [{"text": "Fine."}],
            }));
            let arguments = ["listen", "--format", format, "--stop-keyword", "basta"];
            let mut listen = daemon.home.cli(&arguments);
            let (listen, stdout) = Process::spawn_unread(&mut listen);
            daemon.wait("opened", 1);
            drop(stdout);
            if !without_events {
                daemon.open("speech");
                if format == "text" {
                    // Nothing is written before the end. The CLI may have
                    // noticed by itself, and left.
                    daemon.home.run(&["stop"]);
                }
            }
            let finished = listen.finish();
            assert_eq!((finished.code, &*finished.stderr), (Some(130), ""));
            daemon.wait("closed", 1);
            daemon.assert_reusable();
        }
    }
}

/// Ways to interrupt a process: the arguments for [`interrupt`].
#[cfg(unix)]
pub const INTERRUPTIONS: &[&str] = &["-INT", "-TERM"];
/// The CLI treats Ctrl+C in the same way, but if whoever started the test
/// ignores it, so do all the processes started from there.
#[cfg(windows)]
pub const INTERRUPTIONS: &[&str] = &["Ctrl+Break"];

#[cfg(unix)]
pub use crate::lifecycle::signal as interrupt;

/// Presses these keys in the console of a process, which must not be the one
/// of the test. PowerShell makes the system calls, which would be unsafe here.
#[cfg(windows)]
pub fn interrupt(keys: &str, process: u32) {
    const SCRIPT: &str = r#"
        Add-Type -TypeDefinition '
            using System;
            using System.Runtime.InteropServices;
            public static class Keys {
                delegate bool Handler(uint type);
                static readonly Handler Ignore = type => true;
                [StructLayout(LayoutKind.Sequential)] struct Key {
                    public int Type, Down;
                    public ushort Repeat, Code, Scan, Char;
                    public uint State;
                }
                [DllImport("kernel32")] static extern bool FreeConsole();
                [DllImport("kernel32")] static extern bool AttachConsole(uint process);
                [DllImport("kernel32")] static extern bool SetConsoleCtrlHandler(Handler handler, bool add);
                [DllImport("kernel32")] static extern bool GenerateConsoleCtrlEvent(uint type, uint group);
                [DllImport("kernel32", CharSet = CharSet.Unicode)] static extern IntPtr CreateFileW(
                    string name, uint access, uint share, IntPtr security, uint creation, uint flags, IntPtr template);
                [DllImport("kernel32")] static extern bool WriteConsoleInputW(
                    IntPtr console, Key[] keys, uint count, out uint written);
                public static bool Press(uint type, uint process) {
                    FreeConsole();
                    return AttachConsole(process) && SetConsoleCtrlHandler(Ignore, true)
                        && GenerateConsoleCtrlEvent(type, 0);
                }
                public static bool Type(string text, uint process) {
                    FreeConsole();
                    if (!AttachConsole(process)) return false;
                    var console = CreateFileW("CONIN$", 0xC0000000, 3, IntPtr.Zero, 3, 0, IntPtr.Zero);
                    var keys = Array.ConvertAll(text.ToCharArray(),
                        c => new Key { Type = 1, Down = 1, Repeat = 1, Char = c });
                    uint written;
                    return WriteConsoleInputW(console, keys, (uint)keys.Length, out written)
                        && written == keys.Length;
                }
            }'
        $pressed = if ($env:EVENT -eq "Z") { [Keys]::Type("$([char]26)`r", $env:PROCESS) }
            else { [Keys]::Press($env:EVENT, $env:PROCESS) }
        if (-not $pressed) { exit 2 }"#;
    let event = match keys {
        "Ctrl+C" => "0",
        "Ctrl+Break" => "1",
        "Ctrl+Z" => "Z",
        _ => panic!("unknown keys: {keys}"),
    };
    let mut shell = std::process::Command::new("powershell");
    shell.args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT]);
    shell
        .env("EVENT", event)
        .env("PROCESS", process.to_string());
    in_its_own_console(&mut shell);
    let finished = Process::spawn(&mut shell).finish();
    assert_eq!(finished.code, Some(0), "{finished:?}");
}

/// Invisible. Elsewhere there is no need for it.
pub fn in_its_own_console(command: &mut std::process::Command) {
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::os::windows::process::CommandExt::creation_flags(command, CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = command;
}

#[test]
fn ctrl_c_cancels_and_exits_130() {
    let mut daemon = Daemon::start(&json!({
        "sessions": [{"steps": dictation(1, &[])}, mute()],
        "decodes": [{"text": "parole"}],
    }));
    for interruption in INTERRUPTIONS {
        let mut listen = daemon.home.cli(&["listen", "--format", "jsonl"]);
        in_its_own_console(&mut listen);
        let listen = Process::spawn(&mut listen);
        listen.event("ready");
        interrupt(interruption, listen.id());
        let finished = listen.finish();
        assert_eq!((finished.code, &*finished.stderr), (Some(130), ""));
        let end = finished.events().pop().unwrap();
        assert_eq!(end["error_kind"], "cancelled");
        assert_eq!(end["text"], "");
        daemon.home.wait_idle();
    }
    daemon.assert_reusable();
}

#[test]
fn no_speech_timeout_and_max_duration_end_the_session() {
    let mut daemon = Daemon::start(&json!({
        "sessions": [
            {"steps": [{"silence": 5000}]},
            // Exactly the maximum duration, so that the outcome does not
            // depend on how fast the capture stops.
            {"steps": dictation(1, &[json!({"silence": 1300})])},
            {"steps": [{"silence": 3000}]},
            mute(),
        ],
        "decodes": [{"text": "a metà"}],
    }));
    let mute = daemon.home.run(&["listen", "--no-speech-timeout", "2.5"]);
    mute.assert(1, "");
    // max_duration_exits_7_with_partial_text
    let truncated = daemon.home.run(&["listen", "--timeout", "3"]);
    truncated.assert(7, "a metà\n");
    // noise_only_session_exits_1
    daemon.home.run(&["listen", "--timeout", "3"]).assert(1, "");
    daemon.assert_reusable();
}

#[test]
fn silence_timeout_ends_the_session_with_its_text() {
    let mut daemon = Daemon::start(&json!({
        "sessions": [
            // The silence before the speech is longer.
            {"steps": [{"silence": 5000}, {"speech": 1000}, {"silence": 2500}]},
            {"steps": dictation(1, &[json!({"silence": 5000})])},
            mute(),
        ],
        "decodes": [{"text": "a metà"}, {"text": "altro"}],
    }));
    let arguments = ["--no-speech-timeout", "10", "--silence-timeout", "2"];
    let finished = daemon.home.listen(&arguments).finish();
    assert_eq!(
        (finished.code, &*finished.stderr),
        (Some(0), ""),
        "{finished:?}"
    );
    let end = finished.events().pop().unwrap();
    assert_eq!(
        end,
        json!({"event": "end", "text": "a metà", "stop_reason": "silence"})
    );

    let text = daemon.home.run(&["listen", "--silence-timeout", "2"]);
    text.assert(0, "altro\n");
    daemon.assert_reusable();
}

/// All of them expire before the only segment has a text.
#[test]
fn limits_that_expire_together_are_decided_by_the_text() {
    let outcomes = [
        ("", 1, "no_speech"),
        ("ciao", 0, "silence"),
        ("ciao, basta", 0, "keyword"),
    ];
    let steps = dictation(1, &[json!({"silence": 3000})]);
    let decode = |(text, _, reason)| json!({"text": text, "after": reason});
    let mut daemon = Daemon::start(&json!({
        "sessions": [{"steps": steps}, {"steps": steps}, {"steps": steps}, mute()],
        "decodes": outcomes.map(decode),
    }));
    for (session, (_, code, reason)) in (1..).zip(outcomes) {
        let listen = daemon.home.listen(&[
            "--no-speech-timeout=3",
            "--silence-timeout=2",
            "--timeout=4",
            "--stop-keyword=basta",
        ]);
        // At the maximum duration the microphone is closed.
        daemon.wait("closed", session);
        daemon.open(reason);
        let finished = listen.finish();
        assert_eq!(finished.code, Some(code), "{finished:?}");
        assert_eq!(finished.events().pop().unwrap()["stop_reason"], reason);
    }
    daemon.assert_reusable();
}

#[test]
fn idle_time_comes_from_the_configuration_and_zero_disables_it() {
    for seconds in [90, 0] {
        let home = Home::new();
        home.configure(&format!("idle_unload_s = {seconds}"));
        let mut daemon = Daemon::start_in(
            home,
            &json!({
                "sessions": [{"steps": dictation(1, &[])}],
                "decodes": [{"text": "fine"}, {"text": "fine"}],
            }),
        );
        let keyword = ["listen", "--stop-keyword", "fine"];
        daemon.home.run(&keyword).assert(0, "");
        // The timer is armed after the end is sent: the answer comes later still.
        daemon.home.status();
        daemon.advance(Duration::from_millis(89_999));
        assert_eq!(daemon.home.status().model, ModelState::Loaded);
        if seconds == 0 {
            daemon.advance(Duration::from_secs(1000 * 60 * 60));
            assert_eq!(daemon.home.status().model, ModelState::Loaded);
            assert_eq!(daemon.count("unload"), 0);
            continue;
        }
        daemon.advance(Duration::from_millis(1));
        let status = daemon.home.run(&["status"]);
        status.assert(0, "session: none\nmodel: not loaded\n");
        daemon.wait("unload", 1);
        daemon.home.run(&keyword).assert(0, "");
        assert_eq!(daemon.count("load "), 2);
    }
}

#[test]
fn clock_jump_forward_unloads_an_idle_model_and_does_not_touch_a_session() {
    const JUMP: Duration = Duration::from_secs(10 * 60 * 60);
    let mut daemon = Daemon::start(&json!({
        "sessions": [
            {"steps": dictation(1, &[])},
            {"steps": dictation(1, &[json!({"wait": "more"}), json!({"speech": 1000}), json!({"silence": 700})])},
        ],
        "decodes": [{"text": "fine"}, {"text": "uno"}, {"text": "fine"}, {"text": "fine"}],
    }));
    let keyword = ["listen", "--stop-keyword", "fine"];
    daemon.home.run(&keyword).assert(0, "");

    // The timer armed by the first session expires during the second one.
    let listen = Process::spawn(&mut daemon.home.cli(&keyword));
    daemon.wait("decode", 2);
    daemon.advance(JUMP);
    assert_eq!(daemon.home.status().model, ModelState::Loaded);
    daemon.open("more");
    listen.finish().assert(0, "uno\n");
    // The timer is armed after the end is sent: the answer comes later still.
    daemon.home.status();
    assert_eq!(daemon.count("unload"), 0);

    daemon.advance(JUMP);
    daemon.wait("unload", 1);
    assert_eq!(daemon.home.status().model, ModelState::Unloaded);
    // And it is loaded again by the next session.
    daemon.home.run(&keyword).assert(0, "");
    daemon.wait("load ", 2);
    assert_eq!(daemon.count("load "), 2);
    let expected = format!("load {MODEL}");
    assert!(daemon.observed().contains(&expected));
}
