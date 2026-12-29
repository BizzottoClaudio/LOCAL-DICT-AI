//! The daemon as it is built for real use.

#![cfg(not(feature = "scripted"))]

use std::process::{Command, Stdio};

use ldict_proto::codec::Decoder;
use ldict_proto::{CheckName, Reply};

#[test]
fn scripted_mode_does_not_exist() {
    let home = tempfile::tempdir().unwrap();
    let script = home.path().join("script.json");
    std::fs::write(&script, "{\"sessions\": [{}]}").unwrap();
    let daemon = Command::new(env!("CARGO_BIN_EXE_local-dict-ai-daemon"))
        .env("LOCAL_DICT_AI_HOME", home.path())
        .arg("--script")
        .arg(&script)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(daemon.status.code(), Some(1));
    let error = String::from_utf8(daemon.stderr).unwrap();
    assert!(error.contains("unexpected argument: --script"), "{error}");
    assert!(!home.path().join("run").exists());
}

/// With the real list of the microphones, if this build has it: nothing is
/// opened.
#[test]
fn examination_reports_every_check_and_writes_nothing() {
    let home = tempfile::tempdir().unwrap();
    let examine = Command::new(env!("CARGO_BIN_EXE_local-dict-ai-daemon"))
        .env("LOCAL_DICT_AI_HOME", home.path())
        .arg("--examine")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(examine.status.code(), Some(0), "{examine:?}");
    let replies = Decoder::new().feed(&examine.stdout);
    let mut replies = replies.into_iter().map(Result::unwrap);
    assert!(matches!(replies.next(), Some(Reply::Program(_))));
    for name in [
        CheckName::Configuration,
        CheckName::Permission,
        CheckName::Model,
        CheckName::Microphone,
        CheckName::Gpu,
    ] {
        let Some(Reply::Check(check)) = replies.next() else {
            panic!("{name:?} is missing");
        };
        assert_eq!(check.check, name);
    }
    assert_eq!(replies.next(), Some(Reply::Done));
    assert_eq!(home.path().read_dir().unwrap().count(), 0);
}
