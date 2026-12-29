//! `local-dict-ai service`, the daemon that the other commands start and
//! `local-dict-ai doctor`, with the real launchd.
//!
//! Every test has its own bundle, its own home and its own job. launchd gives
//! the real home of the user to what it starts, so the program of the bundle is
//! a script, which moves to the one of the test before executing the daemon:
//! nothing can reach the data or the job of a daemon installed on this computer.
//! Nor its permission for the microphone: the same script answers for macOS.
//!
//! They are ignored by default, and run by the CI: they load jobs into the
//! session of the user, and macOS may notify it.

use std::fs::{self, Permissions};
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use ldict_ipc::{NativeTransport, Transport};
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::lifecycle::signal;
use crate::support::{Finished, Process, cli_program, dictation, eventually, start};
use crate::update::{Release, pack};

/// What a copy of this program has to do: see [`child`].
const ROLE: &str = "LOCAL_DICT_AI_TEST_ROLE";

/// What the names of the jobs of the tests begin with. A macro, because
/// `concat!` does not take constants.
macro_rules! test_jobs {
    () => {
        "local.local-dict-ai.test."
    };
}

/// Removes the job `$1`, those that `local-dict-ai doctor` derives from it and
/// whatever they run, when the test ends, however it ends: that is when its
/// stdin does.
///
/// Without the name of a job, `launchctl bootout` closes the session of the
/// user with all its applications: hence the check on what is being removed.
const GUARDIAN: &str = concat!(
    r#"
trap '' HUP INT TERM
cat > /dev/null
remove() {
    case "$1" in
        gui/[0-9]*/"#,
    test_jobs!(),
    r#"?*) ;;
        *) echo "not a job of the tests: $1" >&2; return ;;
    esac
    launchctl kill SIGKILL "$1"
    launchctl bootout "$1"
    for _ in $(seq 500); do
        launchctl print "$1" > /dev/null || break
        sleep 0.02
    done
}
remove "$1"
launchctl list | awk -v start="${1##*/}." 'index($3, start) == 1 { print $3 }' |
    while read -r label; do remove "${1%/*}/$label"; done
rm -rf "$2"
"#
);

const DAEMON: &str = env!("CARGO_BIN_EXE_local-dict-ai-daemon");

/// A bundle in its own directory, with a private `HOME`.
struct Installation {
    /// Removed by the guardian.
    directory: PathBuf,
    label: String,
    /// The job, as `launchctl` wants it.
    target: String,
    guardian: Option<Process>,
}

impl Installation {
    /// Not installed yet.
    fn new() -> Self {
        let user = Command::new("id").arg("-u").output().unwrap().stdout;
        let user = String::from_utf8(user).unwrap();
        // The usual directory is too long for the path of a socket.
        let directory = tempfile::Builder::new()
            .prefix("lda è & ")
            .tempdir_in("/private/tmp")
            .map(TempDir::keep)
            .unwrap();
        let name = directory.file_name().unwrap().to_str().unwrap();
        let label = format!(
            concat!(test_jobs!(), "{}"),
            name.rsplit(' ').next().unwrap()
        );
        let target = format!("gui/{}/{label}", user.trim());
        let mut guardian = Command::new("/bin/sh");
        guardian
            .args(["-c", GUARDIAN, "guardian", &target])
            .arg(&directory);
        let installation = Self {
            guardian: Some(Process::spawn(&mut guardian)),
            directory,
            label,
            target,
        };
        fs::create_dir_all(installation.data()).unwrap();
        fs::create_dir(installation.temporary()).unwrap();
        installation.configure("");
        installation.build(&installation.bundle());
        installation
    }

    /// Installed and stopped.
    fn stopped() -> Self {
        let installation = Self::new();
        installation.run(&["service", "install"]).assert(0, "");
        installation.run(&["service", "stop"]).assert(0, "");
        fs::remove_file(installation.log_file()).unwrap();
        installation
    }

    fn bundle(&self) -> PathBuf {
        self.directory.join("LocalDictAI.app")
    }

    fn build(&self, bundle: &Path) {
        let programs = bundle.join("Contents/MacOS");
        fs::create_dir_all(&programs).unwrap();
        fs::copy(cli_program(), programs.join("local-dict-ai")).unwrap();
        self.replace_daemon(bundle, &format!("exec '{DAEMON}' \"$@\""));
    }

