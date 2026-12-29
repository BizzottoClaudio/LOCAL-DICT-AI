//! `local-dict-ai doctor`, with a scripted daemon or none. What it does to the
//! system is in `service`.

use std::fs;
use std::io::{Read, Write};
use std::process::Command;
use std::thread;

use ldict_ipc::{NativeTransport, Transport};
use serde_json::{Value, json};

use crate::support::{Daemon, Finished, Home, Process, mute, start};

const CHECKS: [&str; 9] = [
    "versions",
    "daemon",
    "autostart",
    "configuration",
    "permission",
    "microphone",
    "model",
    "gpu",
    "paths",
];

/// Never to be found in a report.
const TERM: &str = "Zanzibar";

/// With `whisper-small`, downloaded, as the default model.
fn home(lines: &str) -> Home {
    let home = Home::new();
    configure(&home, &format!("model = 'whisper-small'\n{lines}"));
    fs::create_dir(home.path().join("models")).unwrap();
    download(&home, "whisper-small");
    home
}

fn configure(home: &Home, lines: &str) {
    let text = format!("vocabulary = ['{TERM}']\n{lines}\n");
    fs::write(home.path().join("config.toml"), text).unwrap();
}

/// As large as the script says.
fn download(home: &Home, model: &str) {
    let file = ldict_models::find(model).unwrap().file;
    fs::write(home.path().join("models").join(file), "gguf").unwrap();
}

/// Nothing is wrong but what is added here.
fn script(more: &Value) -> Value {
    let mut script = json!({
        "sessions": [mute()],
        "gpus": ["Radeon"],
        "models": {"url": "http://127.0.0.1:1", "size": 4, "sha256": ""},
    });
    let more = more.as_object().unwrap().clone();
    script.as_object_mut().unwrap().extend(more);
    script
}

fn doctor(home: &Home, arguments: &[&str]) -> Finished {
    let mut command = home.cli(&[&["doctor"], arguments].concat());
    // On Windows, where nothing else tells this daemon from the installed one.
    command.env("LOCAL_DICT_AI_RUN_VALUE", "local-dict-ai-test-doctor");
    Process::spawn(&mut command).finish()
}

/// The outcome of every check.
struct Report {
    code: i32,
    checks: Vec<Value>,
}

fn examine(home: &Home) -> Report {
    let finished = doctor(home, &["--format", "json"]);
    assert!(!finished.stdout.contains(TERM), "{finished:?}");
    assert_eq!(finished.stderr, "");
    let report: Value = serde_json::from_str(&finished.stdout).unwrap();
    let checks = report["checks"].as_array().unwrap().clone();
    let names: Vec<&str> = checks
        .iter()
        .map(|c| c["check"].as_str().unwrap())
        .collect();
    assert_eq!(names, CHECKS);
    let paths = &report["paths"];
    for (name, path) in [
        ("configuration", "config.toml"),
        ("models", "models"),
        ("log", "logs/daemon.log"),
    ] {
        let path = path
            .split('/')
            .fold(home.path().to_owned(), |all, part| all.join(part));
        assert_eq!(paths[name], path.to_str().unwrap());
    }
    Report {
        code: finished.code.unwrap(),
        checks,
    }
}

impl Report {
    fn check(&self, name: &str) -> &Value {
        let mut checks = self.checks.iter();
        checks.find(|check| check["check"] == name).unwrap()
    }

    /// The message contains this.
    #[track_caller]
    fn assert(&self, name: &str, status: &str, message: &str) -> &Self {
        let check = self.check(name);
        assert_eq!(check["status"], status, "{check}");
        assert!(
            check["message"].as_str().unwrap().contains(message),
            "{check}"
        );
        // Who has a problem is told what to do.
        let is_trouble = matches!(status, "warning" | "problem");
        assert_eq!(check["remedy"].is_string(), is_trouble, "{check}");
        self
    }

    #[track_caller]
    fn assert_remedy(&self, name: &str, remedy: &str) -> &Self {
        let check = self.check(name);
        assert!(
            check["remedy"].as_str().unwrap().contains(remedy),
            "{check}"
        );
        self
    }

