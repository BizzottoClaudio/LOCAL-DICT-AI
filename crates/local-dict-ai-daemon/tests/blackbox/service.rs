//! `local-dict-ai service`, the daemon that the other commands start and what
//! `local-dict-ai doctor` tells of them.
//!
//! Every test has its own copy of the programs, its own data and its own value
//! in the registry. The daemons are not children of the tests: a job makes sure
//! that they end with them, however they end.
//!
//! They are ignored by default, and run by the CI. To an antivirus they look
//! like what they imitate, unknown programs that install themselves: on the
//! computer of a user that is an alarm to be decided by the user.

use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::LazyLock;
use std::thread;
use std::time::Duration;

use ldict_ipc::windows::Process as SystemProcess;
use ldict_ipc::{NativeTransport, Transport};
use serde_json::{Value, json};
use tempfile::TempDir;
use win32job::{ExtendedLimitInfo, Job};
use windows_registry::CURRENT_USER;

use crate::support::{Daemon, Finished, Home, Process, cli_program, dictation, eventually};
use crate::update::{Release, pack};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// Where Windows writes what the user has disabled.
const APPROVED_KEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

/// What a copy of this program has to do: see [`child`].
const ROLE: &str = "LOCAL_DICT_AI_TEST_ROLE";

/// Contains this process and whatever it starts, and does not allow anybody to
/// leave. It is closed, and everything in it killed, when this process ends.
static CONTAINER: LazyLock<Job> = LazyLock::new(|| {
    let job = Job::create_with_limit_info(ExtendedLimitInfo::new().limit_kill_on_job_close());
    let job = job.unwrap();
    job.assign_current_process().unwrap();
    job
});

/// The processes of a job. The system may still list some that have ended.
fn running_in(job: &Job) -> Vec<SystemProcess> {
    let ids = job.query_process_id_list().unwrap();
    ids.into_iter()
        .filter_map(|id| SystemProcess::open(u32::try_from(id).unwrap()).ok())
        .filter(|process| process.exit_code().is_none())
        .collect()
}

/// The programs in their own directory, with a private `LOCAL_DICT_AI_HOME`.
struct Installation {
    directory: TempDir,
    home: Home,
    value: String,
}

impl Installation {
    fn new() -> Self {
        LazyLock::force(&CONTAINER);
        let directory = tempfile::Builder::new()
            .prefix("local-dict-ai con spazi è ")
            .tempdir()
            .unwrap();
        let value = format!(
            "local-dict-ai-test-{}",
            directory
                .path()
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .rsplit(' ')
                .next()
                .unwrap()
        );
        let installation = Self {
            directory,
            home: Home::new(),
            value,
        };
        installation.copy_programs(installation.directory.path());
        installation
    }

    fn copy_programs(&self, directory: &Path) {
        fs::create_dir_all(directory).unwrap();
        let cli = cli_program();
        fs::copy(&cli, directory.join("local-dict-ai.exe")).unwrap();
        fs::copy(
            cli.with_file_name("local-dict-ai-daemon.exe"),
            directory.join("local-dict-ai-daemon.exe"),
        )
        .unwrap();
    }

    fn cli_in(&self, directory: &Path, arguments: &[&str]) -> Command {
        let mut command = self.home.command(&directory.join("local-dict-ai.exe"));
        command
            .env("LOCAL_DICT_AI_RUN_VALUE", &self.value)
            .args(arguments);
        command
    }

    fn cli(&self, arguments: &[&str]) -> Command {
        self.cli_in(self.directory.path(), arguments)
    }

    fn run(&self, arguments: &[&str]) -> Finished {
        Process::spawn(&mut self.cli(arguments)).finish()
    }

    /// The daemons running from the directory of this installation.
    fn daemons(&self) -> Vec<SystemProcess> {
        running_in(&CONTAINER)
            .into_iter()
            .filter(|process| {
                process.program().is_ok_and(|program| {
                    program.starts_with(self.directory.path())
                        && program.ends_with("local-dict-ai-daemon.exe")
                })
            })
            .collect()
    }

    /// The only daemon, once those that found another one have ended.
    fn daemon(&self) -> SystemProcess {
        eventually("a single daemon", || self.daemons().len() == 1);
        self.daemons().remove(0)
    }