    /// The daemon will be these lines of shell.
    fn replace_daemon(&self, bundle: &Path, script: &str) {
        let program = bundle.join("Contents/MacOS/local-dict-ai-daemon");
        let home = self.home();
        let script = format!(
            "#!/bin/sh\nexport HOME='{}'\nunset LOCAL_DICT_AI_HOME LOCAL_DICT_AI_LOG\n{script}\n",
            home.display()
        );
        // Not over the old one, which a shell may still be reading.
        let _ = fs::remove_file(&program);
        fs::write(&program, script).unwrap();
        fs::set_permissions(&program, Permissions::from_mode(0o755)).unwrap();
    }

    fn home(&self) -> PathBuf {
        self.directory.join("home")
    }

    fn temporary(&self) -> PathBuf {
        self.directory.join("tmp")
    }

    fn data(&self) -> PathBuf {
        self.home()
            .join("Library/Application Support/local-dict-ai")
    }

    fn log_file(&self) -> PathBuf {
        self.home().join("Library/Logs/local-dict-ai/daemon.log")
    }

    fn plist(&self) -> PathBuf {
        let name = format!("{}.plist", self.label);
        self.home().join("Library/LaunchAgents").join(name)
    }

    fn configure(&self, lines: &str) {
        let text = format!("model = '/models/scripted.gguf'\n{lines}\n");
        fs::write(self.data().join("config.toml"), text).unwrap();
    }

    /// The only way to run `local-dict-ai` here: with the home and the job of
    /// the test.
    fn cli_in(&self, bundle: &Path, arguments: &[&str]) -> Command {
        let mut command = Command::new(bundle.join("Contents/MacOS/local-dict-ai"));
        command
            .env("HOME", self.home())
            .env("TMPDIR", self.temporary())
            .env("LOCAL_DICT_AI_LAUNCHD_LABEL", &self.label)
            .env_remove("LOCAL_DICT_AI_HOME")
            .args(arguments);
        command
    }

    fn cli(&self, arguments: &[&str]) -> Command {
        self.cli_in(&self.bundle(), arguments)
    }

    fn run(&self, arguments: &[&str]) -> Finished {
        Process::spawn(&mut self.cli(arguments)).finish()
    }

    /// What launchd knows about the job, if it is loaded.
    fn job(&self) -> Option<String> {
        let mut print = Command::new("launchctl");
        let output = Process::spawn(print.args(["print", &self.target])).finish();
        (output.code == Some(0)).then_some(output.stdout)
    }

    /// The process of the daemon.
    fn daemon(&self) -> Option<u32> {
        let job = self.job()?;
        let id = job.lines().find_map(|line| line.strip_prefix("\tpid = "))?;
        Some(id.parse().unwrap())
    }

    /// How many daemons got as far as listening.
    fn listened(&self) -> usize {
        let log = fs::read_to_string(self.log_file()).unwrap_or_default();
        log.matches("] listening").count()
    }
}

impl Drop for Installation {
    /// Also after a failure. Must not panic.
    fn drop(&mut self) {
        if let Some(guardian) = self.guardian.take() {
            guardian.release();
        }
    }
}

fn is_running(process: u32) -> bool {
    let mut ps = Command::new("ps");
    ps.args(["-p", &process.to_string()])
        .stdout(std::process::Stdio::null());
    start(&mut ps).wait().unwrap().success()
}

/// Not a test: what the copies of this program execute. Does nothing otherwise.
#[test]
fn child() {
    if std::env::var(ROLE).as_deref() != Ok("other version") {
        return;
    }
    let paths = ldict_ipc::paths::Paths::from_env().unwrap();
    let mut listener = NativeTransport::new(&paths.data).bind().unwrap();
    loop {
        let mut connection = listener.accept().unwrap();
        let count = connection.reader.read(&mut [0; 4096]).unwrap();
        if count > 0 {
            let _ = connection.writer.write_all(b"{\"v\":999,\"body\":{}}\n");
        }
    }
}

