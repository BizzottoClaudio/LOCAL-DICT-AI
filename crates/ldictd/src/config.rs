//! The configuration file.

use std::fs;
use std::io::ErrorKind;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ldict_core::segmenter::{Segmenter, SegmenterConfig};
use ldict_core::session::SessionConfig;
use serde::Deserialize;

/// The contents of `config.toml`. Every key is optional.
///
/// ```toml
/// model = "/path/to/model.gguf"
/// language = "it"
/// silence_ms = 600
/// max_duration_s = 300
/// ```
// Unknown keys are refused: a typo must not silently mean the default.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Absolute path of the GGUF file of the sessions that do not choose one.
    pub model: Option<PathBuf>,
    /// ISO 639 code of the spoken language.
    pub language: String,
    /// Silence that closes a segment. Without a value, the default of the
    /// segmenter.
    pub silence_ms: Option<u32>,
    /// Maximum duration of the sessions that do not choose one.
    pub max_duration_s: Option<NonZeroU32>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            model: None,
            language: "it".into(),
            silence_ms: None,
            max_duration_s: None,
        }
    }
}

/// The configuration file cannot be used.
#[derive(Debug, thiserror::Error)]
#[error("invalid configuration {}: {problem}", file.display())]
pub struct ConfigError {
    file: PathBuf,
    problem: String,
}

impl Config {
    /// Reads the file. If it does not exist, everything is at its default.
    ///
    /// # Errors
    ///
    /// If the file cannot be read, or anything in it is not valid.
    pub fn load(file: &Path) -> Result<Self, ConfigError> {
        let text = match fs::read_to_string(file) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            text => text.map_err(|error| error.to_string()),
        };
        text.and_then(|text| Self::parse(&text))
            .map_err(|problem| ConfigError {
                file: file.into(),
                problem,
            })
    }

    fn parse(text: &str) -> Result<Self, String> {
        let config: Self = toml::from_str(text).map_err(|error| error.to_string())?;
        if let Some(model) = &config.model
            && !model.is_absolute()
        {
            return Err(format!(
                "`model` is not an absolute path: {}",
                model.display()
            ));
        }
        let is_code = |code: &str| {
            (2..=3).contains(&code.len()) && code.bytes().all(|byte| byte.is_ascii_lowercase())
        };
        if !is_code(&config.language) {
            return Err(format!(
                "`language` is not a language code such as \"it\": {:?}",
                config.language
            ));
        }
        // The frame size has no influence on what is a valid silence, as long
        // as it is a realistic one.
        Segmenter::new(config.segmenter(512)).map_err(|error| error.to_string())?;
        Ok(config)
    }

    /// The parameters of the segmenter, for a detector with this frame size.
    pub fn segmenter(&self, frame_samples: u32) -> SegmenterConfig {
        let defaults = SegmenterConfig::new(frame_samples);
        SegmenterConfig {
            silence_ms: self.silence_ms.unwrap_or(defaults.silence_ms),
            ..defaults
        }
    }

    /// The settings of the state machine.
    pub fn session(&self) -> SessionConfig {
        let defaults = SessionConfig::default();
        SessionConfig {
            default_max_duration: self
                .max_duration_s
                .map_or(defaults.default_max_duration, |seconds| {
                    Duration::from_secs(seconds.get().into())
                }),
            ..defaults
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_file_means_defaults() {
        let config = Config::load(Path::new("/no/such/config.toml")).unwrap();
        assert_eq!(config, Config::default());
        assert_eq!(config.language, "it");
        assert_eq!(config.segmenter(512), SegmenterConfig::new(512));
        assert_eq!(config.session(), SessionConfig::default());
        assert_eq!(Config::parse(""), Ok(config));
    }

    #[test]
    fn every_key_is_read() {
        let model = if cfg!(windows) {
            r"C:\models\a.gguf"
        } else {
            "/models/a.gguf"
        };
        let config = Config::parse(&format!(
            "model = '{model}'\nlanguage = 'en'\nsilence_ms = 700\nmax_duration_s = 60"
        ))
        .unwrap();
        assert_eq!(config.model, Some(model.into()));
        assert_eq!(config.language, "en");
        assert_eq!(config.segmenter(512).silence_ms, 700);
        assert_eq!(
            config.session().default_max_duration,
            Duration::from_secs(60)
        );
    }

    #[test]
    fn invalid_values_are_errors_that_name_the_key() {
        for (text, named) in [
            ("silense_ms = 700", "silense_ms"),
            ("silence_ms = 'long'", "silence_ms"),
            ("silence_ms = 399", "silence_ms"),
            ("silence_ms = 30000", "silence_ms"),
            ("max_duration_s = 0", "max_duration_s"),
            ("max_duration_s = -1", "max_duration_s"),
            ("model = 'relative.gguf'", "model"),
            ("language = ''", "language"),
            ("language = 'italiano'", "language"),
            ("model", "model"),
        ] {
            let error = Config::parse(text).unwrap_err();
            assert!(error.contains(named), "{text}: {error}");
        }
    }

    #[test]
    fn unreadable_file_is_an_error_that_names_it() {
        let directory = tempfile::tempdir().unwrap();
        let error = Config::load(directory.path()).unwrap_err().to_string();
        let name = directory.path().display().to_string();
        assert!(error.contains(&name), "{error}");
    }
}