    /// These have a problem, and no other.
    #[track_caller]
    fn assert_problems(&self, code: i32, names: &[&str]) -> &Self {
        let problems = self
            .checks
            .iter()
            .filter(|check| check["status"] == "problem");
        let problems: Vec<&Value> = problems.map(|check| &check["check"]).collect();
        assert_eq!(problems, names, "{:?}", self.checks);
        assert_eq!(self.code, code, "{:?}", self.checks);
        self
    }
}

#[test]
fn doctor_with_nothing_wrong_exits_0_and_opens_nothing() {
    let daemon = Daemon::start_in(home(""), &script(&json!({})));
    let process = format!("process {}", daemon.process.id());
    let version = env!("CARGO_PKG_VERSION");
    examine(&daemon.home)
        .assert_problems(0, &[])
        .assert(
            "versions",
            "ok",
            &format!("local-dict-ai {version}, the running local-dict-ai-daemon {version}"),
        )
        .assert("daemon", "ok", &process)
        // The daemon of `LOCAL_DICT_AI_HOME` is not the one that starts at
        // login.
        .assert("autostart", "warning", "")
        .assert("configuration", "ok", "in use")
        .assert("permission", "ok", "authorized")
        .assert("microphone", "ok", "the default one of the system")
        .assert("model", "ok", "whisper-small")
        .assert("gpu", "ok", "Radeon")
        .assert("paths", "ok", "config.toml");

    let text = doctor(&daemon.home, &[]);
    assert_eq!((text.code, &*text.stderr), (Some(0), ""));
    assert!(
        text.stdout
            .contains("ok       default model   whisper-small, downloaded\n")
    );
    assert!(!text.stdout.contains(TERM));

    let (_, stopped) = daemon.stop();
    for never in ["opening", "load", "decode"] {
        let mut lines = stopped.stdout.lines();
        assert!(!lines.any(|line| line.starts_with(never)), "{stopped:?}");
    }
}

#[test]
fn each_problem_has_its_remedy_and_the_exit_code_of_listen() {
    let microphones = |names: &[&str]| -> Value {
        let list = names.iter().enumerate();
        list.map(|(id, name)| json!({"id": id.to_string(), "name": name, "default": false}))
            .collect()
    };
    for (lines, more, code, check, message, remedy) in [
        (
            "",
            json!({"permission": "denied"}),
            5,
            "permission",
            "denied",
            "allow Local Dict AI",
        ),
        (
            "",
            json!({"permission": "not determined"}),
            5,
            "permission",
            "not asked",
            "run `local-dict-ai doctor` in a terminal",
        ),
        (
            "",
            json!({"devices": []}),
            5,
            "microphone",
            "no default",
            "connect a microphone",
        ),
        (
            "device = 'usb'",
            json!({"devices": microphones(&["USB", "USB"])}),
            5,
            "microphone",
            "more than one",
            "correct `device` in ",
        ),
        (
            "gpu = 'GeForce'",
            json!({}),
            6,
            "gpu",
            "GeForce",
            "correct `gpu` in ",
        ),
    ] {
        let daemon = Daemon::start_in(home(lines), &script(&more));
        let report = examine(&daemon.home);
        report
            .assert_problems(code, &[check])
            .assert(check, "problem", message);
        // The only one that changes with the system.
        if !(cfg!(windows) && check == "permission") {
            report.assert_remedy(check, remedy);
        }
        assert_eq!(daemon.count("opening"), 0);
    }
}