/// With a `launchctl` that only takes note.
#[test]
fn guardian_removes_only_the_jobs_of_its_test() {
    let label = "local.local-dict-ai.test.a";
    let target = format!("gui/501/{label}");
    let derived = format!("{label}.12--request-microphone");
    let others = "1\t0\tlocal.local-dict-ai.daemon\n2\t0\tlocal.local-dict-ai.test.ab\n";
    for (target, list, removed) in [
        (&*target, String::new(), vec![&*target]),
        (&target, others.into(), vec![&target]),
        (
            &target,
            format!("{others}3\t0\t{derived}\n"),
            vec![&target, &*format!("gui/501/{derived}")],
        ),
        ("gui/501/", String::new(), vec![]),
        ("gui/501/local.local-dict-ai.daemon", others.into(), vec![]),
        ("", String::new(), vec![]),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let path = |name: &str| directory.path().join(name);
        fs::write(path("list"), list).unwrap();
        fs::write(
            path("launchctl"),
            "#!/bin/sh\ncd \"${0%/*}\"\necho \"$*\" >> calls\n\
             case $1 in list) cat list ;; print) exit 113 ;; esac\n",
        )
        .unwrap();
        fs::set_permissions(path("launchctl"), Permissions::from_mode(0o755)).unwrap();
        fs::create_dir(path("files")).unwrap();
        let mut guardian = Command::new("/bin/sh");
        guardian
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", directory.path().display()),
            )
            .args(["-c", GUARDIAN, "guardian", target])
            .arg(path("files"));
        Process::spawn(&mut guardian).release();
        let calls = fs::read_to_string(path("calls")).unwrap();
        let bootout = calls
            .lines()
            .filter_map(|call| call.strip_prefix("bootout "));
        assert_eq!(bootout.collect::<Vec<_>>(), removed, "{target:?}: {calls}");
        let kill = calls.lines().filter(|call| call.starts_with("kill"));
        assert_eq!(kill.count(), removed.len());
        assert!(!path("files").exists());
    }
}

#[test]
#[ignore = "loads jobs into launchd: run it on purpose"]
fn install_suggests_a_model_until_there_is_one() {
    let installation = Installation::new();
    let data = installation.data();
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
#[ignore = "loads jobs into launchd: run it on purpose"]
fn install_can_be_repeated_and_uninstall_leaves_the_data() {
    let installation = Installation::new();
    installation.run(&["service", "install"]).assert(0, "");
    let daemon = installation.daemon().unwrap();
    let plist = fs::read(installation.plist()).unwrap();
    installation.run(&["service", "install"]).assert(0, "");
    assert_eq!(installation.daemon(), Some(daemon));
    assert_eq!(installation.listened(), 1);

    // Stopped, it is started.
    installation.run(&["service", "stop"]).assert(0, "");
    installation.run(&["service", "install"]).assert(0, "");
    assert_eq!(installation.listened(), 2);

    // From another version: the file is brought up to date, and used.
    let older = String::from_utf8(plist.clone()).unwrap();
    let older = older.replace("<integer>1</integer>", "<integer>2</integer>");
    fs::write(installation.plist(), older).unwrap();
    installation.run(&["service", "install"]).assert(0, "");
    assert_eq!(fs::read(installation.plist()).unwrap(), plist);
    assert_eq!(installation.listened(), 3);

    // Moved, and called through a link: the daemon is the one of the new place.
    let elsewhere = installation.directory.join("moved/LocalDictAI.app");
    installation.build(&elsewhere);
    let link = installation.directory.join("link");
    std::os::unix::fs::symlink(&elsewhere, &link).unwrap();
    let mut install = installation.cli_in(&link, &["service", "install"]);
    Process::spawn(&mut install).finish().assert(0, "");
    let program = elsewhere.join("Contents/MacOS/local-dict-ai-daemon");
    let program = format!("\tprogram = {}\n", program.display());
    assert!(installation.job().unwrap().contains(&program));
    assert_eq!(installation.run(&["status"]).code, Some(0));

    let daemon = installation.daemon().unwrap();
    for _ in 0..2 {
        installation.run(&["service", "uninstall"]).assert(0, "");
        assert_eq!(installation.job(), None);
        assert!(!is_running(daemon));
        assert!(!installation.plist().exists());
    }
    assert!(installation.data().join("config.toml").exists());
    assert!(installation.log_file().exists());
    assert!(elsewhere.exists());
}

#[test]
#[ignore = "loads jobs into launchd: run it on purpose"]
fn without_installation_nothing_starts() {
    let installation = Installation::new();
    let install = installation.bundle().join("Contents/MacOS/local-dict-ai");
    let install = format!("run \"{}\" service install\n", install.display());
    for arguments in [
        &["listen"][..],
        &["devices", "list"],
        &["models", "list"],
        &["service", "start"],
        &["service", "restart"],
    ] {
        let finished = installation.run(arguments);
        finished.assert(3, "");
        assert!(finished.stderr.contains("not installed"), "{finished:?}");
        assert!(finished.stderr.ends_with(&install), "{finished:?}");
    }
    installation.run(&["service", "stop"]).assert(0, "");

    // Outside a bundle there is nothing to install.
    let bare = installation.directory.join("bare");
    installation.build(&bare);
    for (code, arguments) in [(2, ["service", "install"]), (3, ["models", "list"])] {
        let finished = Process::spawn(&mut installation.cli_in(&bare, &arguments)).finish();
        finished.assert(code, "");
        let advice = "run scripts/macos/bundle.sh install\n";
        assert!(finished.stderr.ends_with(advice), "{finished:?}");
    }
    assert_eq!(installation.job(), None);
    assert!(!installation.plist().exists());
    assert!(!installation.log_file().exists());
}

#[test]
#[ignore = "loads jobs into launchd: run it on purpose"]
fn stdout_pipe_reaches_eof_after_autostart() {
    // The daemon is not a scripted one: it must not be asked for a microphone
    // that may exist.
    for arguments in [
        &["models", "list"][..],
        &["models", "pull", "no-such-model"],
        &["devices", "list"],
        &["listen", "--device", "no-such-microphone"],
    ] {
        let installation = Installation::stopped();
        // Reads stdout and stderr to the end.
        let finished = installation.run(arguments);
        // Whatever the answer, there was one.
        assert_ne!(finished.code, Some(3), "{finished:?}");
        // It is still running, so it does not hold them.
        assert!(installation.daemon().is_some());
        assert_eq!(installation.run(&["status"]).code, Some(0));
        assert_eq!(installation.listened(), 1);
    }
}

#[test]
#[ignore = "loads jobs into launchd: run it on purpose"]
fn n_simultaneous_autostarts_one_daemon() {
    let installation = Installation::stopped();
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
        assert_eq!(installation.listened(), round);
        // Killed or stopped, the next command starts another.
        let daemon = installation.daemon().unwrap();
        if round % 2 == 0 {
            signal("-KILL", daemon);
            eventually("the end of the daemon", || installation.daemon().is_none());
        } else {
            installation.run(&["service", "stop"]).assert(0, "");
        }
        assert!(!is_running(daemon));
    }
}

