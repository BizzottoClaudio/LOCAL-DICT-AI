//! `local-dict-ai update`: replaces the installed programs with those of the
//! latest release on GitHub.
//!
//! Nothing is looked for unless this command is executed. What is installed
//! does not change until the whole package has been received and verified, and
//! comes back if the new daemon does not answer.

use std::fmt::Display;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use ldict_proto::names::CLI;
use ldict_proto::{ErrorKind, ExitCode, PullProgress, Reply, Request, UpdateReport, UpdateState};
use sha2::{Digest, Sha256};

use crate::arguments::ReportFormat;
use crate::link::{self, Failure, Start};
use crate::models::Meter;
use crate::service::internal;
use crate::{ask, fail, output_failed, print_report};

#[cfg(target_os = "macos")]
mod macos;
mod release;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "macos")]
use macos as system;
#[cfg(windows)]
use windows as system;

use release::{Package, Source, Version};
use system::Installation;

pub fn run(check: bool, format: ReportFormat) -> ExitCode {
    match update(check, format) {
        Ok(report) => print_report(&report, format, describe),
        Err(Interruption::Failure(failure)) => fail(&failure),
        Err(Interruption::Output(error)) => output_failed(&error),
    }
}

/// Why there is no report.
enum Interruption {
    Failure(Failure),
    /// Nobody reads the progress.
    Output(io::Error),
}

impl From<Failure> for Interruption {
    fn from(failure: Failure) -> Self {
        Self::Failure(failure)
    }
}

fn update(check: bool, format: ReportFormat) -> Result<UpdateReport, Interruption> {
    // The reasons why it cannot be done come before those that can pass.
    let installation = if check {
        None
    } else {
        Some(Installation::find()?)
    };
    let cancelled = Arc::new(AtomicBool::new(false));
    let same = cancelled.clone();
    ctrlc::set_handler(move || same.store(true, Ordering::SeqCst)).map_err(internal)?;
    let cancelled = || cancelled.load(Ordering::SeqCst);

    let installed = Version::installed();
    let source = Source::from_env()?;
    let release = source.latest(&cancelled)?;
    let report = |state, installed: Version| UpdateReport {
        state,
        installed: installed.to_string(),
        latest: release.version.to_string(),
    };
    if release.version <= installed {
        return Ok(report(UpdateState::UpToDate, installed));
    }
    let package = release.package()?;
    let Some(installation) = installation else {
        return Ok(report(UpdateState::Available, installed));
    };

    refuse_during_a_session()?;
    let staging = Staging::new(&link::paths()?.data)?;
    download(
        &source,
        release.version,
        package,
        &staging,
        format,
        &cancelled,
    )?;
    staging.unpack()?;
    refuse_during_a_session()?;
    if cancelled() {
        return Err(cancellation().into());
    }
    // From here on it is not interrupted any more.
    installation.replace(&staging.contents())?;
    Ok(report(UpdateState::Updated, release.version))
}

fn describe(report: &UpdateReport) -> String {
    let UpdateReport {
        state,
        installed,
        latest,
    } = report;
    match state {
        UpdateState::UpToDate => format!("{CLI} {installed} is up to date"),
        UpdateState::Available => {
            format!("{CLI} {latest} is available, {installed} is installed: run `{CLI} update`")
        }
        UpdateState::Updated => format!("updated to {CLI} {installed}"),
    }
}

/// The update stops the daemon, and with it whatever is being dictated.
fn refuse_during_a_session() -> Result<(), Failure> {
    match ask(&Request::Status, Start::Never) {
        Ok(Reply::Status(status)) if status.session.is_some() => Err(Failure {
            error_kind: ErrorKind::Busy,
            message: "a dictation is in progress, and the update would end it: try again later"
                .into(),
        }),
        // Whatever is wrong with the daemon, the new one may put it right.
        _ => Ok(()),
    }
}

/// Where a package is received and unpacked. One process at a time; its files
/// are removed when dropped, or by the next one.
struct Staging {
    directory: PathBuf,
    /// Locked for as long as it is open.
    _lock: File,
}

