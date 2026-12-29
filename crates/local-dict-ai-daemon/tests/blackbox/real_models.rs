//! "Livello 3" of `TEST-PLAN.md`, the part that needs no recordings: real
//! engine and voice detector, and a voice that is not in the repository.
//!
//! `LOCAL_DICT_AI_REAL_MODELS=<directory>` turns it on and says where the GGUF
//! files are; every one of them is tested. The voice is a synthetic one of
//! macOS, made on the spot, or that of `LOCAL_DICT_AI_REAL_WAV=<file.wav>`:
//! Italian, mono, at 16 kHz, with its transcript in `<file.txt>`. The last two
//! words are the keyword. Without models or without a voice the tests say that
//! they are skipped.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use ldict_core::normalize::normalize;
use tempfile::TempDir;

use crate::support::{Daemon, Home, promptly};

const MODELS: &str = "LOCAL_DICT_AI_REAL_MODELS";
const WAV: &str = "LOCAL_DICT_AI_REAL_WAV";

const KEYWORD: &str = "fine dettatura";

const TERM: &str = "Kubernetes";

/// Long enough for a decode to be still in progress when it is cancelled.
const SENTENCES: [&str; 2] = [
    "Domani mattina apriamo una nuova richiesta di modifica sul server e controlliamo \
     che la registrazione degli errori funzioni anche quando la rete non risponde e \
     il disco del computer è quasi pieno",
    "Poi scriviamo due righe di documentazione per i colleghi",
];

/// Even when the test passes, unlike `eprintln`.
fn say_to_the_user(message: &str) {
    let _ = writeln!(std::io::stderr(), "real_models: {message}");
}

/// The models to test. Empty if the test has to be skipped.
fn models() -> Vec<PathBuf> {
    let Some(directory) = std::env::var_os(MODELS) else {
        say_to_the_user(&format!("SKIPPED, {MODELS} is not set"));
        return Vec::new();
    };
    if !cfg!(target_os = "macos") && std::env::var_os(WAV).is_none() {
        say_to_the_user(&format!("SKIPPED, it needs {WAV} or the voices of macOS"));
        return Vec::new();
    }
    let mut models: Vec<PathBuf> = std::fs::read_dir(&directory)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "gguf")
        })
        .collect();
    models.sort();
    assert!(!models.is_empty(), "no models in {}", directory.display());
    models
}

struct Dictation {
    wav: PathBuf,
    /// Without the keyword.
    text: String,
    keyword: String,
    /// Where the WAV is, if it was made for the test.
    _directory: Option<TempDir>,
}

impl Dictation {
    /// The one that the user has indicated.
    fn indicated() -> Option<Self> {
        let wav = PathBuf::from(std::env::var_os(WAV)?);
        let transcript = std::fs::read_to_string(wav.with_extension("txt")).unwrap();
        let transcript = normalize(&transcript);
        let words: Vec<&str> = transcript.split(' ').collect();
        let (text, keyword) = words.split_at(words.len() - 2);
        Some(Self {
            wav,
            text: text.join(" "),
            keyword: keyword.join(" "),
            _directory: None,
        })
    }

    /// An Italian voice of macOS. `before_keyword` can have a pause, such as
    /// `[[slnc 1000]]`, which is of a second.
    fn synthetic(sentences: &[&str], before_keyword: &str) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let wav = directory.path().join("dictation.wav");
        let status = Command::new("say")
            .args(["--voice", "Alice", "--data-format", "LEI16@16000"])
            .arg("--output-file")
            .arg(&wav)
            .arg(format!(
                "{}{before_keyword} {KEYWORD}.",
                sentences.join(". [[slnc 1200]] ")
            ))
            .status()
            .unwrap();
        assert!(status.success());
        Self {
            wav,
            text: sentences.join(" "),
            keyword: KEYWORD.into(),
            _directory: Some(directory),
        }
    }

    fn arguments<'a>(&'a self, model: &'a Path) -> [&'a str; 4] {
        let model = model.to_str().unwrap();
        ["--stop-keyword", &self.keyword, "--model", model]
    }

    /// A word that would betray the dictation.
    fn word(&self) -> String {
        let text = normalize(&self.text);
        text.split(' ')
            .max_by_key(|word| word.len())
            .unwrap()
            .into()
    }

    /// What was dictated is neither in the log nor in the output of the
    /// libraries.
    fn assert_kept_private(&self, daemon: Daemon) {
        let (home, daemon) = daemon.stop();
        assert_eq!((daemon.code, &*daemon.stderr), (Some(0), ""));
        let log = home.log();
        assert!(!normalize(&log).contains(&self.word()), "{log}");
        assert!(!log.contains(TERM), "{log}");
    }
}

/// Whether the transcript has at least four words out of five.
#[track_caller]
fn assert_similar(transcript: &str, spoken: &str) {
    let (transcript, spoken) = (normalize(transcript), normalize(spoken));
    let heard: Vec<&str> = transcript.split(' ').collect();
    let spoken: Vec<&str> = spoken.split(' ').collect();
    let found = spoken.iter().filter(|word| heard.contains(word)).count();
    assert!(found * 5 >= spoken.len() * 4, "{transcript:?}");
}

fn file_name(model: &Path) -> &str {
    model.file_name().unwrap().to_str().unwrap()
}