/// The daemon that launchd reports as running may be about to end.
#[test]
#[ignore = "loads jobs into launchd: run it on purpose"]
fn autostart_during_a_shutdown_starts_another_daemon() {
    let installation = Installation::stopped();
    // Does not listen, and ends in its own time.
    let started = installation.home().join("started");
    let daemon = format!(": > '{}'\nsleep 0.5", started.display());
    installation.replace_daemon(&installation.bundle(), &daemon);
    let launch = Command::new("launchctl")
        .args(["kickstart", &installation.target])
        .status();
    assert!(launch.unwrap().success());
    eventually("the first daemon", || started.exists());
    let ending = installation.daemon().unwrap();
    installation.build(&installation.bundle());
    let finished = installation.run(&["models", "list"]);
    assert_eq!(finished.code, Some(0), "{finished:?}");
    assert_ne!(installation.daemon().unwrap(), ending);
}

#[test]
#[ignore = "loads jobs into launchd: run it on purpose"]
fn daemon_that_ends_at_once_exits_3_with_the_reason() {
    let installation = Installation::stopped();
    installation.configure("silense_ms = 700");
    let log = installation.log_file();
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
        let log = log.to_str().unwrap();
        assert!(finished.stderr.contains(log), "{finished:?}");
    }
    assert_eq!(installation.daemon(), None);
}

#[test]
#[ignore = "loads jobs into launchd: run it on purpose"]
fn missing_program_is_an_error_until_installed_again() {
    let installation = Installation::stopped();
    fs::remove_file(
        installation
            .bundle()
            .join("Contents/MacOS/local-dict-ai-daemon"),
    )
    .unwrap();
    let finished = installation.run(&["models", "list"]);
    finished.assert(3, "");
    assert!(finished.stderr.contains("EX_CONFIG"), "{finished:?}");

    // launchd may wait for minutes before trying again.
    installation.build(&installation.bundle());
    installation.run(&["service", "install"]).assert(0, "");
    assert_eq!(installation.run(&["models", "list"]).code, Some(0));
}

