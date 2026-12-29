//! Language, vocabulary and GPU: where they come from and what happens when
//! the model does not support them.

use ldict_proto::options::MAX_VOCABULARY_TERMS;
use serde_json::{Value, json};

use crate::support::{Daemon, Finished, Home, dictation, mute, segment};

const GPU: &str = "Scripted GPU 5070";

/// A daemon that hears "uno", then the keyword, in every session.
fn daemon(configuration: &str, engine: Value) -> Daemon {
    let home = Home::new();
    home.configure(configuration);
    let mut script = json!({
        "sessions": [{"steps": segment()}],
        "decodes": vec![json!({"text": "uno fine"}); 3],
    });
    script
        .as_object_mut()
        .unwrap()
        .extend(engine.as_object().unwrap().clone());
    Daemon::start_in(home, &script)
}

fn listen(daemon: &Daemon, options: &[&str]) -> Finished {
    let arguments = [&["listen", "--stop-keyword", "fine"], options].concat();
    daemon.home.run(&arguments)
}

/// What the engine received, without the length of the audio.
fn decodes(daemon: &Daemon, count: usize) -> Vec<String> {
    daemon.wait("decode", count);
    let observed = daemon.observed();
    let decodes = observed.iter().filter(|line| line.starts_with("decode"));
    decodes.map(|line| line.replace(" 25600", "")).collect()
}

#[test]
fn language_option_wins_over_the_configuration() {
    let daemon = daemon("language = 'en'", json!({"languages": ["en", "fr"]}));
    listen(&daemon, &["--language", "fr"]).assert(0, "uno\n");
    // Only for that session.
    listen(&daemon, &[]).assert(0, "uno\n");
    assert_eq!(decodes(&daemon, 2), ["decode fr", "decode en"]);
    assert_eq!(daemon.count("load "), 1);
}

#[test]
fn vocabularies_add_up_with_the_options_first() {
    let configuration = "vocabulary = ['Kubernetes', 'pull request']";
    let daemon = daemon(configuration, json!({}));
    let options = ["--vocabulary=città", "--vocabulary", "Kubernetes"];
    let finished = listen(&daemon, &options);
    finished.assert(0, "uno\n");
    assert_eq!(finished.stderr, "");
    listen(&daemon, &[]).assert(0, "uno\n");
    // The stop keyword is never one of the terms.
    assert_eq!(
        decodes(&daemon, 2),
        [
            "decode it città|Kubernetes|pull request",
            "decode it Kubernetes|pull request",
        ]
    );
    assert_eq!(daemon.count("load "), 1);
}

#[test]
fn unsupported_vocabulary_is_ignored_and_reported_once() {
    let daemon = daemon("", json!({"no_vocabulary": true}));
    // While the model is loading, and when it is loaded already.
    for format in ["text", "jsonl"] {
        let options = ["--vocabulary=Rust", "--vocabulary=Vulkan", "--format"];
        let finished = listen(&daemon, &[&options[..], &[format]].concat());
        assert_eq!(finished.code, Some(0), "{finished:?}");
        let warning = "local-dict-ai: the model does not support a vocabulary, which is ignored\n";
        assert_eq!(finished.stderr, warning);
        assert!(!finished.stdout.contains("vocabulary"), "{finished:?}");
    }
    assert_eq!(listen(&daemon, &[]).stderr, "");
}

#[test]
fn unsupported_language_exits_6_and_keeps_the_model() {
    let mut daemon = Daemon::start(&json!({
        "sessions": [mute(), {"steps": segment()}, mute()],
        "loads": [{"after": "load"}],
        "decodes": [{"text": "uno fine"}],
        "languages": ["it"],
    }));
    let assert_refused = |finished: Finished| {
        assert_eq!(finished.code, Some(6), "{finished:?}");
        let reason = "the model does not support the language \"xx\"";
        assert_eq!(finished.stderr, format!("local-dict-ai: {reason}\n"));
        let events = finished.events();
        let end = events.last().unwrap();
        assert_eq!(end["error_kind"], "model_unavailable");
        assert_eq!(end["message"], reason);
        assert!(events.iter().all(|event| event["event"] != "model_ready"));
    };
    // It is known only when the model is loaded, with the microphone open.
    let session = daemon.home.listen(&["--language", "xx"]);
    daemon.wait("opened", 1);
    daemon.open("load");
    assert_refused(session.finish());
    daemon.home.wait_idle();
    daemon.wait("closed", 1);
    // From then on the microphone is not even opened.
    assert_refused(daemon.home.listen(&["--language", "xx"]).finish());
    assert_eq!(daemon.count("opened"), 1);

    listen(&daemon, &[]).assert(0, "uno\n");
    assert_eq!(daemon.count("load "), 1);
    assert_eq!(daemon.count("unload"), 0);
    daemon.assert_reusable();
}

