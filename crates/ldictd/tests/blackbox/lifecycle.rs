//! Single instance, configuration, shutdown, log.

use serde_json::{Value, json};

use crate::support::{Daemon, Home, Process, dictation, mute};

/// A script with nothing to hear.
fn quiet() -> Value {
    json!({"sessions": [mute()]})
}

/// Sends a signal to a process.
#[cfg(unix)]
pub fn signal(signal: &str, process: u32) {
    let mut kill = std::process::Command::new("kill");
    kill.args([signal, &process.to_string()]);
    assert!(crate::support::start(&mut kill).wait().unwrap().success());
}

#[test]
fn stale_socket_file_is_recovered() {
    let mut daemon = Daemon::start(&quiet());
    daemon.process.kill();
    #[cfg(unix)]
    assert!(daemon.home.path().join("run/ldictd.sock").exists());
    daemon.home.run(&["status"]).assert(3, "");
    daemon.replace(&quiet()).assert_reusable();
}

#[test]
fn two_daemons_race_exactly_one_survives() {
    let mut home = Home::new();
    for _ in 0..20 {
        let mut commands: Vec<_> = (0..4).map(|_| home.daemon(&quiet())).collect();
        let daemons: Vec<_> = commands.iter_mut().map(Process::spawn).collect();
        let (mut winners, losers): (Vec<_>, Vec<_>) = daemons.into_iter().partition(|daemon| {
            daemon.stdout.wait_for(|bytes, ended| {
                let listening = bytes.starts_with(b"listening\n");
                (listening || ended).then_some(listening)
            })
        });
        assert_eq!(winners.len(), 1);
        for loser in losers {
            let loser = loser.finish();
            loser.assert(1, "");
            assert!(loser.stderr.contains("already running"), "{loser:?}");
        }
        let mut daemon = Daemon {
            home,
            process: winners.remove(0),
        };
        daemon.assert_reusable();
        // Killed: the next ones also have to deal with what it leaves.
        daemon.process.kill();
        home = daemon.home;
    }
}

#[cfg(unix)]
mod permissions {
    use std::fs::{self, Permissions};
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn mode(home: &Home, path: &str) -> u32 {
        let metadata = fs::symlink_metadata(home.path().join(path)).unwrap();
        metadata.permissions().mode() & 0o777
    }

    #[test]
    fn socket_dir_is_0700_and_socket_0600() {
        let daemon = Daemon::start(&quiet());
        assert_eq!(mode(&daemon.home, "run"), 0o700);
        assert_eq!(mode(&daemon.home, "run/ldictd.sock"), 0o600);
        assert_eq!(mode(&daemon.home, "logs/ldictd.log"), 0o600);
    }

    #[test]
    fn existing_0755_dir_is_tightened_at_startup() {
        let home = Home::new();
        let run = home.path().join("run");
        fs::create_dir(&run).unwrap();
        fs::set_permissions(&run, Permissions::from_mode(0o755)).unwrap();
        let mut daemon = Daemon::start_in(home, &quiet());
        assert_eq!(mode(&daemon.home, "run"), 0o700);
        daemon.assert_reusable();
    }
}

#[test]
fn invalid_configuration_is_an_error_not_the_defaults() {
    let home = Home::new();
    home.configure("silense_ms = 700");
    let finished = Process::spawn(&mut home.daemon(&quiet())).finish();
    finished.assert(1, "");
    assert!(finished.stderr.contains("silense_ms"), "{finished:?}");
    assert!(finished.stderr.contains("config.toml"), "{finished:?}");
    assert!(home.log().contains("silense_ms"));
    home.run(&["status"]).assert(3, "");
}

#[test]
fn configuration_reaches_the_session() {
    let home = Home::new();
    // default_language_from_config_reaches_engine
    home.configure("language = 'en'\nsilence_ms = 400\nmax_duration_s = 3");
    let daemon = Daemon::start_in(
        home,
        &json!({
            "sessions": [{"steps": dictation(1, &[json!({"silence": 1300})])}],
            "decodes": [{"text": "one"}],
        }),
    );
    daemon.home.run(&["listen"]).assert(7, "one\n");
    // 1 s of speech and 400 ms of silence.
    let observed = daemon.observed();
    assert!(
        observed.contains(&"decode en 22400".to_owned()),
        "{observed:?}"
    );
}

