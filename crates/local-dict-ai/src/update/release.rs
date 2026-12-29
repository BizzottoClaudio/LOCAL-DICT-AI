//! The releases, as `.github/workflows/release.yml` publishes them: a package
//! for each system, and a file that describes them.

use std::collections::HashMap;
use std::env::{self, consts};
use std::fmt;

use ldict_models::Error;
use serde::Deserialize;

use super::{cancellation, unavailable};
use crate::link::Failure;
use crate::service::internal;

const RELEASES: &str = "https://github.com/BizzottoClaudio/LOCAL-DICT-AI/releases";

/// Replaces [`RELEASES`], for the tests. Only a server on this computer is
/// accepted: what comes from there is executed.
const SOURCE_VARIABLE: &str = "LOCAL_DICT_AI_UPDATE_URL";
const LOOPBACK: &str = "http://127.0.0.1:";

/// The description of a release, one of its files.
const MANIFEST: &str = "local-dict-ai-release.json";
const LARGEST_MANIFEST: u64 = 64 * 1024;

/// `major.minor.patch`. Other versions are never the latest release.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(try_from = "String")]
pub struct Version([u64; 3]);

impl Version {
    /// The one of this program.
    pub fn installed() -> Self {
        Self::parse(env!("CARGO_PKG_VERSION")).expect("the workspace has a release version")
    }

    fn parse(text: &str) -> Option<Self> {
        let numbers: Result<Vec<u64>, _> = text.split('.').map(str::parse).collect();
        let version = Self(numbers.ok()?.try_into().ok()?);
        // It ends up in an address: only one way to write it.
        (version.to_string() == text).then_some(version)
    }
}

impl TryFrom<String> for Version {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        Self::parse(&text).ok_or_else(|| format!("`{text}` is not a version"))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [major, minor, patch] = self.0;
        write!(formatter, "{major}.{minor}.{patch}")
    }
}

/// The content of [`MANIFEST`].
#[derive(Debug, Deserialize)]
pub struct Release {
    pub version: Version,
    /// By system and architecture, such as `windows-x86_64`.
    packages: HashMap<String, Package>,
}

/// A zip file of a release.
#[derive(Debug, Deserialize)]
pub struct Package {
    pub file: String,
    pub size: u64,
    pub sha256: String,
}

impl Release {
    /// The one for this computer.
    pub fn package(&self) -> Result<&Package, Failure> {
        let system = format!("{}-{}", consts::OS, consts::ARCH);
        self.packages.get(&system).ok_or_else(|| {
            let version = self.version;
            unavailable(format_args!(
                "release {version} has no package for {system}"
            ))
        })
    }
}

/// Where the releases are.
pub struct Source {
    base: String,
    https_only: bool,
}

impl Source {
    pub fn from_env() -> Result<Self, Failure> {
        let Some(url) = env::var_os(SOURCE_VARIABLE) else {
            return Ok(Self {
                base: RELEASES.into(),
                https_only: true,
            });
        };
        let url = url.into_string().unwrap_or_default();
        let port = url.strip_prefix(LOOPBACK);
        if !port.is_some_and(|port| port.parse::<u16>().is_ok()) {
            return Err(internal(format_args!(
                "{SOURCE_VARIABLE} is only for the tests: it must be {LOOPBACK}<port>"
            )));
        }
        Ok(Self {
            base: url,
            https_only: false,
        })
    }

    /// Describes the latest release, drafts and pre-releases excluded.
    pub fn latest(&self, cancelled: &dyn Fn() -> bool) -> Result<Release, Failure> {
        let mut manifest = Vec::new();
        self.fetch(
            // Not the API of GitHub, which limits the requests of an address.
            &format!("latest/download/{MANIFEST}"),
            LARGEST_MANIFEST,
            &mut |bytes| {
                manifest.extend_from_slice(bytes);
                Ok(())
            },
            cancelled,
        )?;
        serde_json::from_slice(&manifest).map_err(|error| {
            unavailable(format_args!(
                "cannot understand the description of the latest release: {error}"
            ))
        })
    }

    /// Hands over a file, unless it is larger than `limit`.
    pub fn fetch(
        &self,
        path: &str,
        limit: u64,
        receive: &mut dyn FnMut(&[u8]) -> Result<(), Error>,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<(), Failure> {
        let mut received = 0;
        let url = format!("{}/{path}", self.base);
        let mut receive = |bytes: &[u8]| {
            received += bytes.len() as u64;
            if received > limit {
                return Err(Error::UnexpectedSize { expected: limit });
            }
            receive(bytes)
        };
        ldict_models::fetch(&url, self.https_only, &mut receive, cancelled).map_err(|error| {
            match error {
                Error::Cancelled => cancellation(),
                Error::Status(404) => unavailable(format_args!("there is no release at {url}")),
                Error::Io(error) => internal(error),
                error => unavailable(format_args!("cannot download the release: {error}")),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_compared_by_number() {
        let version = |text| Version::parse(text).unwrap();
        assert!(version("0.10.0") > version("0.9.9"));
        assert!(version("1.0.0") > version("0.99.99"));
        assert!(version("0.1.0") == version("0.1.0"));
        for text in [
            "",
            "1",
            "1.2",
            "1.2.3.4",
            "v1.2.3",
            "1.2.3-rc1",
            "01.2.3",
            "+1.2.3",
            "1.2.x",
        ] {
            assert_eq!(Version::parse(text), None, "{text}");
        }
        // Does not panic.
        Version::installed();
    }

    #[test]
    fn packages_are_chosen_by_system() {
        let release = |system: &str| -> Release {
            let packages = format!(r#"{{"{system}":{{"file":"a.zip","size":1,"sha256":"00"}}}}"#);
            let manifest = format!(r#"{{"version":"1.2.3","packages":{packages},"new":0}}"#);
            serde_json::from_str(&manifest).unwrap()
        };
        let this = format!("{}-{}", consts::OS, consts::ARCH);
        assert_eq!(release(&this).package().unwrap().file, "a.zip");
        let failure = release("plan9-mips").package().unwrap_err();
        assert!(failure.message.contains(&this), "{}", failure.message);
    }
}
