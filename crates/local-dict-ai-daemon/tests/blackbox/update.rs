//! `local-dict-ai update`, with the releases of a server on this computer. What
//! replaces the programs for real is in [`service`](crate::service).

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::Path;
use std::process::Command;
use std::thread;

use serde_json::json;
use sha2::{Digest, Sha256};

use crate::support::{Home, Process};

const MANIFEST: &str = "/latest/download/local-dict-ai-release.json";

/// Newer than whatever is being tested.
const NEWER: &str = "999.0.0";

/// A server with a single release. It ends with the tests.
pub struct Release {
    url: String,
}

impl Release {
    /// The newest one, with this package for this system.
    pub fn new(package: &[u8]) -> Self {
        Self::described(NEWER, package, &sha256(package))
    }

    fn described(version: &str, package: &[u8], sha256: &str) -> Self {
        let system = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
        let manifest = json!({
            "version": version,
            "packages": {system: {"file": "a.zip", "size": package.len(), "sha256": sha256}},
        });
        let path = format!("/download/v{version}/a.zip");
        Self::serve(vec![
            (MANIFEST.into(), manifest.to_string().into_bytes()),
            (path, package.to_vec()),
        ])
    }

    /// Whatever is not among the files is not found.
    fn serve(files: Vec<(String, Vec<u8>)>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let request = BufReader::new(&stream);
                let mut lines = request.lines().map_while(Result::ok);
                let Some(first) = lines.next() else { continue };
                // The client could notice that the rest was not read.
                lines.take_while(|line| !line.is_empty()).for_each(drop);
                let path = first.split(' ').nth(1).unwrap_or_default();
                let file = files.iter().find(|(name, _)| name == path);
                let (status, body) = match file {
                    Some((_, body)) => (200, &body[..]),
                    None => (404, &b""[..]),
                };
                let length = body.len();
                // The client may have gone away.
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} -\r\nConnection: close\r\nContent-Length: {length}\r\n\r\n"
                )
                .and_then(|()| stream.write_all(body));
            }
        });
        Self { url }
    }

    /// Makes the releases of this server those that `local-dict-ai` finds.
    pub fn offer<'a>(&self, command: &'a mut Command) -> &'a mut Command {
        command.env("LOCAL_DICT_AI_UPDATE_URL", &self.url)
    }
}

fn sha256(bytes: &[u8]) -> String {
    let hash = Sha256::digest(bytes);
    hash.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A package with the contents of `directory`.
pub fn pack(directory: &Path) -> Vec<u8> {
    let file = tempfile::Builder::new().suffix(".zip").tempfile().unwrap();
    // The one of Windows: Git has another, which does not know these files.
    let tar = if cfg!(windows) {
        r"C:\Windows\System32\tar.exe"
    } else {
        "/usr/bin/tar"
    };
    let mut command = Command::new(tar);
    command
        .arg("-acf")
        .arg(file.path())
        .arg("-C")
        .arg(directory);
    for entry in directory.read_dir().unwrap() {
        command.arg(entry.unwrap().file_name());
    }
    let packed = Process::spawn(&mut command).finish();
    assert_eq!(packed.code, Some(0), "{packed:?}");
    std::fs::read(file.path()).unwrap()
}

#[test]
fn check_compares_with_the_latest_release_and_changes_nothing() {
    let home = Home::new();
    let current = env!("CARGO_PKG_VERSION");
    for (latest, state, text) in [
        ("0.0.1", "up_to_date", "is up to date"),
        (current, "up_to_date", "is up to date"),
        (NEWER, "available", "999.0.0 is available"),
    ] {
        let release = Release::described(latest, b"not downloaded", "");
        let check = |arguments: &[&str]| {
            let arguments = [&["update", "--check"], arguments].concat();
            let finished = Process::spawn(release.offer(&mut home.cli(&arguments))).finish();
            assert_eq!((finished.code, &*finished.stderr), (Some(0), ""));
            finished.stdout
        };
        assert!(check(&[]).contains(text));
        let report = check(&["--format", "json"]);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&report).unwrap(),
            json!({"state": state, "installed": current, "latest": latest})
        );
    }
    assert!(!home.path().join("updates").exists());
}