#[test]
#[ignore = "loads jobs into launchd: run it on purpose"]
fn only_some_commands_start_the_daemon() {
    let installation = Installation::stopped();
    for arguments in [
        &["status"][..],
        &["stop"],
        &["cancel"],
        &["listen", "--no-start"],
        &["devices", "list", "--no-start"],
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
    let elsewhere = installation.directory.join("elsewhere");
    let mut list = installation.cli(&["models", "list"]);
    let finished = Process::spawn(list.env("LOCAL_DICT_AI_HOME", &elsewhere)).finish();
    finished.assert(3, "");
    assert!(
        finished.stderr.contains("LOCAL_DICT_AI_HOME"),
        "{finished:?}"
    );
    // Nobody has ever started.
    assert_eq!(installation.daemon(), None);
    assert!(!installation.log_file().exists());
}

#[test]
#[ignore = "loads jobs into launchd: run it on purpose"]
fn start_stop_and_restart() {
    let installation = Installation::stopped();
    let service = |command| {
        let finished = installation.run(&["service", command]);
        finished.assert(0, "");
        assert_eq!(finished.stderr, "");
        installation.daemon()
    };
    let first = service("start").unwrap();
    assert_eq!(service("start"), Some(first));
    let second = service("restart").unwrap();
    assert_ne!(second, first);
    assert_eq!(service("stop"), None);
    // It has already ended when `stop` returns.
    assert!(!is_running(second));
    assert_eq!(service("stop"), None);
    assert!(service("restart").is_some());
    assert_eq!(installation.listened(), 3);
}

#[test]
#[ignore = "loads jobs into launchd: run it on purpose"]
fn stop_ends_the_session_with_its_text() {
    let installation = Installation::stopped();
    let script = json!({
        "sessions": [{"steps": dictation(1, &[])}],
        "decodes": [{"text": "Uno."}],
    });
    let file = installation.home().join("script");
    fs::write(&file, script.to_string()).unwrap();
    // The end of stdin would stop it: a FIFO open for writing does not end.
    let daemon = format!(
        "mkfifo \"$HOME/in\"\nexec '{}' --script \"$HOME/script\" 0<> \"$HOME/in\"",
        env!("CARGO_BIN_EXE_local-dict-ai-daemon")
    );
    installation.replace_daemon(&installation.bundle(), &daemon);
    let listen = Process::spawn(&mut installation.cli(&["listen", "--format", "jsonl"]));
    listen.event("segment");
    installation.run(&["service", "stop"]).assert(0, "");
    let listen = listen.finish();
    assert_eq!(listen.code, Some(70));
    assert_eq!(listen.events().pop().unwrap()["text"], "Uno.");
}

#[test]
#[ignore = "loads jobs into launchd: run it on purpose"]
fn hung_daemon_is_terminated() {
    let installation = Installation::stopped();
    installation.run(&["service", "start"]).assert(0, "");
    for command in ["restart", "stop"] {
        let daemon = installation.daemon().unwrap();
        signal("-STOP", daemon);
        let finished = installation.run(&["service", command]);
        finished.assert(0, "");
        assert!(finished.stderr.contains("terminated"), "{finished:?}");
        assert!(!is_running(daemon));
    }
    assert_eq!(installation.daemon(), None);

    installation.run(&["service", "start"]).assert(0, "");
    let daemon = installation.daemon().unwrap();
    signal("-STOP", daemon);
    installation.run(&["service", "uninstall"]).assert(0, "");
    assert!(!is_running(daemon));
}

#[test]
#[ignore = "loads jobs into launchd: run it on purpose"]
fn restart_works_against_older_protocol() {
    let installation = Installation::stopped();
    let program = std::env::current_exe().unwrap();
    let daemon = format!(
        "export {ROLE}='other version'\nexec '{}' --exact service::child",
        program.display()
    );
    installation.replace_daemon(&installation.bundle(), &daemon);
    let finished = installation.run(&["models", "list"]);
    finished.assert(3, "");
    assert!(finished.stderr.contains("999"), "{finished:?}");
    let other = installation.daemon().unwrap();
    installation.build(&installation.bundle());
    // It is running, whatever it speaks.
    installation.run(&["service", "start"]).assert(0, "");
    assert_eq!(installation.daemon(), Some(other));
    installation.run(&["service", "restart"]).assert(0, "");
    assert!(!is_running(other));
    assert_eq!(installation.run(&["models", "list"]).code, Some(0));
}

/// Instead of macOS, the file `permission` tells the permission to new
/// processes. The daemon goes on seeing the one with which it was started, and
/// who asks goes on waiting, as on macOS 26.
const SUBSTITUTE: &str = r#"
case "$1" in
    "") ;;
    --microphone-permission) cat "$HOME/permission"; exit ;;
    --request-microphone) echo asked >> "$HOME/asked"; exec sleep 600 ;;
    *) exec "$DAEMON" "$@" ;;
esac
[ -p "$HOME/in" ] || mkfifo "$HOME/in"
# The end of stdin would stop it: a FIFO open for writing does not end.
exec "$DAEMON" --script "$HOME/$(cat "$HOME/permission")" 0<> "$HOME/in"
"#;