#[test]
fn doctor_tells_what_is_wrong_with_the_default_model() {
    let daemon = Daemon::start_in(home(""), &script(&json!({})));
    fs::remove_dir_all(daemon.home.path().join("models")).unwrap();
    examine(&daemon.home)
        .assert_problems(6, &["model"])
        .assert("model", "problem", "whisper-small is not downloaded")
        .assert_remedy("model", "`local-dict-ai models pull whisper-small`");

    // A path, here of a file that does not exist.
    let daemon = Daemon::start(&script(&json!({})));
    examine(&daemon.home).assert_problems(6, &["model"]).assert(
        "model",
        "problem",
        "there is no file",
    );

    let home = Home::new();
    configure(&home, "");
    let daemon = Daemon::start_in(home, &script(&json!({})));
    examine(&daemon.home)
        .assert_problems(6, &["model"])
        .assert("model", "problem", "no default model")
        .assert_remedy("model", "`local-dict-ai models pull parakeet-tdt-0.6b-v3`")
        .assert_remedy(
            "model",
            "`local-dict-ai models default parakeet-tdt-0.6b-v3`",
        );
    let listen = daemon.home.run(&["listen"]);
    listen.assert(6, "");
    let suggestion = "`local-dict-ai models pull parakeet-tdt-0.6b-v3`";
    assert!(listen.stderr.contains(suggestion), "{listen:?}");
}

#[test]
fn doctor_warns_about_what_does_not_prevent_dictation() {
    let home = home("");
    configure(&home, "model = 'parakeet-tdt-0.6b-v3'\ndevice = 'Cuffie'");
    download(&home, "parakeet-tdt-0.6b-v3");
    let daemon = Daemon::start_in(home, &script(&json!({"permission": "unknown", "gpus": []})));
    let report = examine(&daemon.home);
    report
        .assert(
            "microphone",
            "warning",
            "\"Cuffie\", from the configuration, is not connected",
        )
        .assert("gpu", "ok", "the models run on the CPU")
        .assert("permission", "unknown", "does not tell");
    // Windows may let it be used all the same.
    report.assert_problems(if cfg!(windows) { 0 } else { 5 }, &[]);

    // A model that needs a GPU.
    let slow = ldict_models::CATALOG
        .iter()
        .find(|model| model.min_backend == ldict_models::Backend::Gpu)
        .unwrap();
    download(&daemon.home, slow.id);
    let selected = daemon.home.run(&["models", "default", slow.id]);
    selected.assert(0, "");
    examine(&daemon.home).assert("gpu", "warning", "too slow on the CPU");
}

#[test]
fn problems_do_not_hide_each_other() {
    let more = json!({"permission": "denied", "devices": []});
    let daemon = Daemon::start_in(home("gpu = 'GeForce'"), &script(&more));
    fs::remove_dir_all(daemon.home.path().join("models")).unwrap();
    // The code is the one of the first.
    let all = ["permission", "microphone", "model", "gpu"];
    examine(&daemon.home).assert_problems(5, &all);
    let text = doctor(&daemon.home, &[]);
    assert_eq!(text.code, Some(5));
    assert_eq!(
        text.stdout.matches("PROBLEM").count(),
        all.len(),
        "{text:?}"
    );
}

#[test]
fn doctor_compares_the_configuration_with_the_one_in_use() {
    let daemon = Daemon::start_in(home(""), &script(&json!({})));
    configure(&daemon.home, "model = 'whisper-small'\nsilence_ms = 900");
    examine(&daemon.home)
        .assert_problems(0, &[])
        .assert("configuration", "warning", "changed")
        .assert_remedy("configuration", "local-dict-ai service restart");

    // The daemon goes on with the earlier one, and answers for it.
    configure(&daemon.home, "silense_ms = 900");
    examine(&daemon.home)
        .assert_problems(0, &[])
        .assert("configuration", "warning", "silense_ms")
        .assert_remedy("configuration", "config.toml")
        .assert("model", "ok", "whisper-small");

    // What the daemon itself has changed is not a difference.
    configure(&daemon.home, "model = 'whisper-small'");
    download(&daemon.home, "parakeet-tdt-0.6b-v3");
    let selected = daemon
        .home
        .run(&["models", "default", "parakeet-tdt-0.6b-v3"]);
    selected.assert(0, "");
    examine(&daemon.home)
        .assert("configuration", "ok", "in use")
        .assert("model", "ok", "parakeet");
}

