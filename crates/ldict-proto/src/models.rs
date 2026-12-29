//! What `local-dict-ai models` tells about the models.
//!
//! The JSON forms are the public contract of `--format json`. `models list`
//! prints one array of [`ModelInfo`]; `models pull` prints one
//! [`PullProgress`] per line, and tells how it ended with the exit code:
//!
//! ```json
//! {"state":"downloading","bytes":1048576,"total_bytes":269751136}
//! {"state":"verifying","bytes":269751136,"total_bytes":269751136}
//! ```

use serde::{Deserialize, Serialize};

/// A model of the catalog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelInfo {
    /// What the commands and the configuration call it.
    pub id: String,
    /// Name for a person.
    pub name: String,
    /// Size of the file.
    pub size_bytes: u64,
    /// SPDX identifier of the license of the weights.
    pub license: String,
    /// Codes of the supported languages.
    pub languages: Vec<String>,
    /// Too slow for dictation without a GPU.
    pub needs_gpu: bool,
    /// Used by the sessions that do not choose a model.
    pub default: bool,
    /// What is on the disk.
    #[serde(flatten)]
    pub file: ModelFile,
}

/// What is on the disk of a model. Serialized as `state` next to its fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ModelFile {
    /// Nothing.
    Absent,
    /// An unfinished download, in progress or to be resumed.
    Partial {
        /// Bytes received so far.
        received_bytes: u64,
    },
    /// Ready to be used.
    Downloaded,
}

/// How far a download has got. The bytes go back to zero if what an earlier
/// attempt left turns out to be unusable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum PullProgress {
    /// Receiving the file.
    Downloading {
        /// Bytes on the disk, including those of earlier attempts.
        bytes: u64,
        /// Size of the file.
        total_bytes: u64,
    },
    /// Computing the hash of the whole file.
    Verifying {
        /// Bytes read so far.
        bytes: u64,
        /// Size of the file.
        total_bytes: u64,
    },
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn model_info_has_the_documented_json_form() {
        let info = |file| ModelInfo {
            id: "tiny".into(),
            name: "Tiny".into(),
            size_bytes: 10,
            license: "MIT".into(),
            languages: vec!["it".into()],
            needs_gpu: true,
            default: false,
            file,
        };
        for (file, fields) in [
            (ModelFile::Absent, json!({"state": "absent"})),
            (
                ModelFile::Partial { received_bytes: 5 },
                json!({"state": "partial", "received_bytes": 5}),
            ),
            (ModelFile::Downloaded, json!({"state": "downloaded"})),
        ] {
            let mut expected = json!({
                "id": "tiny",
                "name": "Tiny",
                "size_bytes": 10,
                "license": "MIT",
                "languages": ["it"],
                "needs_gpu": true,
                "default": false,
            });
            let fields = fields.as_object().unwrap().clone();
            expected.as_object_mut().unwrap().extend(fields);
            assert_eq!(serde_json::to_value(info(file)).unwrap(), expected);
        }
    }

    #[test]
    fn progress_has_the_documented_json_form() {
        let (bytes, total_bytes) = (5, 10);
        for (progress, state) in [
            (
                PullProgress::Downloading { bytes, total_bytes },
                "downloading",
            ),
            (PullProgress::Verifying { bytes, total_bytes }, "verifying"),
        ] {
            assert_eq!(
                serde_json::to_value(progress).unwrap(),
                json!({"state": state, "bytes": 5, "total_bytes": 10})
            );
        }
    }
}