impl Staging {
    fn new(data: &Path) -> Result<Self, Failure> {
        let directory = data.join("updates");
        let failed = |error| in_directory(&directory, &error);
        fs::create_dir_all(&directory).map_err(failed)?;
        let lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.join("lock"))
            .map_err(failed)?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                return Err(Failure {
                    error_kind: ErrorKind::Busy,
                    message: "another update is in progress".into(),
                });
            }
            Err(TryLockError::Error(error)) => return Err(failed(error)),
        }
        let staging = Self {
            directory,
            _lock: lock,
        };
        staging.clear();
        fs::create_dir(staging.contents())
            .map_err(|error| in_directory(&staging.directory, &error))?;
        Ok(staging)
    }

    fn package(&self) -> PathBuf {
        self.directory.join("package.zip")
    }

    fn contents(&self) -> PathBuf {
        self.directory.join("contents")
    }

    fn unpack(&self) -> Result<(), Failure> {
        // Both systems have the same one, which reads zip files. The path of
        // the package is relative because on Windows it does not understand
        // every character.
        let mut tar = Command::new(system::tar());
        tar.args(["-xf", "../package.zip"])
            .current_dir(self.contents());
        execute(&mut tar).map_err(|error| unusable(format_args!("it cannot be unpacked: {error}")))
    }

    fn clear(&self) {
        // What cannot be removed makes the next steps fail.
        let _ = fs::remove_file(self.package());
        let _ = fs::remove_dir_all(self.contents());
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        self.clear();
    }
}

fn download(
    source: &Source,
    version: Version,
    package: &Package,
    staging: &Staging,
    format: ReportFormat,
    cancelled: &dyn Fn() -> bool,
) -> Result<(), Interruption> {
    let mut file = File::create(staging.package())
        .map_err(|error| in_directory(&staging.directory, &error))?;
    let mut meter = Meter::new(format);
    let mut hash = Sha256::new();
    let mut bytes = 0;
    let mut output_error = None;
    let outcome = source.fetch(
        &format!("download/v{version}/{}", package.file),
        package.size,
        &mut |chunk| {
            file.write_all(chunk)?;
            hash.update(chunk);
            bytes += chunk.len() as u64;
            let progress = PullProgress::Downloading {
                bytes,
                total_bytes: package.size,
            };
            meter.report(progress).map_err(|error| {
                output_error = Some(error);
                ldict_models::Error::Cancelled
            })
        },
        cancelled,
    );
    meter.close();
    if let Some(error) = output_error {
        return Err(Interruption::Output(error));
    }
    outcome?;
    let found: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if bytes != package.size || found != package.sha256.to_ascii_lowercase() {
        return Err(unusable("it is not the file that the release describes").into());
    }
    Ok(())
}

/// Runs a program to its end, without a console of its own. The error is what
/// it says when it fails.
fn execute(command: &mut Command) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        /// Otherwise a window would appear if this process has no console. It
        /// also keeps Ctrl+C away.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Keeps Ctrl+C away.
        command.process_group(0);
    }
    let output = command
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("{}: {error}", command.get_program().display()))?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    if output.status.success() {
        // What the user should know anyway.
        for line in stderr.lines() {
            if let Some(warning) = line.strip_prefix("warning: ") {
                crate::diagnose(warning);
            }
        }
        return Ok(());
    }
    let client = format!("{CLI}: ");
    let lines: Vec<&str> = stderr
        .lines()
        // It is how `codesign` says that everything is fine.
        .filter(|line| !line.ends_with(": replacing existing signature"))
        .map(|line| {
            let message = line.strip_prefix("error: ");
            message.or(line.strip_prefix(&client)).unwrap_or(line)
        })
        .collect();
    Err(if lines.is_empty() {
        output.status.to_string()
    } else {
        lines.join("\n")
    })
}

/// The release cannot be reached or used. Nothing has changed.
fn unavailable(message: impl Display) -> Failure {
    Failure {
        // The kind of the downloads that fail.
        error_kind: ErrorKind::ModelUnavailable,
        message: message.to_string(),
    }
}

fn unusable(reason: impl Display) -> Failure {
    unavailable(format_args!(
        "the package of the release is not usable: {reason}"
    ))
}

fn cancellation() -> Failure {
    Failure {
        error_kind: ErrorKind::Cancelled,
        message: "cancelled: nothing has changed".into(),
    }
}

fn in_directory(directory: &Path, error: &io::Error) -> Failure {
    internal(format_args!("{}: {error}", directory.display()))
}
