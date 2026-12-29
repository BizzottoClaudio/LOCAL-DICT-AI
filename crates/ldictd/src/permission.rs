//! In whose name macOS gives the microphone to this process.
//!
//! The permission belongs to the bundle only if launchd started the daemon
//! from there. Started from a shell, the daemon would use the permission of the
//! terminal, or ask for it in its name.
//!
//! Until `ldict doctor` exists, `scripts/macos/bundle.sh` starts the bundle
//! with one of the arguments of [`command`], as a job of its own.

use std::env;
use std::error::Error;
use std::io::{self, Write};
use std::os::unix::process::parent_id;
use std::path::Path;
use std::time::Duration;

use ldict_engine::OpenError;
use ldict_engine::microphone::{permission, request_permission};

/// How long the user has to answer the prompt.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(120);

/// Runs the command given as the only argument, if it is one of these, instead
/// of the daemon:
///
/// - `--microphone-permission` prints the state of the permission;
/// - `--request-microphone` also lets macOS ask the user, if they have not
///   decided yet, and waits for the answer.
///
/// # Errors
///
/// If the request does not end with the permission.
pub fn command() -> Result<bool, Box<dyn Error>> {
    let mut arguments = env::args_os().skip(1);
    let (Some(argument), None) = (arguments.next(), arguments.next()) else {
        return Ok(false);
    };
    if argument == "--microphone-permission" {
        writeln!(io::stdout(), "{}", describe(&permission()))?;
        if is_borrowed() {
            writeln!(io::stderr(), "ldictd: {BORROWED}")?;
        }
    } else if argument == "--request-microphone" {
        if is_borrowed() {
            return Err(format!("not asking: {BORROWED}").into());
        }
        let answer = request_permission(ANSWER_TIMEOUT);
        writeln!(io::stdout(), "{}", describe(&answer))?;
        answer?;
    } else {
        return Ok(false);
    }
    Ok(true)
}

fn describe(permission: &Result<(), OpenError>) -> &'static str {
    match permission {
        Ok(()) => "authorized",
        Err(OpenError::PermissionDenied) => "denied",
        Err(OpenError::PermissionNotDetermined) => "not determined",
        Err(OpenError::NotConnected | OpenError::Unavailable(_)) => "unknown",
    }
}

const BORROWED: &str = "not started by launchd from its bundle, so macOS attributes the \
                        microphone to the program that started it, such as the terminal";

/// For development it is fine, but it explains a surprising answer.
pub fn warn_if_borrowed() {
    if is_borrowed() {
        log::warn!("{BORROWED}");
    }
}

fn is_borrowed() -> bool {
    // 1 is launchd.
    parent_id() != 1 || !env::current_exe().is_ok_and(|executable| is_in_bundle(&executable))
}

fn is_in_bundle(executable: &Path) -> bool {
    executable
        .parent()
        .and_then(|directory| directory.to_str())
        .is_some_and(|directory| directory.ends_with(".app/Contents/MacOS"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundle_is_recognized_from_the_path() {
        for (path, expected) in [
            (
                "/Users/a b/Applications/LDict.app/Contents/MacOS/ldictd",
                true,
            ),
            ("/repo/target/release/ldictd", false),
            ("/LDict.app/Contents/MacOS/other/ldictd", false),
            ("ldictd", false),
        ] {
            assert_eq!(is_in_bundle(Path::new(path)), expected, "{path}");
        }
    }

    #[test]
    fn tests_borrow_the_permission_of_who_started_them() {
        assert!(is_borrowed());
    }
}
