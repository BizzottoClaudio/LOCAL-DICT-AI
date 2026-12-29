//! What cannot be observed through the public interface. The rest is in
//! `tests/unix_socket.rs`.

use std::process::Command;
use std::sync::mpsc;

use super::*;
#[cfg(target_os = "macos")]
use crate::paths::Paths;

const LONG: Duration = Duration::from_secs(30);

/// The other user is played by the listener, which expects someone else.
#[test]
fn clients_of_another_user_are_dropped_and_accept_goes_on() {
    let home = tempfile::tempdir().unwrap();
    let transport = UnixTransport::new(home.path());
    let mut listener = transport.listen().unwrap();
    listener.user = current_user() + 1;
    let (done, accepted) = mpsc::channel();
    thread::spawn(move || done.send(listener.accept().map(drop)));

    for _ in 0..3 {
        let mut client = transport.connect(LONG).unwrap();
        // The end of the stream: the listener has dropped it.
        assert_eq!(client.reader.read(&mut [0; 1]).unwrap(), 0);
        assert!(accepted.try_recv().is_err());
    }
}

/// macOS allows 103 bytes, and the defaults must leave room for the name of the
/// user.
#[test]
#[cfg(target_os = "macos")]
fn default_socket_fits_for_long_user_names() {
    let home = format!("/Users/{}", "u".repeat(38));
    let paths = Paths::resolve(|name| (name == "HOME").then(|| home.clone().into())).unwrap();
    let transport = UnixTransport::new(&paths.data);
    assert_eq!(transport.socket.as_os_str().len(), 103);
    transport.address().unwrap();
}

/// Alone in its process, because the other tests also change the umask.
#[test]
fn socket_file_is_born_private_and_the_umask_is_restored() {
    const ALONE: &str = "LOCAL_DICT_AI_IPC_TEST_UMASK";
    if std::env::var_os(ALONE).is_none() {
        let test = concat!(
            "unix::tests::",
            "socket_file_is_born_private_and_the_umask_is_restored"
        );
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test])
            .env(ALONE, "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "{stdout}");
        assert!(stdout.contains("1 passed"), "{stdout}");
        return;
    }

    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("socket");
    let permissive = Mode::WGRP | Mode::WOTH;
    let original = umask(permissive);
    let listener = UnixListener::from(new_socket().unwrap());
    let result = bind_private(&listener, &SocketAddrUnix::new(&path).unwrap());
    let restored = umask(original);

    result.unwrap();
    assert_eq!(fs::metadata(&path).unwrap().mode() & 0o077, 0);
    assert_eq!(restored, permissive);
}

/// A process being started holds copies of the descriptors for a while; here
/// the copy is in this process.
#[test]
fn dropped_listener_frees_the_address_despite_a_copy_of_the_lock() {
    let home = tempfile::tempdir().unwrap();
    let transport = UnixTransport::new(home.path());
    let listener = transport.listen().unwrap();
    let _copy = listener._lock.0.try_clone().unwrap();
    assert!(matches!(transport.bind(), Err(BindError::AlreadyRunning)));
    drop(listener);
    transport.bind().unwrap();
}
