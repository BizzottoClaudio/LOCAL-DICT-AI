//! On macOS the daemon is a job of launchd, which starts it from its bundle at
//! login and whenever a command needs it. macOS gives the microphone to who
//! starts a process, so it is never started in any other way.

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use ldict_ipc::paths::{HOME_VARIABLE, Paths};
use ldict_ipc::{BindError, NativeTransport};
use ldict_proto::ErrorKind;
use rustix::io::Errno;
use rustix::process::{Pid, geteuid, test_kill_process};

use super::{internal, start_if_needed};
use crate::arguments::ServiceCommand;
use crate::diagnose;
use crate::link::{self, Failure};

/// Name of the job, and identifier of the bundle.
const LABEL: &str = "local.ldict.daemon";

/// Replaces [`LABEL`], for the tests.
const LABEL_VARIABLE: &str = "LDICT_LAUNCHD_LABEL";

/// How long `launchctl` can take. It waits for the throttle interval of the
/// job and, to remove it, for the end of the daemon, which has 5 seconds. If
/// the program could not be executed, it can wait for minutes.
const LAUNCHCTL_LIMIT: Duration = Duration::from_secs(10);

/// How long an orderly shutdown can take: twice the one of the daemon, which
/// has its own limits.
const PATIENCE: Duration = Duration::from_secs(5);

/// How long the system can take to end a process.
const TERMINATION: Duration = Duration::from_secs(5);

/// Between two looks at something that can only be polled.
const POLL_INTERVAL: Duration = Duration::from_millis(10);

pub fn run(command: ServiceCommand) -> Result<(), Failure> {
    // The installed daemon is not the one that the other commands would use.
    refuse_private_home(ErrorKind::Usage)?;
    let paths = link::paths()?;
    let transport = NativeTransport::new(&paths.data);
    let job = Job::new();
    match command {
        ServiceCommand::Install => {
            install(&job, &paths)?;
            start_if_needed(&transport, &paths)
        }
        ServiceCommand::Uninstall => uninstall(&job),
        ServiceCommand::Start => {
            job.check_loaded()?;
            start_if_needed(&transport, &paths)
        }
        ServiceCommand::Stop => stop(&job),
        ServiceCommand::Restart => {
            job.check_loaded()?;
            stop(&job)?;
            start_if_needed(&transport, &paths)
        }
    }
}

fn refuse_private_home(error_kind: ErrorKind) -> Result<(), Failure> {
    if env::var_os(HOME_VARIABLE).is_none() {
        return Ok(());
    }
    Err(Failure {
        error_kind,
        message: format!(
            "{HOME_VARIABLE} is set, but the installed daemon does not use that directory: \
             unset it, or start another daemon by hand"
        ),
    })
}

fn install(job: &Job, paths: &Paths) -> Result<(), Failure> {
    let program = daemon_in_bundle()?;
    let plist = job.plist(&program, &paths.logs)?;
    let file = job.file()?;
    let is_current = fs::read(&file).is_ok_and(|current| current == plist.as_bytes());
    // Without a process, loading it again costs nothing and clears whatever
    // prevents launchd from starting it.
    if is_current && job.process().is_some() {
        return Ok(());
    }
    job.unload()?;
    // The first one because launchd opens the output of the daemon there.
    for directory in [Some(&*paths.logs), file.parent()].into_iter().flatten() {
        fs::create_dir_all(directory)
            .map_err(|error| internal(format_args!("{}: {error}", directory.display())))?;
    }
    fs::write(&file, plist)
        .map_err(|error| internal(format_args!("{}: {error}", file.display())))?;
    // Starts it, too.
    job.load(&file)
}

fn uninstall(job: &Job) -> Result<(), Failure> {
    let file = job.file()?;
    // First, so that it is done even if the daemon does not stop.
    match fs::remove_file(&file) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            return Err(internal(format_args!("{}: {error}", file.display())));
        }
        _ => {}
    }
    job.unload()
}

/// The job stays loaded.
fn stop(job: &Job) -> Result<(), Failure> {
    let Some(process) = job.process() else {
        return Ok(());
    };
    // An error may only mean that it has just ended on its own.
    let _ = job.launchctl("kill", &["SIGTERM"]);
    if wait_until(PATIENCE, || !is_alive(process)) {
        return Ok(());
    }
    let outcome = job.launchctl("kill", &["SIGKILL"]);
    if wait_until(TERMINATION, || !is_alive(process)) {
        diagnose("the daemon did not react and was terminated");
        return Ok(());
    }
    let error = outcome.err().unwrap_or(io::ErrorKind::TimedOut.into());
    Err(internal(format_args!("cannot stop the daemon: {error}")))
}