    fn assert_no_daemon(&self) {
        let ids: Vec<u32> = self.daemons().iter().map(SystemProcess::id).collect();
        assert!(ids.is_empty(), "still running: {ids:?}");
    }

    /// How many daemons got as far as listening.
    fn listened(&self) -> usize {
        self.home.log().matches("] listening").count()
    }

    /// In a new account not even the key is there, until something creates it.
    fn registered(&self) -> Option<String> {
        let key = CURRENT_USER.open(RUN_KEY).ok()?;
        key.get_string(&self.value).ok()
    }

    /// This program, under the name of the daemon, in a directory of its own.
    fn impostor(&self, role: &str) -> Process {
        let directory = self.directory.path().join("other");
        fs::create_dir_all(&directory).unwrap();
        let program = directory.join("local-dict-ai-daemon.exe");
        fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
        let process = Process::spawn(&mut self.as_child(&program, role));
        process.stdout.wait_for(|bytes, _| {
            String::from_utf8_lossy(bytes)
                .contains("@ready")
                .then_some(())
        });
        process
    }

    /// This program with a [`ROLE`].
    fn as_child(&self, program: &Path, role: &str) -> Command {
        let mut command = self.home.command(program);
        command
            .args(["--exact", "service::child", "--nocapture"])
            .env("LOCAL_DICT_AI_RUN_VALUE", &self.value)
            .env(ROLE, role);
        command
    }
}

