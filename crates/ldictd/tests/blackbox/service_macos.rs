//! `ldict service` and the daemon that the other commands start, with the real
//! launchd.
//!
//! Every test has its own bundle, its own home and its own job. launchd gives
//! the real home of the user to what it starts, so the program of the bundle is
//! a script, which moves to the one of the test before executing the daemon:
//! nothing can reach the data or the job of a daemon installed on this computer.
//!
//! They are ignored by default, and run by the CI: they load jobs into the
//! session of the user, and macOS may notify it.

use std::fs::{self, Permissions};
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use ldict_ipc::{NativeTransport, Transport};
use serde_json::json;
use tempfile::TempDir;

use crate::lifecycle::signal;
use crate::support::{Finished, Process, cli_program, dictation, eventually, start};

/// What a copy of this program has to do: see [`child`].
const ROLE: &str = "LDICT_TEST_ROLE";

/// Removes the job `$1`, and whatever it runs, when the test ends, however it
/// ends: that is when its stdin does.
const GUARDIAN: &str = r#"
trap '' HUP INT TERM
cat > /dev/null
launchctl kill SIGKILL "$1"
launchctl bootout "$1"
for _ in $(seq 500); do
    launchctl print "$1" > /dev/null || break
    sleep 0.02
done
rm -rf "$2"
"#;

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
            .prefix("ldict è & ")
            .tempdir_in("/private/tmp")
            .map(TempDir::keep)
            .unwrap();
        let name = directory.file_name().unwrap().to_str().unwrap();
        let label = format!("local.ldict.test.{}", name.rsplit(' ').next().unwrap());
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
        self.directory.join("LDict.app")
    }

    fn build(&self, bundle: &Path) {
        let programs = bundle.join("Contents/MacOS");
        fs::create_dir_all(&programs).unwrap();
        fs::copy(cli_program(), programs.join("ldict")).unwrap();
        self.replace_daemon(bundle, &format!("exec '{}'", env!("CARGO_BIN_EXE_ldictd")));
    }

    /// The daemon will be these lines of shell.
    fn replace_daemon(&self, bundle: &Path, script: &str) {
        let program = bundle.join("Contents/MacOS/ldictd");
        let home = self.home();
        let script = format!(
            "#!/bin/sh\nexport HOME='{}'\nunset LDICT_HOME LDICT_LOG\n{script}\n",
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

    fn data(&self) -> PathBuf {
        self.home().join("Library/Application Support/ldict")
    }

    fn log_file(&self) -> PathBuf {
        self.home().join("Library/Logs/ldict/ldictd.log")
    }

    fn plist(&self) -> PathBuf {
        let name = format!("{}.plist", self.label);
        self.home().join("Library/LaunchAgents").join(name)
    }

    fn configure(&self, lines: &str) {
        let text = format!("model = '/models/scripted.gguf'\n{lines}\n");
        fs::write(self.data().join("config.toml"), text).unwrap();
    }

    /// The only way to run `ldict` here: with the home and the job of the test.
    fn cli_in(&self, bundle: &Path, arguments: &[&str]) -> Command {
        let mut command = Command::new(bundle.join("Contents/MacOS/ldict"));
        command
            .env("HOME", self.home())
            .env("LDICT_LAUNCHD_LABEL", &self.label)
            .env_remove("LDICT_HOME")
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
    let elsewhere = installation.directory.join("moved/LDict.app");
    installation.build(&elsewhere);
    let link = installation.directory.join("link");
    std::os::unix::fs::symlink(&elsewhere, &link).unwrap();
    let mut install = installation.cli_in(&link, &["service", "install"]);
    Process::spawn(&mut install).finish().assert(0, "");
    let program = elsewhere.join("Contents/MacOS/ldictd");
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
    let install = installation.bundle().join("Contents/MacOS/ldict");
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
    fs::remove_file(installation.bundle().join("Contents/MacOS/ldictd")).unwrap();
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
        assert_eq!(finished.stderr, "ldict: the daemon is not running\n");
    }
    let elsewhere = installation.directory.join("elsewhere");
    let mut list = installation.cli(&["models", "list"]);
    let finished = Process::spawn(list.env("LDICT_HOME", &elsewhere)).finish();
    finished.assert(3, "");
    assert!(finished.stderr.contains("LDICT_HOME"), "{finished:?}");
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
        env!("CARGO_BIN_EXE_ldictd")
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