#[test]
fn no_model_anywhere_exits_6_and_names_the_configuration() {
    let home = Home::new();
    std::fs::remove_file(home.path().join("config.toml")).unwrap();
    let daemon = Daemon::start_in(home, &quiet());
    let finished = daemon.home.run(&["listen"]);
    finished.assert(6, "");
    assert!(finished.stderr.contains("config.toml"), "{finished:?}");
    assert_eq!(daemon.count("opened"), 0);
}

#[test]
fn model_option_wins_over_the_configuration() {
    let daemon = Daemon::start(&json!({
        "sessions": [{"steps": dictation(1, &[])}],
        "decodes": [{"text": "fine"}],
    }));
    let mut listen = daemon
        .home
        .cli(&["listen", "--stop-keyword=fine", "--model=a.gguf"]);
    listen.current_dir(daemon.home.path());
    Process::spawn(&mut listen).finish().assert(0, "");
    // On macOS the temporary directory is behind a symlink.
    let observed = daemon.observed();
    let load = observed.iter().find_map(|line| line.strip_prefix("load "));
    let load = std::path::Path::new(load.unwrap());
    assert!(load.is_absolute());
    assert_eq!(
        load.parent().unwrap().canonicalize().unwrap(),
        daemon.home.path().canonicalize().unwrap()
    );
}

/// A session with a text and a hung decode, then an orderly shutdown.
fn shutdown_during_a_session(shut_down: impl FnOnce(Daemon) -> (Home, crate::support::Finished)) {
    let daemon = Daemon::start(&json!({
        "sessions": [{"steps": dictation(2, &[])}],
        "decodes": [{"text": "Uno."}, {"text": "", "after": "never"}],
    }));
    let listen = daemon.home.listen(&[]);
    listen.event("segment");
    daemon.wait("decode", 2);
    let (home, finished) = shut_down(daemon);
    assert_eq!(finished.code, Some(0), "{finished:?}");
    assert!(finished.stdout.contains("closed\n"));
    assert!(finished.stdout.contains("unload\n"), "{finished:?}");

    let listen = listen.finish();
    assert_eq!(listen.code, Some(70));
    let end = listen.events().pop().unwrap();
    assert_eq!(end["text"], "Uno.");
    assert_eq!(end["message"], "the daemon is shutting down");
    #[cfg(unix)]
    assert!(!home.path().join("run/ldictd.sock").exists());
    home.run(&["status"]).assert(3, "");
}

#[test]
fn shutdown_ends_the_session_with_its_text() {
    shutdown_during_a_session(Daemon::stop);
}

#[test]
#[cfg(unix)]
fn sigterm_is_an_orderly_shutdown() {
    shutdown_during_a_session(|daemon| {
        let Daemon { home, process } = daemon;
        signal("-TERM", process.id());
        (home, process.finish())
    });
}

#[test]
fn log_has_no_dictated_text_unless_debugging() {
    for level in [None, Some("debug")] {
        let home = Home::new();
        let mut command = home.daemon(&json!({
            "sessions": [{"steps": dictation(2, &[])}],
            "decodes": [{"text": "segretissimo"}, {"panic": "slicing segretissimo"}],
        }));
        if let Some(level) = level {
            command.env("LDICT_LOG", level);
        }
        let process = Process::spawn(&mut command);
        let daemon = Daemon { home, process };
        daemon.wait("listening", 1);
        daemon.home.run(&["listen"]).assert(70, "segretissimo\n");
        let (home, finished) = daemon.stop();
        assert_eq!(finished.code, Some(0));

        let log = home.log();
        assert!(log.contains("panicked at"), "{log}");
        let expected = if level.is_some() { 2 } else { 0 };
        assert_eq!(log.matches("segretissimo").count(), expected, "{log}");
        assert_eq!(finished.stderr, "");
    }
}