impl Installation {
    /// Installed and running, with all that dictation needs but, maybe, the
    /// permission.
    fn with_permission(permission: &str) -> Self {
        let installation = Self::new();
        let model = installation.home().join("model.gguf");
        fs::write(&model, "").unwrap();
        let configuration = format!("model = '{}'\n", model.display());
        fs::write(installation.data().join("config.toml"), configuration).unwrap();
        for permission in ["authorized", "denied", "not determined"] {
            let script = json!({"sessions": [{}], "permission": permission});
            fs::write(installation.home().join(permission), script.to_string()).unwrap();
        }
        installation.decide(permission);
        let daemon = format!("DAEMON='{DAEMON}'\n{SUBSTITUTE}");
        installation.replace_daemon(&installation.bundle(), &daemon);
        installation.run(&["service", "install"]).assert(0, "");
        installation
    }

    /// The user does, or has done.
    fn decide(&self, permission: &str) {
        // In one step: somebody may be reading it.
        let file = self.home().join("next");
        fs::write(&file, permission).unwrap();
        fs::rename(file, self.home().join("permission")).unwrap();
    }

    /// How many times the user has been asked.
    fn asked(&self) -> usize {
        let asked = fs::read_to_string(self.home().join("asked")).unwrap_or_default();
        asked.lines().count()
    }

    /// Runs `local-dict-ai` in a terminal of its own, whose keyboard is its
    /// stdin.
    fn in_terminal(&self, arguments: &[&str]) -> Process {
        let client = self.cli(arguments);
        let mut script = Command::new("/usr/bin/script");
        script.args(["-q", "/dev/null"]).arg(client.get_program());
        script.args(client.get_args());
        for (name, value) in client.get_envs() {
            match value {
                Some(value) => script.env(name, value),
                None => script.env_remove(name),
            };
        }
        Process::spawn(&mut script)
    }

    /// The exit code of `doctor` and its checks.
    fn examine(&self, bundle: &Path) -> (i32, Value) {
        let mut doctor = self.cli_in(bundle, &["doctor", "--format", "json"]);
        let finished = Process::spawn(&mut doctor).finish();
        assert_eq!(finished.stderr, "");
        let mut report: Value = serde_json::from_str(&finished.stdout).unwrap();
        (finished.code.unwrap(), report["checks"].take())
    }

    /// Of what `doctor` has started.
    fn assert_nothing_left(&self) {
        let mut list = Command::new("launchctl");
        let list = Process::spawn(list.arg("list")).finish();
        assert!(!list.stdout.contains(&format!("{}.", self.label)));
        assert_eq!(fs::read_dir(self.temporary()).unwrap().count(), 0);
    }
}

#[track_caller]
fn assert_check(checks: &Value, name: &str, status: &str, message: &str, remedy: &str) {
    let mut all = checks.as_array().unwrap().iter();
    let check = all.find(|check| check["check"] == name).unwrap();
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
}

#[test]
#[ignore = "loads jobs into launchd: run it on purpose"]
fn doctor_changes_nothing() {
    let installation = Installation::with_permission("authorized");
    let program = installation
        .bundle()
        .join("Contents/MacOS/local-dict-ai-daemon");
    let program = program.to_str().unwrap();
    let (daemon, job) = (installation.daemon(), installation.job());
    let (code, checks) = installation.examine(&installation.bundle());
    assert_eq!(code, 0, "{checks}");
    assert_check(&checks, "daemon", "ok", "running", "");
    assert_check(&checks, "autostart", "ok", program, "");
    assert_check(&checks, "permission", "ok", "authorized", "");
    assert_eq!((installation.daemon(), installation.job()), (daemon, job));

    // Stopped, it stays so, and the permission is the one of the bundle.
    installation.run(&["service", "stop"]).assert(0, "");
    let (code, checks) = installation.examine(&installation.bundle());
    // The one of this test has no microphone, unless it follows a script.
    assert_ne!(code, 3, "{checks}");
    assert_check(
        &checks,
        "daemon",
        "warning",
        "not running",
        "local-dict-ai service start",
    );
    assert_check(&checks, "autostart", "ok", program, "");
    assert_check(&checks, "permission", "ok", "authorized", "");
    assert_eq!(installation.daemon(), None);
    assert_eq!(installation.listened(), 1);
    assert_eq!(installation.asked(), 0);
    installation.assert_nothing_left();
}