/// The daemon that belongs to this program, which must be in a bundle.
fn daemon_in_bundle() -> Result<PathBuf, Failure> {
    let program = this_program()?;
    if !is_in_bundle(&program) {
        return Err(Failure {
            error_kind: ErrorKind::Usage,
            message: format!(
                "{} is not inside an application, and its daemon would use the microphone in the \
                 name of another one: run scripts/macos/bundle.sh install",
                program.display()
            ),
        });
    }
    Ok(program.with_file_name("ldictd"))
}

/// What installs the daemon, or loads it again.
fn install_command() -> Result<String, Failure> {
    let program = this_program()?;
    Ok(if is_in_bundle(&program) {
        format!("\"{}\" service install", program.display())
    } else {
        "scripts/macos/bundle.sh install".into()
    })
}

/// Where this program really is, whatever links led to it.
fn this_program() -> Result<PathBuf, Failure> {
    env::current_exe()
        .and_then(fs::canonicalize)
        .map_err(internal)
}

fn is_in_bundle(program: &Path) -> bool {
    program
        .parent()
        .and_then(Path::to_str)
        .is_some_and(|directory| directory.ends_with(".app/Contents/MacOS"))
}

/// A daemon started by launchd.
pub struct Launched {
    job: Job,
    process: Pid,
    /// It was running before being asked for: about to listen, or to end.
    found: bool,
}

/// Has launchd start the installed daemon, unless it is running.
pub fn launch() -> Result<Launched, Failure> {
    refuse_private_home(ErrorKind::DaemonUnreachable)?;
    let job = Job::new();
    job.check_loaded()?;
    let before = job.process();
    let started = job.launchctl("kickstart", &["-p"]).and_then(|output| {
        let id = output.trim().parse().ok().and_then(Pid::from_raw);
        id.ok_or_else(|| io::Error::other(format!("unexpected output: {output}")))
    });
    let process = match started {
        Ok(process) => process,
        Err(error) => {
            let outcome = job.outcome().unwrap_or_else(|| "never ended".into());
            return Err(Failure::unreachable(format!(
                "launchd does not start the daemon: {error}, {outcome}\nTo load it again: {}",
                install_command()?
            )));
        }
    };
    Ok(Launched {
        job,
        process,
        found: before == Some(process),
    })
}

impl Launched {
    pub fn id(&self) -> u32 {
        self.process.as_raw_nonzero().get().cast_unsigned()
    }

    /// How it ended, if it did.
    pub fn outcome(&self) -> Option<String> {
        if is_alive(self.process) {
            return None;
        }
        if self.found {
            return Some(BindError::AlreadyRunning.to_string());
        }
        Some(
            self.job
                .outcome()
                .unwrap_or_else(|| "unknown reason".into()),
        )
    }
}

/// The daemon as launchd knows it. It is loaded, whether it is running or not,
/// from the login or the installation on.
struct Job {
    label: String,
    /// The graphical session of this user, the only one with a microphone.
    domain: String,
}

impl Job {
    fn new() -> Self {
        Self {
            label: env::var(LABEL_VARIABLE).unwrap_or_else(|_| LABEL.into()),
            domain: format!("gui/{}", geteuid().as_raw()),
        }
    }

    /// Where launchd looks for it at login.
    fn file(&self) -> Result<PathBuf, Failure> {
        let home = env::var_os("HOME").ok_or_else(|| internal("HOME is not set"))?;
        let name = format!("{}.plist", self.label);
        Ok(Path::new(&home).join("Library/LaunchAgents").join(name))
    }

