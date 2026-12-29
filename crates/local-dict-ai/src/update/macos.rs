//! On macOS the package contains the bundle and the script that signs it with
//! the certificate of this computer, on which the permission for the microphone
//! depends, and puts it in the place of the installed one.

use std::path::{Path, PathBuf};
use std::process::Command;

use super::{execute, unusable};
use crate::link::Failure;
use crate::service::{self, internal};

/// The installed bundle.
pub struct Installation(PathBuf);

pub fn tar() -> PathBuf {
    "/usr/bin/tar".into()
}

impl Installation {
    /// The one of this program.
    pub fn find() -> Result<Self, Failure> {
        service::installed_bundle().map(Self)
    }

    /// The script puts the previous bundle back if the new one does not answer.
    pub fn replace(&self, contents: &Path) -> Result<(), Failure> {
        let client = contents.join("LocalDictAI.app/Contents/MacOS/local-dict-ai");
        execute(Command::new(client).arg("--version")).map_err(unusable)?;
        let mut script = Command::new("/bin/bash");
        script
            .arg(contents.join("bundle.sh"))
            .arg("update")
            .env("LOCAL_DICT_AI_APP", &self.0);
        execute(&mut script).map_err(internal)
    }
}
