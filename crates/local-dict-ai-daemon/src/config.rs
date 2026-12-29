//! The configuration file.

use std::fs::{self, File};
use std::io::{self, ErrorKind, Write};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ldict_core::segmenter::{Segmenter, SegmenterConfig};
use ldict_core::session::SessionConfig;
use ldict_engine::{DecodeOptions, Gpu};
use ldict_proto::options::{check_language, check_vocabulary};
use serde::de::Error;
use serde::{Deserialize, Deserializer};

/// The contents of `config.toml`. Every key is optional.
///
/// ```toml
/// model = "parakeet-tdt-0.6b-v3"
/// device = "Headset Microphone"
/// language = "it"
/// vocabulary = ["pull request", "Kubernetes"]
/// gpu = "NVIDIA GeForce RTX 5070"
/// silence_ms = 600
/// max_duration_s = 300
/// idle_unload_s = 3600
/// ```
// Unknown keys are refused: a typo must not silently mean the default.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Model of the sessions that do not choose one: its id in the catalog, or
    /// the absolute path of a GGUF file.
    pub model: Option<String>,
    /// Id or name of the microphone of the sessions that do not choose one. If
    /// it is not connected they use the default one of the system.
    pub device: Option<String>,
    /// ISO 639 code of the spoken language, for the sessions that do not choose
    /// one.
    pub language: String,
    /// Terms to prefer in every session.
    #[serde(deserialize_with = "terms")]
    pub vocabulary: Vec<String>,
    /// Name of the GPU to use, or `off` for none. Without a value the choice is
    /// automatic.
    pub gpu: Option<String>,
    /// Silence that closes a segment. Without a value, the default of the
    /// segmenter.
    pub silence_ms: Option<u32>,
    /// Maximum duration of the sessions that do not choose one.
    pub max_duration_s: Option<NonZeroU32>,
    /// How long the model stays in memory without sessions. Zero keeps it there
    /// forever.
    pub idle_unload_s: Option<u32>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            model: None,
            device: None,
            language: "it".into(),
            vocabulary: Vec::new(),
            gpu: None,
            silence_ms: None,
            max_duration_s: None,
            idle_unload_s: None,
        }
    }
}

/// Like the default, but without quoting what it finds.
fn terms<'de, D: Deserializer<'de>>(input: D) -> Result<Vec<String>, D::Error> {
    let terms = match toml::Value::deserialize(input)? {
        toml::Value::Array(terms) => terms,
        _ => return Err(D::Error::custom("`vocabulary` is not a list")),
    };
    let term = |term| match term {
        toml::Value::String(term) => Ok(term),
        _ => Err(D::Error::custom("`vocabulary` is not a list of strings")),
    };
    terms.into_iter().map(term).collect()
}

/// Describes an error without the lines of the file, which can contain the
/// vocabulary: it ends up in the log.
fn explain(text: &str, error: &toml::de::Error) -> String {
    let Some(span) = error.span() else {
        return error.message().into();
    };
    let before = text.get(..span.start).unwrap_or(text);
    let number = before.matches('\n').count();
    let line = text.lines().nth(number).unwrap_or_default();
    let key = line.split_once('=').map_or("", |(key, _)| key.trim());
    let is_key = |c: char| c.is_ascii_lowercase() || c == '_';
    let key = if !key.is_empty() && key.chars().all(is_key) {
        format!(", `{key}`")
    } else {
        String::new()
    };
    format!("line {}{key}: {}", number + 1, error.message())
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
        read(file)
            .map_err(|error| error.to_string())
            .and_then(|text| Self::parse(&text))
            .map_err(|problem| ConfigError {
                file: file.into(),
                problem,
            })
    }

    fn parse(text: &str) -> Result<Self, String> {
        let config: Self = toml::from_str(text).map_err(|error| explain(text, &error))?;
        if let Some(model) = &config.model
            && ldict_models::find(model).is_none()
            && !Path::new(model).is_absolute()
        {
            return Err(format!(
                "`model` is neither the id of a model nor an absolute path: {model}"
            ));
        }
        if config.device.as_ref().is_some_and(String::is_empty) {
            return Err("`device` is empty".into());
        }
        check_language(&config.language).map_err(|error| format!("`language`: {error}"))?;
        check_vocabulary(&config.vocabulary).map_err(|error| format!("`vocabulary`: {error}"))?;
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

    /// The options of the sessions that choose none.
    pub fn decode(&self) -> DecodeOptions {
        DecodeOptions {
            language: Some(self.language.clone()),
            vocabulary: self.vocabulary.clone(),
        }
    }

    /// The GPU to use.
    pub fn gpu(&self) -> Gpu {
        match &self.gpu {
            None => Gpu::Auto,
            Some(name) if name == "off" => Gpu::Off,
            Some(name) => Gpu::Named(name.clone()),
        }
    }

    /// The settings of the state machine.
    pub fn session(&self) -> SessionConfig {
        let defaults = SessionConfig::default();
        let seconds = |seconds: u32| Duration::from_secs(seconds.into());
        SessionConfig {
            default_max_duration: self
                .max_duration_s
                .map_or(defaults.default_max_duration, |max| seconds(max.get())),
            idle_unload_after: self
                .idle_unload_s
                .map_or(defaults.idle_unload_after, |after| Some(seconds(after))),
        }
    }
}

