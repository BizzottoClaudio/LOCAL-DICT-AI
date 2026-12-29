//! The choice of the microphone, with more than one connected.

use serde_json::{Value, json};

use crate::support::{Daemon, Finished, Home, Process, mute, promptly};

/// A name and a default; the id is the first word of the name, in lower case.
fn devices(names: &[&str], default: &str) -> Value {
    let device = |name: &&str| {
        let id = name.split(' ').next().unwrap().to_lowercase();
        json!({"default": id == default, "id": id, "name": name})
    };
    names.iter().map(device).collect()
}

fn three() -> Value {
    devices(&["Built-in", "Cuffie di Zoè", "USB Audio"], "built-in")
}

fn daemon(configuration: &str, devices: &Value) -> Daemon {
    let home = Home::new();
    home.configure(configuration);
    let script = json!({"sessions": [mute()], "devices": devices});
    Daemon::start_in(home, &script)
}

/// A short session in which nobody speaks.
fn listen(daemon: &Daemon, options: &[&str]) -> Finished {
    let arguments = ["listen", "--format=jsonl", "--timeout=0.1"];
    daemon.home.run(&[&arguments[..], options].concat())
}

/// The id of the microphone that a session used, according to `ready`.
#[track_caller]
fn used(finished: &Finished) -> String {
    assert_eq!(finished.code, Some(1), "{finished:?}");
    let events = finished.events();
    let ready = events.iter().find(|event| event["event"] == "ready");
    ready.unwrap()["device"]["id"].as_str().unwrap().into()
}

/// The session was refused, and tells why both to programs and to people.
#[track_caller]
fn assert_refused(finished: &Finished, reason: &str) {
    assert_eq!(finished.code, Some(5), "{finished:?}");
    assert_eq!(finished.stderr, format!("local-dict-ai: {reason}\n"));
    let events = finished.events();
    assert!(events.iter().all(|event| event["event"] != "ready"));
    let end = events.last().unwrap();
    assert_eq!(end["error_kind"], "mic_unavailable");
    assert_eq!(end["message"], reason);
}

const FALLBACK: &str = "local-dict-ai: the configured microphone \"usb audio\" is not connected: \
                        using the default one of the system\n";

#[test]
fn devices_list_marks_system_default() {
    let mut daemon = daemon("", &three());
    let list = |daemon: &Daemon| daemon.home.run(&["devices", "list"]);
    list(&daemon).assert(
        0,
        "* Built-in       built-in\n  Cuffie di Zoè  cuffie\n  USB Audio      usb\n",
    );
    let json = daemon.home.run(&["devices", "list", "--format", "json"]);
    json.assert(
        0,
        "[{\"id\":\"built-in\",\"name\":\"Built-in\",\"default\":true},\
          {\"id\":\"cuffie\",\"name\":\"Cuffie di Zoè\",\"default\":false},\
          {\"id\":\"usb\",\"name\":\"USB Audio\",\"default\":false}]\n",
    );
    daemon.connect(&json!([]));
    list(&daemon).assert(0, "no microphone is connected\n");
    let json = daemon.home.run(&["devices", "list", "--format", "json"]);
    json.assert(0, "[]\n");
    assert_eq!(daemon.count("opening"), 0);
}

#[test]
fn default_device_is_system_default_at_session_start() {
    let mut daemon = daemon("", &three());
    assert_eq!(used(&listen(&daemon, &[])), "built-in");
    daemon.connect(&devices(&["Built-in", "USB Audio"], "usb"));
    assert_eq!(used(&listen(&daemon, &[])), "usb");
    // The list would only take time.
    assert_eq!(daemon.count("listing"), 0);
}

#[test]
fn explicit_device_by_id_or_name_is_used() {
    // The name of the last one is the id of another.
    let connected = devices(&["USB Audio", "Cuffie di Zoè", "Other", "usb"], "other");
    let mut connected = connected.as_array().unwrap().clone();
    connected[3]["id"] = "confusing".into();
    let daemon = daemon("device = 'other'", &connected.into());
    for (wanted, id) in [
        ("cuffie", "cuffie"),
        ("Cuffie di Zoè", "cuffie"),
        ("CUFFIE DI ZOÈ", "cuffie"),
        ("usb", "usb"),
        ("USB", "confusing"),
    ] {
        let finished = listen(&daemon, &["--device", wanted]);
        assert_eq!(used(&finished), id, "{wanted}");
        assert_eq!(
            finished.stderr,
            "local-dict-ai: the maximum duration was reached\n"
        );
    }
    // Only for those sessions.
    assert_eq!(used(&listen(&daemon, &[])), "other");
}

#[test]
fn explicit_missing_device_exits_5() {
    // The configured one is no alternative.
    let mut daemon = daemon("device = 'usb'", &devices(&["USB Audio", "Other"], "usb"));
    assert_refused(
        &listen(&daemon, &["--device", "Cuffie"]),
        "there is no microphone \"Cuffie\"; available: \"USB Audio\" (usb), \"Other\" (other)",
    );
    daemon.connect(&json!([]));
    assert_refused(
        &listen(&daemon, &["--device", "Cuffie"]),
        "there is no microphone \"Cuffie\"; none is connected",
    );
    assert_eq!(daemon.count("opening"), 0);
    daemon.connect(&three());
    daemon.assert_reusable();
}