    /// The content of the [`file`](Self::file). `scripts/macos/bundle.sh`
    /// starts from it to run the daemon with other arguments.
    fn plist(&self, program: &Path, logs: &Path) -> Result<String, Failure> {
        let escaped = |path: &Path| {
            let path = path
                .to_str()
                .ok_or_else(|| internal(format_args!("not valid Unicode: {}", path.display())))?;
            let path = path.replace('&', "&amp;").replace('<', "&lt;");
            Ok::<_, Failure>(path.replace('>', "&gt;"))
        };
        let label = &self.label;
        let program = escaped(program)?;
        // What the daemon prints when it cannot write to its own log.
        let output = escaped(&logs.join("launchd.log"))?;
        Ok(format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>Label</key><string>{label}</string>
  <key>ProgramArguments</key><array><string>{program}</string></array>
  <key>AssociatedBundleIdentifiers</key><string>{label}</string>
  <key>LimitLoadToSessionType</key><string>Aqua</string>
  <key>RunAtLoad</key><true/>
  <!-- Default is 10: a restart right after a stop would wait that long. -->
  <key>ThrottleInterval</key><integer>1</integer>
  <!-- By default launchd limits CPU and I/O, and somebody is waiting. -->
  <key>ProcessType</key><string>Interactive</string>
  <key>StandardOutPath</key><string>{output}</string>
  <key>StandardErrorPath</key><string>{output}</string>
</dict></plist>
"#
        ))
    }

    fn load(&self, file: &Path) -> Result<(), Failure> {
        let mut command = Command::new("/bin/launchctl");
        command.args(["bootstrap", &self.domain]).arg(file);
        execute(&mut command)
            .map(drop)
            .map_err(|error| internal(format_args!("launchd refuses {}: {error}", file.display())))
    }

    /// Also stops the daemon: launchd itself terminates it if it does not
    /// react.
    fn unload(&self) -> Result<(), Failure> {
        if !self.is_loaded() {
            return Ok(());
        }
        let outcome = self.launchctl("bootout", &[]);
        if wait_until(LAUNCHCTL_LIMIT, || !self.is_loaded()) {
            return Ok(());
        }
        let error = outcome.err().unwrap_or(io::ErrorKind::TimedOut.into());
        Err(internal(format_args!(
            "launchd does not let go of {}: {error}",
            self.label
        )))
    }

    fn check_loaded(&self) -> Result<(), Failure> {
        if self.is_loaded() {
            return Ok(());
        }
        Err(Failure::unreachable(format!(
            "the daemon is not installed: run {}",
            install_command()?
        )))
    }

    fn is_loaded(&self) -> bool {
        self.launchctl("print", &[]).is_ok()
    }

    fn process(&self) -> Option<Pid> {
        Pid::from_raw(self.property("pid = ")?.parse().ok()?)
    }

    /// How the last process ended.
    fn outcome(&self) -> Option<String> {
        self.property("last ")
    }

    /// The rest of the line of the job that starts like this.
    fn property(&self, start: &str) -> Option<String> {
        let description = self.launchctl("print", &[]).ok()?;
        // Deeper lines belong to something else.
        let start = format!("\t{start}");
        let line = description
            .lines()
            .find_map(|line| line.strip_prefix(&start));
        line.map(Into::into)
    }

    fn launchctl(&self, command: &str, options: &[&str]) -> io::Result<String> {
        let target = format!("{}/{}", self.domain, self.label);
        execute(
            Command::new("/bin/launchctl")
                .arg(command)
                .args(options)
                .arg(target),
        )
    }
}

/// What the command prints. The error is what it says when it fails.
fn execute(command: &mut Command) -> io::Result<String> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    // It never prints more than what fits in a pipe.
    let mut ended = Ok(None);
    wait_until(LAUNCHCTL_LIMIT, || {
        ended = child.try_wait();
        !matches!(ended, Ok(None))
    });
    if ended?.is_none() {
        child.kill()?;
        child.wait()?;
        return Err(io::ErrorKind::TimedOut.into());
    }
    let Output {
        status,
        stdout,
        stderr,
    } = child.wait_with_output()?;
    if !status.success() {
        let message = String::from_utf8_lossy(&stderr);
        return Err(io::Error::other(message.trim().to_owned()));
    }
    Ok(String::from_utf8_lossy(&stdout).into_owned())
}

fn is_alive(process: Pid) -> bool {
    // For its first instants it is still a part of launchd, which refuses
    // signals: only this error says that there is no process.
    test_kill_process(process) != Err(Errno::SRCH)
}

/// Whether the condition came true in time.
fn wait_until(limit: Duration, mut condition: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    while !condition() {
        if start.elapsed() >= limit {
            return false;
        }
        thread::sleep(POLL_INTERVAL);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The installations made by earlier versions have this file: a difference
    /// would make `install` stop the daemon.
    #[test]
    fn plist_has_not_changed() {
        let job = Job {
            label: LABEL.into(),
            domain: "gui/501".into(),
        };
        let bundle = "/Users/a/Applications/LDict.app/Contents/MacOS/ldictd";
        let plist = job.plist(Path::new(bundle), Path::new("/Users/a/Library/Logs/ldict"));
        assert_eq!(plist.unwrap(), include_str!("installed.plist"));

        let plist = job.plist(Path::new("/a <b> & c/ldictd"), Path::new("/logs"));
        assert!(plist.unwrap().contains("/a &lt;b&gt; &amp; c/ldictd<"));
    }

    #[test]
    fn bundle_is_recognized_from_the_path() {
        for (path, expected) in [
            ("/Users/a b/LDict.app/Contents/MacOS/ldict", true),
            ("/repo/target/release/ldict", false),
            ("/LDict.app/Contents/MacOS/other/ldict", false),
        ] {
            assert_eq!(is_in_bundle(Path::new(path)), expected, "{path}");
        }
    }
}