#[test]
fn language_is_ignored_by_the_models_that_detect_it() {
    let daemon = daemon("", json!({}));
    let finished = listen(&daemon, &["--language", "xx"]);
    finished.assert(0, "uno\n");
    assert_eq!(finished.stderr, "");
}

#[test]
fn excessive_vocabularies_exit_2() {
    // Each of the two is within the limit.
    let many: Vec<String> = (0..MAX_VOCABULARY_TERMS).map(|n| format!("t{n}")).collect();
    let daemon = daemon(&format!("vocabulary = {many:?}"), json!({}));
    let finished = listen(&daemon, &["--vocabulary=uno di troppo"]);
    finished.assert(2, "");
    assert!(finished.stderr.contains("101 terms"), "{finished:?}");

    let long = "x".repeat(51);
    let finished = listen(&daemon, &["--vocabulary", &long]);
    finished.assert(2, "");
    assert!(finished.stderr.contains("50 characters"), "{finished:?}");
    assert_eq!(daemon.count("opened"), 0);

    // At the limit it works, also when a term is in both.
    listen(&daemon, &["--vocabulary=t7"]).assert(0, "uno\n");
}

#[test]
fn log_has_no_vocabulary_even_when_debugging() {
    let home = Home::new();
    home.configure("vocabulary = ['segretissimo']");
    let mut command = home.daemon(&json!({
        "sessions": [{"steps": dictation(1, &[])}],
        "decodes": [{"text": "uno"}, {"fail": "broken"}],
        "no_vocabulary": true,
    }));
    command.env("LOCAL_DICT_AI_LOG", "debug");
    let process = crate::support::Process::spawn(&mut command);
    let daemon = Daemon { home, process };
    daemon.wait("listening", 1);
    let options = ["listen", "--timeout=1.7", "--vocabulary=riservatissimo"];
    daemon.home.run(&options).assert(7, "uno\n");
    assert_eq!(daemon.home.run(&options).code, Some(70));
    daemon.wait("decode it 25600 riservatissimo|segretissimo", 1);
    let (home, finished) = daemon.stop();
    assert_eq!(finished.stderr, "");
    let log = home.log();
    assert!(log.contains("decoded"), "{log}");
    assert!(!log.contains("segretissimo"), "{log}");
    assert!(!log.contains("riservatissimo"), "{log}");
}

#[test]
fn invalid_vocabulary_in_the_configuration_is_not_quoted() {
    let home = Home::new();
    home.configure("vocabulary = ['segretissimo', 3]");
    let mut daemon = home.daemon(&json!({"sessions": [mute()]}));
    let finished = crate::support::Process::spawn(&mut daemon).finish();
    finished.assert(1, "");
    assert!(finished.stderr.contains("vocabulary"), "{finished:?}");
    assert!(!home.log().contains("segretissimo"), "{}", home.log());
}

#[test]
fn status_tells_where_the_model_is_loaded() {
    let gpus = json!({"gpus": [GPU, "Another"]});
    for (configuration, device) in [
        ("", GPU),
        ("gpu = 'off'", "CPU"),
        ("gpu = 'Another'", "Another"),
    ] {
        let daemon = daemon(configuration, gpus.clone());
        let status = || daemon.home.run(&["status", "--format", "json"]).stdout;
        assert!(status().contains("\"model_device\":null"));
        listen(&daemon, &[]).assert(0, "uno\n");
        assert!(status().contains(&format!("\"model_device\":\"{device}\"")));
        let text = format!("session: none\nmodel: loaded on {device}\n");
        daemon.home.run(&["status"]).assert(0, &text);
    }
}

#[test]
fn missing_gpu_exits_6_and_lists_the_others() {
    let configuration = "gpu = 'Scripted GPU 4090'";
    let daemon = daemon(configuration, json!({"gpus": [GPU]}));
    let finished = listen(&daemon, &[]);
    finished.assert(6, "");
    assert!(finished.stderr.contains("4090"), "{finished:?}");
    assert!(finished.stderr.contains(GPU), "{finished:?}");
}
