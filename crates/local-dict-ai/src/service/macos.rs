//! On macOS the daemon is a job of launchd, which starts it from its bundle at
//! login and whenever a command needs it. macOS gives the microphone to who
//! starts a process, so it is never started in any other way.

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{self, Command, Output, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use ldict_ipc::paths::{HOME_VARIABLE, Paths};
use ldict_ipc::{BindError, NativeTransport};
use ldict_proto::names::{APPLICATION, CLI, DAEMON};
use ldict_proto::{Check, CheckName, CheckStatus, ErrorKind, Permission};
use rustix::io::Errno;
use rustix::process::{Pid, geteuid, test_kill_process};

use super::{internal, start_if_needed};
use crate::arguments::ServiceCommand;
use crate::diagnose;
use crate::link::{self, Failure};

/// Name of the job, and identifier of the bundle.
const LABEL: &str = "local.local-dict-ai.daemon";

/// Replaces [`LABEL`], for the tests.
const LABEL_VARIABLE: &str = "LOCAL_DICT_AI_LAUNCHD_LABEL";

/// How long `launchctl` can take. It waits for the throttle interval of the
/// job and, to remove it, for the end of the daemon, which has 5 seconds. If
/// the program could not be executed, it can wait for minutes.
const LAUNCHCTL_LIMIT: Duration = Duration::from_secs(10);

/// How long an orderly shutdown can take: twice the one of the daemon, which
/// has its own limits.
const PATIENCE: Duration = Duration::from_secs(5);

/// How long the system can take to end a process.
const TERMINATION: Duration = Duration::from_secs(5);

/// How long the user has to answer the request of macOS. The process that asks
/// gives up a little earlier.
const ANSWER_LIMIT: Duration = Duration::from_secs(130);

/// Between two looks at the permission, each of which starts a process.
const ANSWER_INTERVAL: Duration = Duration::from_secs(1);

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
    let plist = job.installed_plist(paths)?;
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

/// The daemon that belongs to this program.
pub fn daemon_program() -> Result<PathBuf, Failure> {
    Ok(this_program()?.with_file_name(DAEMON))
}

/// The same, which must be in a bundle.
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
    daemon_program()
}