#[test]
fn ambiguous_name_exits_5_with_the_ids() {
    let twins = json!([
        {"id": "one", "name": "USB Audio", "default": true},
        {"id": "two", "name": "usb audio", "default": false},
    ]);
    let reason = "more than one microphone is named \"USB audio\", choose one by its id: \
                  \"USB Audio\" (one), \"usb audio\" (two)";
    // Also in the configuration: it is connected, but which one is it?
    let daemon = daemon("device = 'USB audio'", &twins);
    assert_refused(&listen(&daemon, &[]), reason);
    assert_refused(&listen(&daemon, &["--device", "USB audio"]), reason);
    assert_eq!(daemon.count("opening"), 0);
    assert_eq!(used(&listen(&daemon, &["--device", "two"])), "two");
}

#[test]
fn configured_missing_device_falls_back_to_system_default() {
    let configuration = "device = 'usb audio'";
    let mut daemon = daemon(configuration, &devices(&["Built-in"], "built-in"));
    let finished = listen(&daemon, &[]);
    assert_eq!(used(&finished), "built-in");
    assert!(finished.stderr.starts_with(FALLBACK), "{finished:?}");
    assert!(!finished.stdout.contains("not connected"), "{finished:?}");

    // device_connected_after_the_start_is_used
    daemon.connect(&three());
    let finished = listen(&daemon, &[]);
    assert_eq!(used(&finished), "usb");
    assert!(!finished.stderr.contains("microphone"), "{finished:?}");
    assert_eq!(used(&listen(&daemon, &["--device=cuffie"])), "cuffie");
}

#[test]
fn configured_device_that_does_not_open_is_an_error() {
    let home = Home::new();
    home.configure("device = 'usb'");
    let mut daemon = Daemon::start_in(
        home,
        &json!({
            "sessions": [{"open_error": "unavailable"}, mute()],
            "devices": three(),
        }),
    );
    // It is connected: another one would be a surprise.
    let reason = "no usable microphone: no device";
    assert_refused(&listen(&daemon, &[]), reason);
    assert_eq!(daemon.count("opening"), 1);
    daemon.assert_reusable();
}

/// A session whose microphone disappears after it was chosen.
fn unplugged_before_the_opening(configuration: &str, options: &[&str]) -> (Daemon, Finished) {
    let home = Home::new();
    home.configure(configuration);
    let mut daemon = Daemon::start_in(
        home,
        &json!({
            "sessions": [{"open_after": "microphone"}, mute()],
            "devices": three(),
        }),
    );
    let arguments = [&["--timeout=0.1"], options].concat();
    let session = daemon.home.listen(&arguments);
    daemon.wait("opening usb", 1);
    daemon.connect(&devices(&["Built-in"], "built-in"));
    daemon.open("microphone");
    let finished = session.finish();
    (daemon, finished)
}

#[test]
fn explicit_device_that_disappears_before_the_opening_exits_5() {
    // Even if it is the configured one too.
    let (mut daemon, finished) =
        unplugged_before_the_opening("device = 'usb'", &["--device", "USB Audio"]);
    assert_refused(
        &finished,
        "there is no microphone \"USB Audio\"; \
         available: \"Built-in\" (built-in), \"Cuffie di Zoè\" (cuffie)",
    );
    assert_eq!(daemon.count("opening"), 1);
    daemon.assert_reusable();
}

#[test]
fn configured_device_that_disappears_before_the_opening_falls_back() {
    let (mut daemon, finished) = unplugged_before_the_opening("device = 'usb audio'", &[]);
    assert_eq!(used(&finished), "built-in");
    assert!(finished.stderr.starts_with(FALLBACK), "{finished:?}");
    daemon.assert_reusable();
}

fn with_a_slow_list() -> Daemon {
    Daemon::start(&json!({
        "sessions": [mute()],
        "devices": three(),
        "list_after": "list",
    }))
}

fn list(daemon: &Daemon) -> Process {
    Process::spawn(&mut daemon.home.cli(&["devices", "list"]))
}

#[test]
fn slow_list_blocks_nothing_else() {
    let mut daemon = with_a_slow_list();
    let session = daemon.home.listen(&[]);
    session.event("ready");
    let first = list(&daemon);
    daemon.wait("listing", 1);
    let second = list(&daemon);

    assert_eq!(daemon.home.run(&["models", "list"]).code, Some(0));
    assert!(daemon.home.status().session.is_some());
    daemon.home.run(&["stop"]).assert(0, "");
    assert_eq!(session.finish().code, Some(1));
    daemon.assert_reusable();
    // And who tires of waiting can leave.
    drop(second);
    daemon.assert_reusable();

    daemon.open("list");
    let first = first.finish();
    assert_eq!((first.code, first.stdout.lines().count()), (Some(0), 3));
}

#[test]
fn session_cancelled_during_a_slow_list_does_not_open_the_microphone() {
    let mut daemon = with_a_slow_list();
    let session = daemon.home.listen(&["--device=usb"]);
    daemon.wait("listing", 1);
    promptly(|| {
        daemon.home.run(&["cancel"]).assert(0, "");
        assert_eq!(session.finish().code, Some(130));
    });
    // The next session waits, not in vain.
    let next = daemon.home.listen(&["--timeout=0.1"]);
    next.event("model_ready");
    assert_eq!(daemon.count("opening"), 0);
    daemon.open("list");
    assert_eq!(used(&next.finish()), "built-in");
    assert_eq!(daemon.count("opening"), 1);
}

#[test]
fn list_that_never_ends_does_not_hold_the_shutdown() {
    let daemon = with_a_slow_list();
    let list = list(&daemon);
    daemon.wait("listing", 1);
    let (_, stopped) = promptly(|| daemon.stop());
    assert_eq!(stopped.code, Some(0), "{stopped:?}");
    let list = list.finish();
    list.assert(70, "");
    assert!(list.stderr.contains("shutting down"), "{list:?}");
}