/// Why the default model was not changed.
#[derive(Debug, thiserror::Error)]
pub enum SetModelError {
    /// The user has to correct the file first.
    #[error(transparent)]
    Invalid(#[from] ConfigError),
    #[error("cannot change {}: {error}", file.display())]
    Io { file: PathBuf, error: io::Error },
}

/// Changes `model` in the file, which is created if needed. The rest of the
/// file, comments included, stays as it is. Whatever happens, the file is
/// either the old one or the new one.
///
/// # Errors
///
/// If the file is not valid as it is now, or cannot be read or written.
pub fn set_model(file: &Path, id: &str) -> Result<(), SetModelError> {
    let failed = |error| SetModelError::Io {
        file: file.into(),
        error,
    };
    let text = read(file).map_err(failed)?;
    let text = with_model(&text, id).map_err(|problem| ConfigError {
        file: file.into(),
        problem,
    })?;
    replace(file, &text).map_err(failed)
}

/// The contents of the file, empty if it does not exist.
fn read(file: &Path) -> io::Result<String> {
    match fs::read_to_string(file) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(String::new()),
        text => text,
    }
}

fn with_model(text: &str, id: &str) -> Result<String, String> {
    #[derive(Deserialize)]
    struct Place {
        model: Option<toml::Spanned<String>>,
    }

    Config::parse(text)?;
    let place: Place = toml::from_str(text).map_err(|error| explain(text, &error))?;
    let mut text = text.to_owned();
    if let Some(model) = place.model {
        text.replace_range(model.span(), &format!("\"{id}\""));
    } else {
        // A valid file has no tables: the end is as good as any other place.
        let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
        if !text.is_empty() && !text.ends_with('\n') {
            text += newline;
        }
        text += &format!("model = \"{id}\"{newline}");
    }
    Ok(text)
}

/// Replaces the contents of a file in one step.
fn replace(file: &Path, text: &str) -> io::Result<()> {
    // If it is a link, it stays one.
    let target = match file.canonicalize() {
        Err(error) if error.kind() == ErrorKind::NotFound => file.to_owned(),
        target => target?,
    };
    if let Some(directory) = target.parent() {
        fs::create_dir_all(directory)?;
    }
    // Only one daemon uses this configuration, and only one of its threads.
    let temporary = target.with_extension("toml.new");
    let outcome = write(&temporary, text, &target).and_then(|()| fs::rename(&temporary, &target));
    if outcome.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    outcome
}

