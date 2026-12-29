//! What `local-dict-ai update` tells.
//!
//! The JSON form is the public contract of `--format json`. The last line is an
//! [`UpdateReport`]; those before it, if something is downloaded, have the form
//! of [`PullProgress`](crate::PullProgress):
//!
//! ```json
//! {"state":"downloading","bytes":1048576,"total_bytes":25165824}
//! {"state":"updated","installed":"0.3.0","latest":"0.3.0"}
//! ```

use serde::{Deserialize, Serialize};

/// How the installed programs compare with the latest release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateReport {
    /// What there is to do, or what was done.
    pub state: UpdateState,
    /// Version of the installed programs, at the end of the command.
    pub installed: String,
    /// Version of the latest release.
    pub latest: String,
}

/// See [`UpdateReport`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateState {
    /// There is no newer release.
    UpToDate,
    /// There is one, and it was not installed: only with `--check`.
    Available,
    /// It was installed, and its daemon is running.
    Updated,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn report_has_the_documented_json_form() {
        for (state, name) in [
            (UpdateState::UpToDate, "up_to_date"),
            (UpdateState::Available, "available"),
            (UpdateState::Updated, "updated"),
        ] {
            let report = UpdateReport {
                state,
                installed: "0.2.0".into(),
                latest: "0.3.0".into(),
            };
            assert_eq!(
                serde_json::to_value(report).unwrap(),
                json!({"state": name, "installed": "0.2.0", "latest": "0.3.0"})
            );
        }
    }
}