#[test]
#[ignore = "loads jobs into launchd: run it on purpose"]
fn doctor_tells_what_is_wrong_with_the_installation() {
    let installation = Installation::with_permission("authorized");
    let bundle = installation.bundle();
    let install = |bundle: &Path| {
        let program = bundle.join("Contents/MacOS/local-dict-ai");
        format!("run \"{}\" service install", program.display())
    };

    let elsewhere = installation.directory.join("moved/LocalDictAI.app");
    installation.build(&elsewhere);
    let (code, checks) = installation.examine(&elsewhere);
    assert_eq!(code, 0, "{checks}");
    let installed = bundle.join("Contents/MacOS/local-dict-ai-daemon");
    let installed = installed.to_str().unwrap();
    assert_check(
        &checks,
        "autostart",
        "warning",
        installed,
        &install(&elsewhere),
    );

    // Disabled by the user, for example.
    installation.run(&["service", "stop"]).assert(0, "");
    let mut bootout = Command::new("launchctl");
    let bootout = Process::spawn(bootout.args(["bootout", &installation.target])).finish();
    assert_eq!(bootout.code, Some(0), "{bootout:?}");
    eventually("the end of the job", || installation.job().is_none());
    let (code, checks) = installation.examine(&bundle);
    assert_eq!(code, 3, "{checks}");
    assert_check(
        &checks,
        "daemon",
        "problem",
        "not installed",
        &install(&bundle),
    );
    assert_check(
        &checks,
        "autostart",
        "warning",
        "did not load",
        "Login Items",
    );
    assert_check(&checks, "permission", "unknown", "not installed", "");

    installation.run(&["service", "install"]).assert(0, "");
    installation.run(&["service", "stop"]).assert(0, "");
    fs::remove_file(installed).unwrap();
    let (code, checks) = installation.examine(&bundle);
    assert_eq!(code, 3, "{checks}");
    assert_check(
        &checks,
        "daemon",
        "problem",
        "is missing",
        &install(&bundle),
    );
    assert_check(
        &checks,
        "autostart",
        "warning",
        "is missing",
        &install(&bundle),
    );

    installation.run(&["service", "uninstall"]).assert(0, "");
    let (code, checks) = installation.examine(&bundle);
    assert_eq!(code, 3, "{checks}");
    assert_check(
        &checks,
        "autostart",
        "warning",
        "not installed",
        &install(&bundle),
    );
    assert_eq!(installation.job(), None);
    installation.assert_nothing_left();
}

#[test]
#[ignore = "loads jobs into launchd: run it on purpose"]
fn consent_during_doctor_restarts_the_daemon() {
    let installation = Installation::with_permission("not determined");
    let before = installation.daemon();
    let doctor = installation.in_terminal(&["doctor"]);
    eventually("the request", || installation.asked() == 1);
    installation.decide("authorized");
    let doctor = doctor.finish();
    assert_eq!(doctor.code, Some(0), "{doctor:?}");
    assert!(doctor.stdout.contains("macOS is asking"), "{doctor:?}");
    assert!(
        doctor
            .stdout
            .contains("ok       permission      authorized"),
        "{doctor:?}"
    );
    assert_ne!(installation.daemon(), before);
    assert_eq!(installation.asked(), 1);
    installation.assert_nothing_left();
    // Not asked again.
    let doctor = installation.in_terminal(&["doctor"]).finish();
    assert_eq!(doctor.code, Some(0), "{doctor:?}");
    assert_eq!(installation.asked(), 1);
}

#[test]
#[ignore = "loads jobs into launchd: run it on purpose"]
fn refusal_during_doctor_exits_5_and_tells_where_to_change_it() {
    let installation = Installation::with_permission("not determined");
    let before = installation.daemon();
    let doctor = installation.in_terminal(&["doctor"]);
    eventually("the request", || installation.asked() == 1);
    installation.decide("denied");
    let doctor = doctor.finish();
    assert_eq!(doctor.code, Some(5), "{doctor:?}");
    assert!(
        doctor.stdout.contains("PROBLEM  permission      denied"),
        "{doctor:?}"
    );
    assert!(doctor.stdout.contains("System Settings"), "{doctor:?}");
    assert_eq!(installation.daemon(), before);
    installation.assert_nothing_left();
}

#[test]
#[ignore = "loads jobs into launchd: run it on purpose"]
fn doctor_interrupted_during_the_request_leaves_nothing() {
    let installation = Installation::with_permission("not determined");
    let mut doctor = installation.in_terminal(&["doctor"]);
    eventually("the request", || installation.asked() == 1);
    doctor.stdin.as_mut().unwrap().write_all(b"\x03").unwrap();
    let doctor = doctor.finish();
    assert_eq!(doctor.code, Some(130), "{doctor:?}");
    installation.assert_nothing_left();
}