/// Writes a new file, down to the disk, with the permissions of `like`.
fn write(file: &Path, text: &str, like: &Path) -> io::Result<()> {
    let mut output = File::create(file)?;
    if let Ok(metadata) = fs::metadata(like) {
        output.set_permissions(metadata.permissions())?;
    }
    output.write_all(text.as_bytes())?;
    output.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "whisper-small";

    #[test]
    fn model_is_an_id_or_an_absolute_path() {
        let config = Config::parse("model = 'whisper-small'").unwrap();
        assert_eq!(config.model.as_deref(), Some(ID));
        Config::parse("model = 'whisper-smal'").unwrap_err();
    }

    #[test]
    fn setting_the_model_changes_nothing_else() {
        let path = if cfg!(windows) {
            r"C:\a.gguf"
        } else {
            "/a.gguf"
        };
        for (before, after) in [
            ("", "model = \"whisper-small\"\n".to_owned()),
            (
                "# Mine\nlanguage = 'en' # not it",
                "# Mine\nlanguage = 'en' # not it\nmodel = \"whisper-small\"\n".to_owned(),
            ),
            (
                "# Mine\r\n\r\nsilence_ms=700\r\n",
                "# Mine\r\n\r\nsilence_ms=700\r\nmodel = \"whisper-small\"\r\n".to_owned(),
            ),
            (
                &format!("# è\r\n  model  =  '{path}'  # old\r\n# end\r\nlanguage = 'en'"),
                "# è\r\n  model  =  \"whisper-small\"  # old\r\n# end\r\nlanguage = 'en'"
                    .to_owned(),
            ),
            (
                &format!("\u{feff}\"model\" = '''{path}'''\n"),
                "\u{feff}\"model\" = \"whisper-small\"\n".to_owned(),
            ),
            (
                "\u{feff}# only a comment",
                "\u{feff}# only a comment\nmodel = \"whisper-small\"\n".to_owned(),
            ),
        ] {
            let changed = with_model(before, ID).unwrap();
            assert_eq!(changed, after);
            let expected = Config {
                model: Some(ID.into()),
                ..Config::parse(before).unwrap()
            };
            assert_eq!(Config::parse(&changed), Ok(expected));
        }
    }

    #[test]
    fn file_is_created_with_its_directory_or_replaced() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("new").join("config.toml");
        set_model(&file, "parakeet-tdt-0.6b-v3").unwrap();
        set_model(&file, ID).unwrap();
        assert_eq!(Config::load(&file).unwrap().model.as_deref(), Some(ID));
        // No temporary files are left.
        let files = fs::read_dir(file.parent().unwrap()).unwrap();
        assert_eq!(files.count(), 1);
    }

    #[test]
    fn invalid_file_is_left_alone() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("config.toml");
        fs::write(&file, "silense_ms = 700").unwrap();
        let error = set_model(&file, ID).unwrap_err();
        assert!(matches!(error, SetModelError::Invalid(_)), "{error:?}");
        assert_eq!(fs::read_to_string(&file).unwrap(), "silense_ms = 700");
    }

    #[test]
    #[cfg(unix)]
    fn link_and_permissions_survive() {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let directory = tempfile::tempdir().unwrap();
        let (file, link) = (directory.path().join("real"), directory.path().join("link"));
        fs::write(&file, "# mine\n").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
        symlink(&file, &link).unwrap();
        set_model(&link, ID).unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        let mode = fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o640);
        assert!(fs::read_to_string(&file).unwrap().contains(ID));
    }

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
            "model = '{model}'\nlanguage = 'en'\nsilence_ms = 700\nmax_duration_s = 60\n\
             idle_unload_s = 90\n\
             vocabulary = ['pull request', 'Rust']\ngpu = 'Radeon'\ndevice = 'Cuffie'"
        ))
        .unwrap();
        assert_eq!(config.model, Some(model.into()));
        assert_eq!(config.device.as_deref(), Some("Cuffie"));
        let decode = config.decode();
        assert_eq!(decode.language.as_deref(), Some("en"));
        assert_eq!(decode.vocabulary, ["pull request", "Rust"]);
        assert_eq!(config.gpu(), Gpu::Named("Radeon".into()));
        assert_eq!(config.segmenter(512).silence_ms, 700);
        assert_eq!(
            config.session(),
            SessionConfig {
                default_max_duration: Duration::from_secs(60),
                idle_unload_after: Some(Duration::from_secs(90)),
            }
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
            ("idle_unload_s = -1", "idle_unload_s"),
            ("idle_unload_s = 'never'", "idle_unload_s"),
            ("model = 'relative.gguf'", "model"),
            ("language = ''", "language"),
            ("language = 'italiano'", "language"),
            ("vocabulary = 'Rust'", "vocabulary"),
            ("vocabulary = ['']", "vocabulary"),
            ("gpu = false", "gpu"),
            ("device = ''", "device"),
            ("device = 1", "device"),
            ("language = 'it'\nmodel", "line 2"),
        ] {
            let error = Config::parse(text).unwrap_err();
            assert!(error.contains(named), "{text}: {error}");
        }
    }

    #[test]
    fn errors_do_not_quote_the_vocabulary() {
        for vocabulary in [
            "'segretissimo'",
            "['segretissimo', 3]",
            "['segretissimo' 'altro']",
            "[\n  'a=segretissimo',\n  segretissimo\n]",
            "['segretissimo'",
            "['segretissimo\\q', \"segretissimo\\q\"]",
            "['<segretissimo>']",
            "{ segretissimo = 1 }",
        ] {
            let error = Config::parse(&format!("vocabulary = {vocabulary}")).unwrap_err();
            assert!(!error.contains("segretissimo"), "{vocabulary}: {error}");
        }
    }

    #[test]
    fn gpu_is_automatic_unless_chosen() {
        let gpu = |text| Config::parse(text).unwrap().gpu();
        assert_eq!(gpu(""), Gpu::Auto);
        assert_eq!(gpu("gpu = 'off'"), Gpu::Off);
    }

    #[test]
    fn unreadable_file_is_an_error_that_names_it() {
        let directory = tempfile::tempdir().unwrap();
        let error = Config::load(directory.path()).unwrap_err().to_string();
        let name = directory.path().display().to_string();
        assert!(error.contains(&name), "{error}");
    }
}