#[test]
fn unusable_descriptions_of_a_release_exit_6() {
    let home = Home::new();
    let manifest = |text: &str| Release::serve(vec![(MANIFEST.into(), text.into())]);
    let too_large = format!("{{\"version\":\"{NEWER}\"{}", " ".repeat(100_000));
    for (release, reason) in [
        (Release::serve(vec![]), "there is no release"),
        (manifest("<html>"), "cannot understand"),
        (
            manifest(r#"{"version":"../../1.0.0","packages":{}}"#),
            "is not a version",
        ),
        (
            manifest(r#"{"version":"999.0.0","packages":{}}"#),
            "no package for",
        ),
        (manifest(&too_large), "expected size"),
    ] {
        let mut command = home.cli(&["update", "--check"]);
        let finished = Process::spawn(release.offer(&mut command)).finish();
        finished.assert(6, "");
        assert!(finished.stderr.contains(reason), "{finished:?}");
    }
}

#[test]
fn releases_come_from_no_other_computer() {
    let home = Home::new();
    for url in [
        "http://example.com",
        "http://127.0.0.1:80@example.com",
        "http://127.0.0.1:80/a",
        "",
    ] {
        let mut command = home.cli(&["update", "--check"]);
        let finished = Process::spawn(command.env("LOCAL_DICT_AI_UPDATE_URL", url)).finish();
        finished.assert(70, "");
        assert!(
            finished.stderr.contains("only for the tests"),
            "{finished:?}"
        );
    }
}

/// On macOS the update needs a daemon installed in launchd.
#[cfg(windows)]
mod refused {
    use std::fs;

    use super::*;
    use crate::support::{Daemon, cli_program, mute};

    /// `local-dict-ai update` of a client in its own directory, which must not
    /// change.
    fn update(home: &Home, release: &Release) -> crate::support::Finished {
        let directory = tempfile::tempdir().unwrap();
        let program = directory.path().join("local-dict-ai.exe");
        fs::copy(cli_program(), &program).unwrap();
        let mut command = home.command(&program);
        let finished = Process::spawn(release.offer(command.arg("update"))).finish();
        assert_eq!(directory.path().read_dir().unwrap().count(), 1);
        finished
    }

    #[test]
    fn unusable_packages_change_nothing() {
        let home = Home::new();
        let empty = tempfile::tempdir().unwrap();
        fs::write(empty.path().join("other.txt"), "").unwrap();
        for (release, reason) in [
            (
                Release::described(NEWER, b"other", &sha256(b"another")),
                "not the file that the release describes",
            ),
            (Release::new(b"not a zip"), "cannot be unpacked"),
            (Release::new(&pack(empty.path())), "local-dict-ai.exe"),
        ] {
            let finished = update(&home, &release);
            finished.assert(6, "");
            assert!(finished.stderr.contains(reason), "{finished:?}");
            // Only the lock.
            let left = home.path().join("updates").read_dir().unwrap();
            assert_eq!(left.count(), 1);
        }
    }

    #[test]
    fn update_does_not_end_a_dictation() {
        let daemon = Daemon::start(&json!({"sessions": [mute()]}));
        let listen = daemon.home.listen(&[]);
        listen.event("ready");
        let finished = update(&daemon.home, &Release::new(b"not downloaded"));
        finished.assert(4, "");
        assert!(finished.stderr.contains("dictation is in progress"));
        assert!(!daemon.home.path().join("updates").exists());
        daemon.home.run(&["cancel"]).assert(0, "");
        assert_eq!(listen.finish().code, Some(130));
    }
}
