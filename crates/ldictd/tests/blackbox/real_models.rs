//! "Livello 3" of `TEST-PLAN.md`, the part that needs no recordings: real
//! engine and voice detector, and a synthetic voice made on the spot.
//!
//! `LDICT_REAL_MODELS=<directory>` turns it on and says where the GGUF files
//! are; every one of them is tested. Without it, or without the voices of
//! macOS, the tests say that they are skipped.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use ldict_core::normalize::normalize;
use tempfile::TempDir;

use crate::support::{Daemon, Home, promptly};

const VARIABLE: &str = "LDICT_REAL_MODELS";

const KEYWORD: &str = "fine dettatura";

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
    let Some(directory) = std::env::var_os(VARIABLE) else {
        say_to_the_user(&format!("SKIPPED, {VARIABLE} is not set"));
        return Vec::new();
    };
    if !cfg!(target_os = "macos") {
        say_to_the_user("SKIPPED, it needs the voices of macOS");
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

/// Dictates text with an Italian voice. `[[slnc 1000]]` is a pause of a second.
fn dictate(text: &str) -> (TempDir, PathBuf) {
    let directory = tempfile::tempdir().unwrap();
    let wav = directory.path().join("dictation.wav");
    let status = Command::new("say")
        .args(["--voice", "Alice", "--data-format", "LEI16@16000"])
        .arg("--output-file")
        .arg(&wav)
        .arg(text)
        .status()
        .unwrap();
    assert!(status.success());
    (directory, wav)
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

/// What was dictated is neither in the log nor in the output of the libraries.
fn assert_discreet(daemon: Daemon) {
    let (home, daemon) = daemon.stop();
    assert_eq!((daemon.code, &*daemon.stderr), (Some(0), ""));
    let log = home.log();
    assert!(!normalize(&log).contains("mattina"), "{log}");
}

fn file_name(model: &Path) -> &str {
    model.file_name().unwrap().to_str().unwrap()
}

fn model_argument(model: &Path) -> &str {
    model.to_str().unwrap()
}

#[test]
fn dictation_closed_by_the_keyword_is_transcribed() {
    let models = models();
    if models.is_empty() {
        return;
    }
    let [first, second] = SENTENCES;
    for (before_keyword, only) in [
        (". [[slnc 1200]]", ""),
        // Without a pause Whisper hears "fine dittatura", or "d'ettatura".
        (",", "parakeet"),
    ] {
        let (_directory, wav) = dictate(&format!(
            "{first}. [[slnc 1200]] {second}{before_keyword} {KEYWORD}."
        ));
        for model in models.iter().filter(|m| file_name(m).contains(only)) {
            let daemon = Daemon::start_real(Home::new(), &wav);
            let start = Instant::now();
            let finished = daemon.home.run(&[
                "listen",
                "--stop-keyword",
                KEYWORD,
                "--model",
                model_argument(model),
            ]);
            say_to_the_user(&format!(
                "{} in {:?}: {}",
                file_name(model),
                start.elapsed(),
                finished.stdout.trim_end()
            ));
            assert_eq!(finished.code, Some(0), "{finished:?}");
            assert_similar(&finished.stdout, &SENTENCES.join(" "));
            assert!(!normalize(&finished.stdout).contains(KEYWORD));
            assert_discreet(daemon);
        }
    }
}

#[test]
fn cancel_does_not_wait_for_the_decode_and_the_next_session_works() {
    let models = models();
    if models.is_empty() {
        return;
    }
    let (_directory, wav) = dictate(&format!("{} [[slnc 1200]] {KEYWORD}.", SENTENCES[0]));
    for model in &models {
        let daemon = Daemon::start_real(Home::new(), &wav);
        let arguments = ["--stop-keyword", KEYWORD, "--model", model_argument(model)];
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
        assert_similar(end["text"].as_str().unwrap(), SENTENCES[0]);
        assert_discreet(daemon);
    }
}

#[test]
fn language_matters_only_to_the_models_that_do_not_detect_it() {
    let models = models();
    if models.is_empty() {
        return;
    }
    let (_directory, wav) = dictate(&format!("{}. [[slnc 1200]] {KEYWORD}.", SENTENCES[1]));
    for model in &models {
        let home = Home::new();
        home.configure("language = 'xx'");
        let daemon = Daemon::start_real(home, &wav);
        let arguments = ["--stop-keyword", KEYWORD, "--model", model_argument(model)];
        let finished = daemon.home.listen(&arguments).finish();
        if file_name(model).contains("parakeet") {
            assert_eq!(finished.code, Some(0), "{finished:?}");
        } else {
            assert_eq!(finished.code, Some(70), "{finished:?}");
            let reason = "the model does not support the language \"xx\"";
            assert!(finished.stderr.contains(reason), "{finished:?}");
        }
    }
}