#[test]
#[ignore = "loads jobs into launchd: run it on purpose"]
fn request_that_cannot_be_made_is_reported() {
    let installation = Installation::with_permission("not determined");
    let daemon = SUBSTITUTE.replace("exec sleep 600", "echo broken bundle; exit 1");
    let daemon = format!("DAEMON='{DAEMON}'\n{daemon}");
    installation.replace_daemon(&installation.bundle(), &daemon);
    let doctor = installation.in_terminal(&["doctor"]).finish();
    assert_eq!(doctor.code, Some(5), "{doctor:?}");
    assert!(doctor.stdout.contains("broken bundle"), "{doctor:?}");
    assert!(doctor.stdout.contains("PROBLEM  permission"), "{doctor:?}");
    installation.assert_nothing_left();
}

#[test]
#[ignore = "loads jobs into launchd: run it on purpose"]
fn doctor_for_a_program_never_asks() {
    let installation = Installation::with_permission("not determined");
    for doctor in [
        installation.in_terminal(&["doctor", "--format", "json"]),
        Process::spawn(&mut installation.cli(&["doctor"])),
    ] {
        let doctor = doctor.finish();
        assert_eq!(doctor.code, Some(5), "{doctor:?}");
        assert!(
            doctor
                .stdout
                .contains("run `local-dict-ai doctor` in a terminal"),
            "{doctor:?}"
        );
    }
    assert_eq!(installation.asked(), 0);
    installation.assert_nothing_left();
}

/// The user agreed, but the daemon has not noticed.
#[test]
#[ignore = "loads jobs into launchd: run it on purpose"]
fn doctor_finds_a_daemon_older_than_the_permission() {
    let installation = Installation::with_permission("not determined");
    installation.decide("authorized");
    let (code, checks) = installation.examine(&installation.bundle());
    assert_eq!(code, 5, "{checks}");
    assert_check(
        &checks,
        "permission",
        "problem",
        "authorized, but",
        "local-dict-ai service restart",
    );
    installation.run(&["service", "restart"]).assert(0, "");
    let (code, checks) = installation.examine(&installation.bundle());
    assert_eq!(code, 0, "{checks}");
}

/// A release whose daemon is these lines of shell.
fn release(installation: &Installation, daemon: &str) -> Release {
    let directory = installation.directory.join("release");
    let _ = fs::remove_dir_all(&directory);
    let bundle = directory.join("LocalDictAI.app");
    installation.build(&bundle);
    installation.replace_daemon(&bundle, daemon);
    let label = &installation.label;
    let info = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>CFBundleIdentifier</key><string>{label}</string>
  <key>CFBundleExecutable</key><string>local-dict-ai-daemon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
</dict></plist>
"#
    );
    fs::write(bundle.join("Contents/Info.plist"), info).unwrap();
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/macos/bundle.sh");
    fs::copy(script, directory.join("bundle.sh")).unwrap();
    Release::new(&pack(&directory))
}

/// The lines of shell of the installed daemon.
fn installed_daemon(installation: &Installation) -> String {
    fs::read_to_string(
        installation
            .bundle()
            .join("Contents/MacOS/local-dict-ai-daemon"),
    )
    .unwrap()
}

#[test]
#[ignore = "loads jobs into launchd: run it on purpose"]
fn update_replaces_the_bundle_and_goes_back_if_it_does_not_start() {
    let installation = Installation::new();
    let update = |release: &Release| {
        let mut update = installation.cli(&["update"]);
        Process::spawn(release.offer(&mut update)).finish()
    };
    let working = |round| format!("# round {round}\nexec '{DAEMON}' \"$@\"");

    // Not installed: nothing is looked for.
    let finished = update(&Release::new(b""));
    finished.assert(3, "");
    assert!(finished.stderr.contains("service install"), "{finished:?}");

    installation.run(&["service", "install"]).assert(0, "");
    for round in 1..=2 {
        let old = installation.daemon().unwrap();
        let finished = update(&release(&installation, &working(round)));
        finished.assert(0, "updated to local-dict-ai 999.0.0\n");
        // From the second time on, for macOS it is still the same application.
        let warned = finished.stderr.contains("signed with another certificate");
        assert_eq!(warned, round == 1, "{finished:?}");
        assert!(!is_running(old));
        assert!(installed_daemon(&installation).contains(&format!("# round {round}\n")));
        assert_eq!(installation.run(&["status"]).code, Some(0));
    }

    let finished = update(&release(&installation, "exit 3"));
    finished.assert(70, "");
    assert!(
        finished.stderr.contains("the previous one is back"),
        "{finished:?}"
    );
    assert!(installed_daemon(&installation).contains("# round 2\n"));
    assert_eq!(installation.run(&["status"]).code, Some(0));
    assert!(!installation.directory.join("LocalDictAI.app.old").exists());
}