#[test]
fn dictation_closed_by_the_keyword_is_transcribed() {
    let models = models();
    if models.is_empty() {
        return;
    }
    let dictations = match Dictation::indicated() {
        Some(dictation) => vec![(dictation, "")],
        None => vec![
            (Dictation::synthetic(&SENTENCES, ". [[slnc 1200]]"), ""),
            // Without a pause Whisper hears "fine dittatura", or "d'ettatura".
            (Dictation::synthetic(&SENTENCES, ","), "parakeet"),
        ],
    };
    for (dictation, only) in dictations {
        for model in models.iter().filter(|m| file_name(m).contains(only)) {
            let daemon = Daemon::start_real(Home::new(), &dictation.wav);
            let start = Instant::now();
            // All the models of the catalog support the vocabulary. The term is
            // not one of the dictation because it can change what is heard next
            // to it: with "documentazione" Qwen3-ASR hears "fine dittatura".
            let mut arguments = vec!["listen", "--vocabulary", TERM];
            arguments.extend(dictation.arguments(model));
            let finished = daemon.home.run(&arguments);
            say_to_the_user(&format!(
                "{} in {:?}: {}",
                file_name(model),
                start.elapsed(),
                finished.stdout.trim_end()
            ));
            assert_eq!(finished.code, Some(0), "{finished:?}");
            assert_eq!(finished.stderr, "");
            assert_similar(&finished.stdout, &dictation.text);
            assert!(!normalize(&finished.stdout).contains(&dictation.keyword));
            dictation.assert_kept_private(daemon);
        }
    }
}

#[test]
fn cancel_does_not_wait_for_the_decode_and_the_next_session_works() {
    let models = models();
    if models.is_empty() {
        return;
    }
    let dictation = Dictation::indicated()
        .unwrap_or_else(|| Dictation::synthetic(&SENTENCES[..1], ". [[slnc 1200]]"));
    for model in &models {
        let home = Home::new();
        if cfg!(windows) {
            // A fast GPU would be done before the cancellation arrives.
            home.configure("gpu = 'off'");
        }
        let daemon = Daemon::start_real(home, &dictation.wav);
        let arguments = dictation.arguments(model);
        let cancelled = daemon.home.listen(&arguments);
        // The audio is all there already, so the first decode starts now.
        cancelled.event("model_ready");
        promptly(|| {
            assert_eq!(daemon.home.run(&["cancel"]).code, Some(0));
            let cancelled = cancelled.finish();
            assert_eq!(cancelled.code, Some(130));
            assert!(
                !cancelled.stdout.contains("\"segment\""),
                "the decode was over before the cancellation: {cancelled:?}"
            );
        });

        let next = daemon.home.listen(&arguments).finish();
        assert_eq!(next.code, Some(0), "{next:?}");
        let end = next.events().pop().unwrap();
        assert_similar(end["text"].as_str().unwrap(), &dictation.text);
        dictation.assert_kept_private(daemon);
    }
}

#[test]
fn language_matters_only_to_the_models_that_do_not_detect_it() {
    let models = models();
    if models.is_empty() {
        return;
    }
    let dictation = Dictation::indicated()
        .unwrap_or_else(|| Dictation::synthetic(&SENTENCES[1..], ". [[slnc 1200]]"));
    for model in &models {
        let home = Home::new();
        home.configure("language = 'xx'");
        let daemon = Daemon::start_real(home, &dictation.wav);
        let finished = daemon.home.listen(&dictation.arguments(model)).finish();
        if file_name(model).contains("parakeet") {
            assert_eq!(finished.code, Some(0), "{finished:?}");
        } else {
            assert_eq!(finished.code, Some(6), "{finished:?}");
            let reason = "the model does not support the language \"xx\"";
            assert!(finished.stderr.contains(reason), "{finished:?}");
        }
    }
}

#[test]
fn gpu_is_the_one_in_the_configuration() {
    let models = models();
    let Some(model) = models.iter().min_by_key(|m| m.metadata().unwrap().len()) else {
        return;
    };
    let dictation = Dictation::indicated()
        .unwrap_or_else(|| Dictation::synthetic(&SENTENCES[1..], ". [[slnc 1200]]"));
    // The outcome of a session, and the device that `status` shows after it.
    let listen = |configuration: &str| {
        let home = Home::new();
        home.configure(configuration);
        let daemon = Daemon::start_real(home, &dictation.wav);
        let finished = daemon.home.listen(&dictation.arguments(model)).finish();
        let status = daemon.home.run(&["status", "--format", "json"]).stdout;
        let status: serde_json::Value = serde_json::from_str(&status).unwrap();
        let device = status["model_device"].as_str().map(str::to_owned);
        (finished, device)
    };

    let (finished, automatic) = listen("");
    assert_eq!(finished.code, Some(0), "{finished:?}");
    let automatic = automatic.unwrap();
    say_to_the_user(&format!("the automatic choice is {automatic}"));

    let (finished, device) = listen("gpu = 'off'");
    assert_eq!(finished.code, Some(0), "{finished:?}");
    assert_eq!(device.as_deref(), Some("CPU"));

    let (finished, device) = listen("gpu = 'No such GPU'");
    assert_eq!((finished.code, device), (Some(6), None), "{finished:?}");
    assert!(
        finished
            .stderr
            .contains("there is no GPU named \"No such GPU\"")
    );

    if automatic != "CPU" {
        assert!(finished.stderr.contains(&automatic), "{finished:?}");
        let (finished, device) = listen(&format!("gpu = '{automatic}'"));
        assert_eq!(finished.code, Some(0), "{finished:?}");
        assert_eq!(device, Some(automatic));
    }
}
