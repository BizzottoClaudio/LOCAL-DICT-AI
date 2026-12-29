//! The daemon as it is built for real use.

#![cfg(not(feature = "scripted"))]

use std::process::{Command, Stdio};

#[test]
fn scripted_mode_does_not_exist() {
    let home = tempfile::tempdir().unwrap();
    let script = home.path().join("script.json");
    std::fs::write(&script, "{\"sessions\": [{}]}").unwrap();
    let daemon = Command::new(env!("CARGO_BIN_EXE_ldictd"))
        .env("LDICT_HOME", home.path())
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
