//! Where the files of the service live.

use std::ffi::OsString;
use std::path::PathBuf;

/// Moves every path under one directory. Meant for tests and side-by-side
/// installations.
pub const HOME_VARIABLE: &str = "LOCAL_DICT_AI_HOME";

/// Name of the per-user directories.
const APP: &str = "local-dict-ai";

/// The locations used by CLI and daemon. Nothing is created on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    /// Models and runtime files. It also identifies the daemon: it is the
    /// argument of [`NativeTransport::new`](crate::NativeTransport).
    pub data: PathBuf,
    /// The configuration file.
    pub config: PathBuf,
    /// Directory of the logs.
    pub logs: PathBuf,
}

/// A location cannot be determined.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the environment variable {variable} must be set to an absolute path")]
pub struct PathsError {
    /// The missing or invalid variable.
    pub variable: &'static str,
}

impl Paths {
    /// The paths for this process, from its environment.
    ///
    /// # Errors
    ///
    /// See [`Paths::resolve`].
    pub fn from_env() -> Result<Self, PathsError> {
        Self::resolve(|name| std::env::var_os(name))
    }

    /// The log of the daemon.
    pub fn log_file(&self) -> PathBuf {
        self.logs.join("daemon.log")
    }

    /// The paths for an environment.
    ///
    /// | | macOS | Windows | `LOCAL_DICT_AI_HOME` |
    /// |---|---|---|---|
    /// | `data` | `~/Library/Application Support/local-dict-ai` | `%LOCALAPPDATA%\local-dict-ai` | the directory itself |
    /// | `config` | `config.toml` in `data` | `%APPDATA%\local-dict-ai\config.toml` | `config.toml` |
    /// | `logs` | `~/Library/Logs/local-dict-ai` | `%LOCALAPPDATA%\local-dict-ai\logs` | `logs` |
    ///
    /// # Errors
    ///
    /// [`PathsError`] if a variable is missing or not an absolute path.
    pub fn resolve(variable: impl Fn(&str) -> Option<OsString>) -> Result<Self, PathsError> {
        let directory = |name: &'static str| {
            variable(name)
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .ok_or(PathsError { variable: name })
        };

        if variable(HOME_VARIABLE).is_some() {
            let home = directory(HOME_VARIABLE)?;
            return Ok(Self {
                config: home.join("config.toml"),
                logs: home.join("logs"),
                data: home,
            });
        }
        if cfg!(windows) {
            let data = directory("LOCALAPPDATA")?.join(APP);
            return Ok(Self {
                config: directory("APPDATA")?.join(APP).join("config.toml"),
                logs: data.join("logs"),
                data,
            });
        }
        let library = directory("HOME")?.join("Library");
        let data = library.join("Application Support").join(APP);
        Ok(Self {
            config: data.join("config.toml"),
            logs: library.join("Logs").join(APP),
            data,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: &str = if cfg!(windows) { r"C:\root" } else { "/root" };

    fn environment(set: &[&str]) -> impl Fn(&str) -> Option<OsString> {
        move |name| {
            set.contains(&name)
                .then(|| PathBuf::from(ROOT).join(name).into_os_string())
        }
    }

    #[test]
    fn home_variable_moves_every_path() {
        let all = [HOME_VARIABLE, "HOME", "APPDATA", "LOCALAPPDATA"];
        let home = PathBuf::from(ROOT).join(HOME_VARIABLE);
        assert_eq!(
            Paths::resolve(environment(&all)),
            Ok(Paths {
                config: home.join("config.toml"),
                logs: home.join("logs"),
                data: home,
            })
        );
    }

    #[test]
    fn relative_home_variable_is_refused() {
        let paths = Paths::resolve(|name| (name == HOME_VARIABLE).then(|| "relative".into()));
        assert_eq!(
            paths,
            Err(PathsError {
                variable: HOME_VARIABLE
            })
        );
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn macos_defaults() {
        assert_eq!(
            Paths::resolve(environment(&["HOME"])),
            Ok(Paths {
                data: "/root/HOME/Library/Application Support/local-dict-ai".into(),
                config: "/root/HOME/Library/Application Support/local-dict-ai/config.toml".into(),
                logs: "/root/HOME/Library/Logs/local-dict-ai".into(),
            })
        );
    }

    #[test]
    #[cfg(windows)]
    fn windows_defaults() {
        assert_eq!(
            Paths::resolve(environment(&["APPDATA", "LOCALAPPDATA"])),
            Ok(Paths {
                data: r"C:\root\LOCALAPPDATA\local-dict-ai".into(),
                config: r"C:\root\APPDATA\local-dict-ai\config.toml".into(),
                logs: r"C:\root\LOCALAPPDATA\local-dict-ai\logs".into(),
            })
        );
    }

    #[test]
    fn missing_variables_are_named() {
        let expected = if cfg!(windows) {
            "LOCALAPPDATA"
        } else {
            "HOME"
        };
        assert_eq!(
            Paths::resolve(|_| None),
            Err(PathsError { variable: expected })
        );
    }
}