impl Drop for Installation {
    /// Also after a failure. Must not panic.
    fn drop(&mut self) {
        for key in [RUN_KEY, APPROVED_KEY] {
            if let Ok(key) = CURRENT_USER.options().read().write().open(key) {
                let _ = key.remove_value(&self.value);
            }
        }
        let transport = NativeTransport::new(self.home.path());
        // One that was still starting may take the place of the first.
        for _ in 0..100 {
            let _ = transport.stop();
            if self.daemons().is_empty() {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
}

/// Not a test: what the copies of this program execute. Does nothing otherwise.
#[test]
fn child() {
    let Ok(role) = std::env::var(ROLE) else {
        return;
    };
    let home = PathBuf::from(std::env::var_os("LOCAL_DICT_AI_HOME").unwrap());
    match role.as_str() {
        // A daemon that does nothing, not even accepting.
        "hung" => {
            let _listener = NativeTransport::new(&home).bind().unwrap();
            println!("\n@ready");
            let _ = io::copy(&mut io::stdin(), &mut io::sink());
        }
        // A daemon of another version, from before `service`.
        "other version" => {
            let mut listener = NativeTransport::new(&home).bind().unwrap();
            println!("\n@ready");
            loop {
                let mut connection = listener.accept().unwrap();
                let count = connection.reader.read(&mut [0; 4096]).unwrap();
                if count > 0 {
                    let _ = connection.writer.write_all(b"{\"v\":999,\"body\":{}}\n");
                }
            }
        }
        // An application that runs the CLI, whose path is in the role, in a
        // job that ends with it.
        role => {
            let (kind, cli) = role.split_once(':').unwrap();
            let mut limits = ExtendedLimitInfo::new();
            limits.limit_kill_on_job_close();
            if kind == "open job" {
                limits.limit_breakaway_ok();
            }
            let job = Job::create_with_limit_info(&limits).unwrap();
            job.assign_current_process().unwrap();
            let output = Command::new(cli).args(["models", "list"]).output().unwrap();
            assert!(output.status.success(), "{output:?}");
            let names: Vec<_> = running_in(&job)
                .iter()
                .filter(|process| process.id() != std::process::id())
                .map(|process| process.program().unwrap())
                .map(|program| program.file_name().unwrap().to_str().unwrap().to_owned())
                .collect();
            println!("\n@{names:?}");
        }
    }
}

#[test]
#[ignore = "writes to the registry and starts detached programs: run it on purpose"]
fn autostart_from_cli_in_job() {
    for (kind, inside, survives) in [
        ("open job", "@[]", true),
        ("closed job", "@[\"local-dict-ai-daemon.exe\"]", false),
    ] {
        let installation = Installation::new();
        let cli = installation.directory.path().join("local-dict-ai.exe");
        let role = format!("{kind}:{}", cli.display());
        let program = std::env::current_exe().unwrap();
        let caller = Process::spawn(&mut installation.as_child(&program, &role)).finish();
        assert_eq!(caller.code, Some(0), "{caller:?}");
        // What is left in the job of the caller, besides itself.
        assert!(caller.stdout.contains(inside), "{kind}: {caller:?}");
        assert_eq!(installation.listened(), 1);
        if survives {
            assert_eq!(installation.daemons().len(), 1);
            assert_eq!(installation.run(&["status"]).code, Some(0));
        } else {
            eventually("the end of the job", || installation.daemons().is_empty());
        }
    }
}

#[test]
#[ignore = "writes to the registry and starts detached programs: run it on purpose"]
fn stdout_pipe_reaches_eof_after_autostart() {
    // Each command starts its own daemon, which is not a scripted one: it must
    // not be asked for a microphone that may exist.
    for arguments in [
        &["models", "list"][..],
        &["models", "pull", "no-such-model"],
        &["devices", "list"],
        &["listen", "--device", "no-such-microphone"],
    ] {
        let installation = Installation::new();
        // Reads stdout and stderr to the end.
        let finished = installation.run(arguments);
        // Whatever the answer, there was one.
        assert_ne!(finished.code, Some(3), "{finished:?}");
        // It is still running, so it does not hold them.
        let daemon = installation.daemon();
        assert_eq!(installation.run(&["status"]).code, Some(0));
        assert_eq!(installation.daemon().id(), daemon.id());
        assert_eq!(installation.listened(), 1);
    }
}

#[test]
#[ignore = "writes to the registry and starts detached programs: run it on purpose"]
fn n_simultaneous_autostarts_one_daemon() {
    let installation = Installation::new();
    for round in 1..=5 {
        let mut commands: Vec<_> = (0..8)
            .map(|_| installation.cli(&["models", "list"]))
            .collect();
        let clients: Vec<_> = commands.iter_mut().map(Process::spawn).collect();
        for client in clients {
            let client = client.finish();
            assert_eq!(client.code, Some(0), "{client:?}");
            assert_eq!(client.stderr, "");
        }
        let daemon = installation.daemon();
        assert_eq!(installation.listened(), round);
        installation.run(&["service", "stop"]).assert(0, "");
        assert!(daemon.exit_code().is_some());
        installation.assert_no_daemon();
    }
}

#[test]
#[ignore = "writes to the registry and starts detached programs: run it on purpose"]
fn daemon_that_ends_at_once_exits_3_with_the_reason() {
    let installation = Installation::new();
    installation.home.configure("silense_ms = 700");
    let log = installation.home.path().join("logs").join("daemon.log");
    for arguments in [
        &["listen"][..],
        &["devices", "list"],
        &["models", "list"],
        &["service", "start"],
        &["service", "install"],
    ] {
        let finished = installation.run(arguments);
        finished.assert(3, "");
        assert!(finished.stderr.contains("ended at once"), "{finished:?}");
        assert!(finished.stderr.contains("silense_ms"), "{finished:?}");
        assert!(
            finished.stderr.contains(log.to_str().unwrap()),
            "{finished:?}"
        );
    }
    let finished = installation.run(&["listen", "--format", "jsonl"]);
    assert_eq!(finished.code, Some(3));
    assert_eq!(finished.events()[0]["error_kind"], "daemon_unreachable");
    installation.assert_no_daemon();

    fs::remove_file(
        installation
            .directory
            .path()
            .join("local-dict-ai-daemon.exe"),
    )
    .unwrap();
    let finished = installation.run(&["listen"]);
    finished.assert(3, "");
    assert!(finished.stderr.contains("cannot start"), "{finished:?}");
}

#[test]
#[ignore = "writes to the registry and starts detached programs: run it on purpose"]
fn only_some_commands_start_the_daemon() {
    let installation = Installation::new();
    for arguments in [
        &["status"][..],
        &["stop"],
        &["cancel"],
        &["listen", "--no-start"],
        &["devices", "list", "--no-start"],
        &["devices", "--no-start", "list"],
        &["models", "list", "--no-start"],
        &["models", "pull", "whisper-small", "--no-start"],
    ] {
        let finished = installation.run(arguments);
        finished.assert(3, "");
        assert_eq!(
            finished.stderr,
            "local-dict-ai: the daemon is not running\n"
        );
    }
    installation.run(&["service", "stop"]).assert(0, "");
    installation.assert_no_daemon();
    // Nobody has ever started.
    assert!(!installation.home.path().join("logs").exists());
}

#[test]
#[ignore = "writes to the registry and starts detached programs: run it on purpose"]
fn start_stop_and_restart() {
    let installation = Installation::new();
    let service = |command| {
        let finished = installation.run(&["service", command]);
        finished.assert(0, "");
        assert_eq!(finished.stderr, "");
    };
    service("start");
    let first = installation.daemon();
    service("start");
    assert_eq!(installation.daemon().id(), first.id());
    service("restart");
    assert_eq!(first.exit_code(), Some(0));
    let second = installation.daemon();
    service("stop");
    // It has already ended when `stop` returns.
    assert_eq!(second.exit_code(), Some(0));
    service("stop");
    service("restart");
    installation.daemon();
    assert_eq!(installation.registered(), None);
}

#[test]
#[ignore = "writes to the registry and starts detached programs: run it on purpose"]
fn stop_ends_the_session_with_its_text() {
    let installation = Installation::new();
    let daemon = Daemon::start(&json!({
        "sessions": [{"steps": dictation(1, &[])}],
        "decodes": [{"text": "Uno."}],
    }));
    let listen = daemon.home.listen(&[]);
    listen.event("segment");
    let mut stop = installation.cli(&["service", "stop"]);
    stop.env("LOCAL_DICT_AI_HOME", daemon.home.path());
    let stop = Process::spawn(&mut stop).finish();
    stop.assert(0, "");
    assert_eq!(stop.stderr, "");
    let listen = listen.finish();
    assert_eq!(listen.code, Some(70));
    assert_eq!(listen.events().pop().unwrap()["text"], "Uno.");
    assert_eq!(daemon.process.finish().code, Some(0));
}

fn restart_a_hung_daemon(installation: &Installation, daemon: Process) {
    let finished = installation.run(&["service", "restart"]);
    finished.assert(0, "");
    assert!(finished.stderr.contains("terminated"), "{finished:?}");
    assert_eq!(daemon.finish().code, Some(1));
    assert_eq!(installation.run(&["status"]).code, Some(0));
}

#[test]
#[ignore = "writes to the registry and starts detached programs: run it on purpose"]
fn hung_daemon_is_terminated() {
    let installation = Installation::new();
    let daemon = installation.impostor("hung");
    restart_a_hung_daemon(&installation, daemon);
}

#[test]
#[ignore = "writes to the registry and starts detached programs: run it on purpose"]
fn hung_daemon_is_terminated_even_if_nobody_can_connect() {
    let installation = Installation::new();
    let daemon = installation.impostor("hung");
    // Takes the only place in the queue.
    let transport = NativeTransport::new(installation.home.path());
    let _client = transport.connect(Duration::ZERO).unwrap();
    restart_a_hung_daemon(&installation, daemon);
}

#[test]
#[ignore = "writes to the registry and starts detached programs: run it on purpose"]
fn restart_works_against_older_protocol() {
    let installation = Installation::new();
    let daemon = installation.impostor("other version");
    let finished = installation.run(&["models", "list"]);
    finished.assert(3, "");
    assert!(finished.stderr.contains("999"), "{finished:?}");
    // It is running, whatever it speaks.
    installation.run(&["service", "start"]).assert(0, "");
    installation.run(&["service", "restart"]).assert(0, "");
    assert_eq!(daemon.finish().code, Some(1));
    assert_eq!(installation.run(&["models", "list"]).code, Some(0));
}

#[test]
#[ignore = "writes to the registry and starts detached programs: run it on purpose"]
fn install_suggests_a_model_until_there_is_one() {
    let installation = Installation::new();
    let data = installation.home.path();
    // The usual configuration names a file, which here has to exist.
    fs::write(data.join("config.toml"), "").unwrap();
    let install = installation.run(&["service", "install"]);
    install.assert(0, "");
    let suggestion = "`local-dict-ai models pull parakeet-tdt-0.6b-v3`";
    assert!(install.stderr.contains(suggestion), "{install:?}");
    installation.run(&["service", "stop"]).assert(0, "");

    let model = data.join("own.gguf");
    fs::write(&model, "").unwrap();
    let config = format!("model = '{}'", model.display());
    fs::write(data.join("config.toml"), config).unwrap();
    let install = installation.run(&["service", "install"]);
    install.assert(0, "");
    assert_eq!(install.stderr, "");
}

#[test]
#[ignore = "writes to the registry and starts detached programs: run it on purpose"]
fn install_can_be_repeated_and_uninstall_leaves_the_data() {
    let installation = Installation::new();
    let command = |directory: &Path| {
        Some(format!(
            "\"{}\\local-dict-ai-daemon.exe\"",
            directory.display()
        ))
    };
    for _ in 0..2 {
        installation.run(&["service", "install"]).assert(0, "");
        let here = installation.directory.path();
        assert_eq!(installation.registered(), command(here));
    }
    let daemon = installation.daemon();
    assert_eq!(installation.listened(), 1);

    // Moved: the value follows, the daemon is not disturbed.
    let elsewhere = installation.directory.path().join("moved");
    installation.copy_programs(&elsewhere);
    let mut install = installation.cli_in(&elsewhere, &["service", "install"]);
    Process::spawn(&mut install).finish().assert(0, "");
    assert_eq!(installation.registered(), command(&elsewhere));
    assert_eq!(installation.daemon().id(), daemon.id());

    let others = || {
        let key = CURRENT_USER.open(RUN_KEY).unwrap();
        let names = key.values().unwrap().map(|(name, _)| name);
        // Those of the other tests come and go.
        names
            .filter(|name| !name.starts_with("local-dict-ai-test-"))
            .collect::<Vec<_>>()
    };
    let before = others();
    for _ in 0..2 {
        installation.run(&["service", "uninstall"]).assert(0, "");
        assert_eq!(installation.registered(), None);
        installation.assert_no_daemon();
    }
    assert_eq!(others(), before);
    assert!(installation.home.path().join("config.toml").exists());
    assert_eq!(installation.listened(), 1);
}

#[test]
#[ignore = "writes to the registry and starts detached programs: run it on purpose"]
fn doctor_tells_what_starts_at_login_and_changes_nothing() {
    let installation = Installation::new();
    let assert_autostart = |directory: &Path, status: &str, message: &str, remedy: &str| {
        let mut doctor = installation.cli_in(directory, &["doctor", "--format", "json"]);
        let finished = Process::spawn(&mut doctor).finish();
        let report: Value = serde_json::from_str(&finished.stdout).unwrap();
        let check = &report["checks"][2];
        assert_eq!(check["check"], "autostart");
        assert_eq!(check["status"], status, "{check}");
        assert!(
            check["message"].as_str().unwrap().contains(message),
            "{check}"
        );
        assert!(
            check["remedy"]
                .as_str()
                .unwrap_or_default()
                .contains(remedy),
            "{check}"
        );
        report["checks"][1]["status"].as_str().unwrap().to_owned()
    };
    let here = installation.directory.path();
    let install = "local-dict-ai service install";
    // It could be started, but it is not up to `doctor`.
    let daemon = assert_autostart(here, "warning", "not registered", install);
    assert_eq!(daemon, "warning");
    installation.assert_no_daemon();
    assert_eq!(installation.registered(), None);

    installation.run(&["service", "install"]).assert(0, "");
    let program = here.join("local-dict-ai-daemon.exe");
    let program = program.to_str().unwrap();
    let registered = installation.registered();
    let daemon = assert_autostart(here, "ok", program, "");
    assert_eq!(daemon, "ok");

    let elsewhere = here.join("elsewhere");
    installation.copy_programs(&elsewhere);
    assert_autostart(&elsewhere, "warning", program, install);
    assert_eq!(installation.registered(), registered);

    // As the Task Manager does.
    let approved = CURRENT_USER.create(APPROVED_KEY).unwrap();
    let mut state = [0; 12];
    for (first, status, remedy) in [(3, "warning", "Task Manager"), (2, "ok", "")] {
        state[0] = first;
        let kind = windows_registry::Type::Bytes;
        approved
            .set_bytes(&installation.value, kind, &state)
            .unwrap();
        assert_autostart(here, status, "", remedy);
    }
}

/// The programs of `installation`, by name: the daemon comes before the client.
fn programs(installation: &Installation) -> Vec<(String, Vec<u8>)> {
    let entries = installation.directory.path().read_dir().unwrap();
    let mut programs: Vec<_> = entries
        .map(|entry| entry.unwrap())
        .map(|entry| {
            let name = entry.file_name().into_string().unwrap();
            (name, fs::read(entry.path()).unwrap())
        })
        .collect();
    programs.sort();
    programs
}

/// A release with these programs, `local-dict-ai.exe` and
/// `local-dict-ai-daemon.exe`.
fn release(client: &[u8], daemon: &[u8]) -> Release {
    let directory = tempfile::tempdir().unwrap();
    fs::write(directory.path().join("local-dict-ai.exe"), client).unwrap();
    fs::write(directory.path().join("local-dict-ai-daemon.exe"), daemon).unwrap();
    Release::new(&pack(directory.path()))
}

#[test]
#[ignore = "writes to the registry and starts detached programs: run it on purpose"]
fn update_replaces_the_programs_and_restarts_the_daemon() {
    let installation = Installation::new();
    let before = programs(&installation);
    installation.run(&["service", "start"]).assert(0, "");
    // Left by a `build.ps1` that failed.
    fs::write(
        installation
            .directory
            .path()
            .join("local-dict-ai-daemon.exe.old"),
        "",
    )
    .unwrap();
    for round in 1..=2 {
        let old = installation.daemon();
        // What follows a program does not change what it does.
        let new = |(_, program): &(String, Vec<u8>)| [&program[..], &[round]].concat();
        let (client, daemon) = (new(&before[1]), new(&before[0]));
        let release = release(&client, &daemon);
        let mut update = installation.cli(&["update", "--format", "json"]);
        let update = Process::spawn(release.offer(&mut update)).finish();
        assert_eq!((update.code, &*update.stderr), (Some(0), ""), "{update:?}");
        let mut lines = update.events();
        let report = lines.pop().unwrap();
        assert_eq!(
            report,
            json!({"state": "updated", "installed": "999.0.0", "latest": "999.0.0"})
        );
        let last = lines.pop().unwrap();
        assert_eq!(last["state"], "downloading");
        assert_eq!(last["bytes"], last["total_bytes"]);

        assert_eq!(old.exit_code(), Some(0));
        assert_ne!(installation.daemon().id(), old.id());
        installation
            .run(&["status"])
            .assert(0, "session: none\nmodel: not loaded\n");
        // Besides the client that was running, the only one left.
        let after = programs(&installation);
        assert_eq!(after.len(), 3, "{:?}", after.iter().map(|p| &p.0));
        assert_eq!(after[0], ("local-dict-ai-daemon.exe".into(), daemon));
        assert_eq!(after[1], ("local-dict-ai.exe".into(), client));
        assert!(after[2].0.ends_with(".replaced"), "{}", after[2].0);
    }
    assert_eq!(installation.registered(), None);
}

#[test]
#[ignore = "writes to the registry and starts detached programs: run it on purpose"]
fn update_that_does_not_start_goes_back() {
    let installation = Installation::new();
    let before = programs(&installation);
    let (client, daemon) = (&before[1].1, &before[0].1);
    // The first does not run at all, the second ends at once.
    for (release, code, reason) in [
        (release(b"not a program", daemon), 6, "not usable"),
        (release(client, client), 70, "the previous one is back"),
    ] {
        let mut update = installation.cli(&["update"]);
        let update = Process::spawn(release.offer(&mut update)).finish();
        update.assert(code, "");
        assert!(update.stderr.contains(reason), "{update:?}");
        assert!(programs(&installation) == before);
    }
    // Even if it was not running before.
    installation
        .run(&["status"])
        .assert(0, "session: none\nmodel: not loaded\n");
}