/// Without a daemon, the rest is known all the same.
#[test]
fn doctor_without_a_daemon_tells_the_rest_and_writes_nothing() {
    let home = home("");
    let files = || {
        let mut files: Vec<_> = fs::read_dir(home.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        files.sort();
        files
    };
    let before = files();
    let report = examine(&home);
    report
        .assert("versions", "ok", env!("CARGO_PKG_VERSION"))
        .assert("configuration", "ok", "valid")
        // The real one is larger.
        .assert("model", "problem", "whisper-small is not downloaded");
    assert_stopped(&report);

    configure(&home, "silense_ms = 900");
    let report = examine(&home);
    report
        .assert("configuration", "problem", "silense_ms")
        .assert_remedy("configuration", "config.toml")
        .assert("model", "unknown", "depends on the configuration");
    assert_stopped(&report);
    // With this configuration no daemon can start.
    assert_eq!(report.code, 3);
    assert_eq!(files(), before);
}

#[track_caller]
fn assert_stopped(report: &Report) {
    if cfg!(windows) {
        report.assert("daemon", "warning", "not running");
    } else {
        // launchd starts only the one of the user.
        report
            .assert("daemon", "problem", "not running")
            .assert_remedy("daemon", "LOCAL_DICT_AI_HOME")
            .assert("permission", "unknown", "LOCAL_DICT_AI_HOME");
        assert_eq!(report.code, 3);
    }
}

#[test]
fn doctor_ends_with_a_hung_daemon_and_tells_the_rest() {
    let home = home("");
    // It does not even accept.
    let _listener = NativeTransport::new(home.path()).bind().unwrap();
    let report = examine(&home);
    report
        .assert("versions", "unknown", "does not tell its version")
        .assert("daemon", "problem", "does not work")
        .assert_remedy("daemon", "local-dict-ai service restart")
        .assert("configuration", "ok", "valid")
        .assert("model", "problem", "not downloaded");
    assert_eq!(report.code, 3);
}

#[test]
fn doctor_with_a_daemon_of_another_version_tells_the_rest() {
    let home = home("");
    let mut listener = NativeTransport::new(home.path()).bind().unwrap();
    thread::spawn(move || {
        let mut connection = listener.accept().unwrap();
        assert_ne!(connection.reader.read(&mut [0; 4096]).unwrap(), 0);
        let _ = connection.writer.write_all(b"{\"v\":999,\"body\":{}}\n");
    });
    let report = examine(&home);
    report
        .assert("versions", "problem", "999")
        .assert_remedy("versions", "local-dict-ai service restart")
        .assert("daemon", "ok", "running")
        .assert("configuration", "ok", "valid")
        .assert("model", "problem", "not downloaded");
    assert_eq!(report.code, 3);
}

/// What the daemon has said counts, even if it does not get to the end.
#[test]
fn doctor_ends_when_the_audio_system_does_not_answer() {
    let more = json!({"list_after": "never", "permission": "denied"});
    let daemon = Daemon::start_in(home(""), &script(&more));
    let report = examine(&daemon.home);
    report
        .assert("daemon", "ok", "running")
        .assert("permission", "problem", "denied")
        .assert("model", "ok", "whisper-small");
    assert_ne!(report.check("microphone")["status"], "ok");
    assert_eq!(daemon.count("opening"), 0);
    // Nor does it hold the daemon.
    let (_, stopped) = daemon.stop();
    assert_eq!(stopped.code, Some(0), "{stopped:?}");
}

/// Without a terminal nobody could answer: it only tells what to do.
#[test]
fn doctor_without_a_terminal_does_not_ask_for_the_permission() {
    let more = json!({"permission": "not determined"});
    let daemon = Daemon::start_in(home(""), &script(&more));
    let finished = doctor(&daemon.home, &[]);
    assert_eq!((finished.code, &*finished.stderr), (Some(5), ""));
    let remedy = "-> run `local-dict-ai doctor` in a terminal, and answer the request of macOS";
    assert!(finished.stdout.contains(remedy), "{finished:?}");
}

#[test]
fn examination_without_a_daemon_ends_when_nobody_reads() {
    let home = home("");
    let mut examine: Command = home.command(env!("CARGO_BIN_EXE_local-dict-ai-daemon").as_ref());
    let (reader, writer) = crate::support::new_pipe();
    drop(reader);
    examine.arg("--examine").stdout(writer);
    // It fails, but does not hang nor panic.
    assert!(!start(&mut examine).wait().unwrap().success());
}