/// The bundle of this program, whose daemon is installed.
pub fn installed_bundle() -> Result<PathBuf, Failure> {
    refuse_private_home(ErrorKind::Usage)?;
    let program = daemon_in_bundle()?;
    Job::new().check_loaded()?;
    let bundle = program.ancestors().nth(3);
    bundle
        .map(Path::to_owned)
        .ok_or_else(|| internal("no bundle"))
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

/// What it means that the daemon is not running.
pub fn stopped() -> Check {
    const NAME: CheckName = CheckName::Daemon;
    let problem = |message: String, remedy: String| {
        Check::problem(NAME, ErrorKind::DaemonUnreachable, message, remedy)
    };
    if let Err(failure) = refuse_private_home(ErrorKind::DaemonUnreachable) {
        return problem("not running".into(), failure.message);
    }
    match Job::new().program() {
        Ok(Some(program)) if program.exists() => Check::warning(
            NAME,
            format!("not running, but `{CLI} listen` starts it"),
            format!("to start it now, run `{CLI} service start`"),
        ),
        Ok(Some(program)) => problem(
            format!("not running, and {} is missing", program.display()),
            install_remedy(),
        ),
        Ok(None) => problem("not running, and not installed".into(), install_remedy()),
        Err(error) => Check::unknown(
            NAME,
            Some(ErrorKind::DaemonUnreachable),
            format!("not running, and launchd does not tell whether it is installed: {error}"),
        ),
    }
}

/// Whether the daemon of this program is the one that starts at login.
pub fn autostart(paths: &Paths) -> Check {
    const NAME: CheckName = CheckName::Autostart;
    if refuse_private_home(ErrorKind::Usage).is_err() {
        return Check::warning(
            NAME,
            format!("not for the directory of {HOME_VARIABLE}"),
            "start its daemon by hand",
        );
    }
    let job = Job::new();
    let program = match job.program() {
        Ok(program) => program,
        Err(error) => {
            return Check::unknown(NAME, None, format!("launchd does not tell: {error}"));
        }
    };
    // What will be executed at the next login, while `program` is now.
    let Some(plist) = job.file().ok().and_then(|file| fs::read(file).ok()) else {
        return Check::warning(NAME, "not installed", install_remedy());
    };
    let Some(program) = program else {
        return Check::warning(
            NAME,
            "installed, but launchd did not load it",
            format!(
                "in System Settings, General, Login Items & Extensions, allow {APPLICATION}; then {}",
                install_remedy()
            ),
        );
    };
    let program_ = program.display();
    if !program.exists() {
        return Check::warning(NAME, format!("{program_} is missing"), install_remedy());
    }
    // Outside a bundle this program has no daemon to install.
    match job.installed_plist(paths) {
        Ok(expected) if expected.as_bytes() != plist => Check::warning(
            NAME,
            format!("installed by another copy or version of {CLI}: {program_}"),
            format!("to use this one, {}", install_remedy()),
        ),
        _ => Check::ok(NAME, program_.to_string()),
    }
}

fn install_remedy() -> String {
    let command = install_command().unwrap_or_else(|_| format!("{CLI} service install"));
    format!("run {command}")
}

/// The permission of the daemon, given what the one that is running sees. If
/// that is not enough to dictate, a new process tells whether it is up to date.
pub fn permission(seen: Option<Check>) -> Check {
    const NAME: CheckName = CheckName::Permission;
    if let Some(seen) = &seen
        && seen.status == CheckStatus::Ok
    {
        return seen.clone();
    }
    match (current_permission(), seen) {
        (Ok(Permission::Authorized), Some(_)) => Check::problem(
            NAME,
            ErrorKind::MicNotDetermined,
            "authorized, but the daemon started before that and does not see it",
            format!("run `{CLI} service restart`"),
        ),
        (Ok(permission), _) => permission.check(),
        (Err(_), Some(seen)) => seen,
        (Err(failure), None) => {
            Check::unknown(NAME, Some(ErrorKind::MicUnavailable), failure.message)
        }
    }
}

/// What macOS answers to a new process of the installed bundle.
fn current_permission() -> Result<Permission, Failure> {
    let process = OneShot::start("--microphone-permission")?;
    if !wait_until(LAUNCHCTL_LIMIT, || process.has_ended()) {
        return Err(internal(format_args!(
            "the installed {DAEMON} does not tell the permission"
        )));
    }
    let output = process.output();
    let permission = output.lines().next().and_then(Permission::parse);
    permission.ok_or_else(|| {
        internal(format_args!(
            "the installed {DAEMON} does not tell the permission: {}",
            output.trim()
        ))
    })
}

/// Has macOS ask the user for the microphone, in the name of the installed
/// bundle. If they agree, restarts the daemon, which may not notice.
///
/// Nor does the process that asks, as seen on macOS 26: it goes on waiting. So
/// the answer is what new processes see.
pub fn request_microphone() -> Result<(), Failure> {
    let interrupted = Arc::new(AtomicBool::new(false));
    let same = interrupted.clone();
    // To stop the request and to clean up.
    ctrlc::set_handler(move || same.store(true, Ordering::SeqCst)).map_err(internal)?;

    let request = OneShot::start("--request-microphone")?;
    diagnose(format_args!(
        "macOS is asking to let {APPLICATION} use the microphone: answer within two minutes"
    ));
    let start = Instant::now();
    let permission = loop {
        // Before looking at the permission: the answer comes first.
        let is_last = request.has_ended() || start.elapsed() >= ANSWER_LIMIT;
        let permission = current_permission()?;
        if permission != Permission::NotDetermined {
            break permission;
        }
        if interrupted.load(Ordering::SeqCst) {
            return Err(Failure {
                error_kind: ErrorKind::Cancelled,
                message: "interrupted".into(),
            });
        }
        if is_last {
            return Err(internal(format_args!(
                "nobody answered the request, or macOS did not ask: {}",
                request.output().trim()
            )));
        }
        thread::sleep(ANSWER_INTERVAL);
    };
    drop(request);
    if permission == Permission::Authorized {
        run(ServiceCommand::Restart)?;
    }
    Ok(())
}

/// A process of the installed bundle that is not the daemon, but is started by
/// launchd in the same way. Started from here, it would use the microphone in
/// the name of the terminal. Dropping it ends it.
struct OneShot {
    job: Job,
    /// For the files that launchd needs.
    directory: PathBuf,
}

impl OneShot {
    fn start(argument: &str) -> Result<Self, Failure> {
        refuse_private_home(ErrorKind::MicUnavailable)?;
        let daemon = Job::new();
        daemon.check_loaded()?;
        let program = daemon.program().ok().flatten();
        let program = program.ok_or_else(|| internal("launchd does not tell the program"))?;
        let label = format!("{}.{}{argument}", daemon.label, process::id());
        let directory = env::temp_dir().join(&label);
        let failed = |error: io::Error| internal(format_args!("{}: {error}", directory.display()));
        fs::create_dir(&directory).map_err(failed)?;
        let job = Job { label, ..daemon };
        let file = directory.join("job.plist");
        let one_shot = Self { job, directory };
        let plist = one_shot
            .job
            .plist(&[&program, Path::new(argument)], &one_shot.output_file())?;
        fs::write(&file, plist).map_err(internal)?;
        one_shot.job.load(&file)?;
        Ok(one_shot)
    }

    fn output_file(&self) -> PathBuf {
        self.directory.join("output")
    }

    /// Both what it writes to stdout and to stderr.
    fn output(&self) -> String {
        let output = fs::read(self.output_file()).unwrap_or_default();
        String::from_utf8_lossy(&output).into_owned()
    }

    fn has_ended(&self) -> bool {
        let description = self.job.launchctl("print", &[]).unwrap_or_default();
        property(&description, "pid = ").is_none()
            && property(&description, "last ").is_some_and(|last| !last.contains("(never exited)"))
    }
}

impl Drop for OneShot {
    fn drop(&mut self) {
        // At worst something that has ended stays there until the logout.
        let _ = self.job.unload();
        let _ = fs::remove_dir_all(&self.directory);
    }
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
    /// The identifier of the bundle.
    bundle: String,
    /// The graphical session of this user, the only one with a microphone.
    domain: String,
}

impl Job {
    fn new() -> Self {
        // Without a label, launchd would act on the whole session of the user.
        let label = env::var(LABEL_VARIABLE).ok();
        let label = label.filter(|label| !label.is_empty());
        let label = label.unwrap_or_else(|| LABEL.into());
        Self {
            bundle: label.clone(),
            label,
            domain: format!("gui/{}", geteuid().as_raw()),
        }
    }

    /// Where launchd looks for it at login.
    fn file(&self) -> Result<PathBuf, Failure> {
        let home = env::var_os("HOME").ok_or_else(|| internal("HOME is not set"))?;
        let name = format!("{}.plist", self.label);
        Ok(Path::new(&home).join("Library/LaunchAgents").join(name))
    }

    /// The content that the [`file`](Self::file) has if the daemon of this
    /// program is installed.
    fn installed_plist(&self, paths: &Paths) -> Result<String, Failure> {
        // What the daemon prints when it cannot write to its own log.
        self.plist(&[&daemon_in_bundle()?], &paths.logs.join("launchd.log"))
    }

    fn plist(&self, command: &[&Path], output: &Path) -> Result<String, Failure> {
        let escaped = |path: &Path| {
            let path = path
                .to_str()
                .ok_or_else(|| internal(format_args!("not valid Unicode: {}", path.display())))?;
            let path = path.replace('&', "&amp;").replace('<', "&lt;");
            Ok::<_, Failure>(path.replace('>', "&gt;"))
        };
        let (label, bundle) = (&self.label, &self.bundle);
        let mut arguments = String::new();
        for argument in command {
            arguments += &format!("<string>{}</string>", escaped(argument)?);
        }
        let output = escaped(output)?;
        Ok(format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>Label</key><string>{label}</string>
  <key>ProgramArguments</key><array>{arguments}</array>
  <key>AssociatedBundleIdentifiers</key><string>{bundle}</string>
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

    /// What it executes. `None` if it is not loaded.
    ///
    /// # Errors
    ///
    /// If launchd does not answer.
    fn program(&self) -> io::Result<Option<PathBuf>> {
        match self.launchctl("print", &[]) {
            Ok(description) => Ok(property(&description, "program = ").map(Into::into)),
            Err(error) if error.kind() == io::ErrorKind::TimedOut => Err(error),
            Err(_) => Ok(None),
        }
    }

    fn process(&self) -> Option<Pid> {
        Pid::from_raw(self.property("pid = ")?.parse().ok()?)
    }

    /// How the last process ended.
    fn outcome(&self) -> Option<String> {
        self.property("last ")
    }

    fn property(&self, start: &str) -> Option<String> {
        property(&self.launchctl("print", &[]).ok()?, start)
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

/// The rest of the line that starts like this, in the description of a job.
fn property(description: &str, start: &str) -> Option<String> {
    // Deeper lines belong to something else.
    let start = format!("\t{start}");
    let line = description
        .lines()
        .find_map(|line| line.strip_prefix(&start));
    line.map(Into::into)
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
            bundle: LABEL.into(),
            domain: "gui/501".into(),
        };
        let program =
            Path::new("/Users/a/Applications/LocalDictAI.app/Contents/MacOS/local-dict-ai-daemon");
        let output = Path::new("/Users/a/Library/Logs/local-dict-ai/launchd.log");
        let plist = job.plist(&[program], output).unwrap();
        assert_eq!(plist, include_str!("installed.plist"));

        let command = [
            Path::new("/a <b> & c/local-dict-ai-daemon"),
            Path::new("--argument"),
        ];
        let plist = job.plist(&command, output).unwrap();
        assert!(plist.contains(
            "<string>/a &lt;b&gt; &amp; c/local-dict-ai-daemon</string><string>--argument<"
        ));
    }

    #[test]
    fn bundle_is_recognized_from_the_path() {
        for (path, expected) in [
            (
                "/Users/a b/LocalDictAI.app/Contents/MacOS/local-dict-ai",
                true,
            ),
            ("/repo/target/release/local-dict-ai", false),
            ("/LocalDictAI.app/Contents/MacOS/other/local-dict-ai", false),
        ] {
            assert_eq!(is_in_bundle(Path::new(path)), expected, "{path}");
        }
    }
}
