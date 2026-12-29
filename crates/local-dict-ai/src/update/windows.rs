//! On Windows a program that is running cannot be overwritten nor deleted, but
//! it can be renamed: also this one.

use std::env;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{self, Command};

use super::{execute, unusable};
use crate::arguments::ServiceCommand;
use crate::link::Failure;
use crate::service::{self, internal};

const CLIENT: &str = "local-dict-ai.exe";

/// The client is the last one: if the power goes away in between, the old one
/// is still there to repeat the update.
const PROGRAMS: [&str; 2] = ["local-dict-ai-daemon.exe", CLIENT];

/// End of the names of the programs that are about to be put in their place, as
/// in `build.ps1`.
const INCOMING: &str = ".new";

/// End of the names of those that `build.ps1` replaced with some that did not
/// start.
const OLD: &str = ".old";

/// End of the names of the programs that an update replaced, and that may be
/// still running, as this one. The next update removes them.
const REPLACED: &str = ".replaced";

/// The directory with the programs.
pub struct Installation(PathBuf);

/// A program that is in its place, and where the one before it went.
struct Replacement {
    program: PathBuf,
    previous: Option<PathBuf>,
}

/// The one of the system, whatever is in the `PATH`.
pub fn tar() -> PathBuf {
    let system = env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    Path::new(&system).join(r"System32\tar.exe")
}

impl Installation {
    /// The one of this program.
    pub fn find() -> Result<Self, Failure> {
        let program = env::current_exe().map_err(internal)?;
        let directory = program.parent().ok_or_else(|| internal("no directory"))?;
        Ok(Self(directory.to_owned()))
    }

    pub fn replace(&self, contents: &Path) -> Result<(), Failure> {
        // Whether the system lets it run is better known now.
        execute(Command::new(contents.join(CLIENT)).arg("--version")).map_err(unusable)?;
        let ready = PROGRAMS
            .iter()
            .try_for_each(|name| fs::copy(contents.join(name), self.incoming(name)).map(drop))
            .map_err(|error| {
                let directory = self.0.display();
                internal(format_args!("cannot write to {directory}: {error}"))
            })
            .and_then(|()| service::execute(ServiceCommand::Stop));
        if let Err(failure) = ready {
            self.remove(&[INCOMING]);
            return Err(failure);
        }

        let mut replacements = Vec::new();
        let outcome = PROGRAMS
            .iter()
            .try_for_each(|name| self.swap(name, &mut replacements))
            .map_err(|error| error.to_string())
            .and_then(|()| self.start());
        let Err(reason) = outcome else {
            self.remove(&[OLD, REPLACED]);
            return Ok(());
        };
        // Before it changes its name, by which it is recognized.
        let _ = service::execute(ServiceCommand::Stop);
        let end = match undo(replacements) {
            Ok(()) => {
                self.remove(&[INCOMING, REPLACED]);
                match self.start() {
                    Ok(()) => "the previous one is back".to_owned(),
                    Err(error) => format!("the previous one is back, but: {error}"),
                }
            }
            // Nothing is removed: the previous programs may be among the rest.
            Err(error) => format!(
                "the previous one cannot be put back: {error}. It is in {}, in the files that end \
                 with {REPLACED}",
                self.0.display()
            ),
        };
        Err(internal(format_args!(
            "the new version does not start: {reason}\n{end}"
        )))
    }

    /// Restarted, not only started: somebody may have started the old one in
    /// the meantime.
    fn start(&self) -> Result<(), String> {
        let client = self.0.join(CLIENT);
        execute(Command::new(&client).args(["service", "restart"]))?;
        execute(Command::new(&client).arg("status"))
    }

    fn incoming(&self, name: &str) -> PathBuf {
        self.0.join(format!("{name}{INCOMING}"))
    }

    fn swap(&self, name: &str, replacements: &mut Vec<Replacement>) -> io::Result<()> {
        let program = self.0.join(name);
        let previous = with_suffix(&program, &format!(".{}{REPLACED}", process::id()));
        let previous = match fs::rename(&program, &previous) {
            Ok(()) => Some(previous),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        // Before the second step, which may fail.
        replacements.push(Replacement { program, previous });
        fs::rename(self.incoming(name), self.0.join(name))
    }

    /// Removes what this and earlier updates left with these ends of the names,
    /// except what is still running.
    fn remove(&self, suffixes: &[&str]) {
        let Ok(entries) = fs::read_dir(&self.0) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let is_leftover = name.to_str().is_some_and(|name| {
                PROGRAMS.iter().any(|program| name.starts_with(program))
                    && suffixes.iter().any(|suffix| name.ends_with(suffix))
            });
            if is_leftover {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}

/// Puts the previous programs back, in the opposite order.
fn undo(replacements: Vec<Replacement>) -> io::Result<()> {
    for Replacement { program, previous } in replacements.into_iter().rev() {
        let Some(previous) = previous else { continue };
        // It may be running.
        let failed = with_suffix(&program, &format!(".{}.failed{REPLACED}", process::id()));
        match fs::rename(&program, failed) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        fs::rename(previous, program)?;
    }
    Ok(())
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut path = OsString::from(path);
    path.push(suffix);
    path.into()
}
