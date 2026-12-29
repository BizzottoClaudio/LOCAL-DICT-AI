//! The Unix transport on real sockets and processes.
#![cfg(unix)]

use std::fs::{self, Permissions};
use std::io::{self, BufRead, BufReader, ErrorKind, Read, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Barrier, mpsc};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ldict_ipc::unix::UnixTransport;
use ldict_ipc::{BindError, ConnectError, Connection, Listener, Transport};
use rustix::io::Errno;
use rustix::net::{self, AddressFamily, SocketAddrUnix, SocketType};
use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
use tempfile::TempDir;

/// Long enough to never expire in a test that works.
const LONG: Duration = Duration::from_secs(30);
/// Time given to a thread to block, where nothing can tell when it has.
const SETTLE: Duration = Duration::from_millis(50);

fn home() -> (TempDir, UnixTransport) {
    let home = tempfile::tempdir().unwrap();
    let transport = UnixTransport::new(home.path());
    (home, transport)
}

fn directory(home: &Path) -> PathBuf {
    home.join("run")
}

fn socket(home: &Path) -> PathBuf {
    home.join("run/ldictd.sock")
}

fn mode(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().mode() & 0o7777
}

/// Leaves the socket file that a killed daemon would leave.
fn leave_orphan(home: &Path) {
    fs::create_dir_all(directory(home)).unwrap();
    // Never listening: a process that another test is starting can hold a copy
    // of the socket for a while, and would seem a living daemon.
    let orphan = net::socket(AddressFamily::UNIX, SocketType::STREAM, None).unwrap();
    net::bind(&orphan, &SocketAddrUnix::new(socket(home)).unwrap()).unwrap();
    assert!(socket(home).exists());
}

fn pair() -> (Connection, Connection) {
    let (_home, transport) = home();
    let mut listener = transport.bind().unwrap();
    let client = transport.connect(LONG).unwrap();
    (client, listener.accept().unwrap())
}

fn read_all(connection: &mut Connection) -> Vec<u8> {
    let mut bytes = Vec::new();
    connection.reader.read_to_end(&mut bytes).unwrap();
    bytes
}

/// Writes until there is no more room.
fn fill(connection: &mut Connection) -> usize {
    let writer = &mut connection.writer;
    writer
        .set_write_timeout(Some(Duration::from_millis(1)))
        .unwrap();
    let mut written = 0;
    loop {
        match writer.write(&[b'x'; 4096]) {
            Ok(count) => written += count,
            Err(error) => {
                assert_eq!(error.kind(), ErrorKind::TimedOut);
                writer.set_write_timeout(None).unwrap();
                return written;
            }
        }
    }
}

/// A connection made now reaches this listener.
fn assert_reachable(transport: &UnixTransport, listener: &mut dyn Listener) {
    let mut client = transport.connect(LONG).unwrap();
    client.writer.write_all(b"hello").unwrap();
    client.writer.shutdown();
    assert_eq!(read_all(&mut listener.accept().unwrap()), b"hello");
}

fn assert_already_running(result: Result<Box<dyn Listener>, BindError>) {
    assert!(matches!(result, Err(BindError::AlreadyRunning)));
}

#[track_caller]
fn assert_insecure(result: Result<Box<dyn Listener>, BindError>) {
    match result {
        Err(BindError::Insecure(_)) => {}
        Err(error) => panic!("unexpected error: {error:?}"),
        Ok(_) => panic!("the address was accepted"),
    }
}

// ---------------------------------------------------------------------------
// Other processes: this same executable, running only `child_process`.

const CHILD_VARIABLE: &str = "LDICT_IPC_TEST_CHILD";

struct Process {
    child: Child,
    commands: ChildStdin,
    answers: BufReader<ChildStderr>,
}

impl Process {
    fn spawn(role: &str) -> Self {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "child_process", "--nocapture"])
            .env(CHILD_VARIABLE, role)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        Self {
            commands: child.stdin.take().unwrap(),
            answers: BufReader::new(child.stderr.take().unwrap()),
            child,
        }
    }

    fn send(&mut self, command: &str) {
        writeln!(self.commands, "{command}").unwrap();
    }

    fn answer(&mut self) -> String {
        let mut line = String::new();
        self.answers.read_line(&mut line).unwrap();
        line.trim_end().to_owned()
    }

    fn bind(&mut self, home: &Path, at: Duration) {
        self.send(&format!("{} {}", at.as_nanos(), home.display()));
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn now() -> Duration {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap()
}

/// Not a test by itself: the body of the processes started by the others.
#[test]
fn child_process() {
    match std::env::var(CHILD_VARIABLE).as_deref() {
        Ok("daemon") => daemon_process(),
        Ok("sigpipe") => sigpipe_process(),
        Ok("descriptors") => descriptors_process(),
        _ => {}
    }
}

/// For every line `<time> <home>`: binds at that time and says how it went.
/// The winner serves one client, then waits for a line and leaves.
fn daemon_process() {
    let mut lines = io::stdin().lines().map(Result::unwrap);
    while let Some(line) = lines.next() {
        let (at, home) = line.split_once(' ').unwrap();
        let at = Duration::from_nanos(at.parse().unwrap());
        let transport = UnixTransport::new(Path::new(home));
        while now() < at {
            std::hint::spin_loop();
        }
        match transport.bind() {
            Ok(mut listener) => {
                eprintln!("won");
                let mut client = listener.accept().unwrap();
                write!(client.writer, "{}", std::process::id()).unwrap();
                drop(client);
                lines.next();
                drop(listener);
                eprintln!("left");
            }
            Err(BindError::AlreadyRunning) => eprintln!("already running"),
            Err(error) => eprintln!("{error:?}"),
        }
    }
}

// ---------------------------------------------------------------------------
// One daemon at a time

#[test]
fn address_belongs_to_one_listener_at_a_time() {
    let (home, transport) = home();
    let mut listener = transport.bind().unwrap();
    assert_already_running(transport.bind());
    assert_already_running(UnixTransport::new(home.path()).bind());
    assert_reachable(&transport, &mut *listener);

    drop(listener);
    assert!(!socket(home.path()).exists());
    let mut listener = transport.bind().unwrap();
    assert_reachable(&transport, &mut *listener);
}

#[test]
fn each_data_directory_has_its_own_daemon() {
    let ((_a, first), (_b, second)) = (home(), home());
    let _first = first.bind().unwrap();
    let _second = second.bind().unwrap();
}

#[test]
fn stale_socket_file_is_recovered() {
    let (home, transport) = home();
    leave_orphan(home.path());
    let mut listener = transport.bind().unwrap();
    assert_reachable(&transport, &mut *listener);
}

#[test]
fn killed_daemon_is_replaced() {
    let (home, transport) = home();
    let mut daemon = Process::spawn("daemon");
    daemon.bind(home.path(), Duration::ZERO);
    assert_eq!(daemon.answer(), "won");
    assert_already_running(transport.bind());

    let mut client = transport.connect(LONG).unwrap();
    assert_eq!(
        read_all(&mut client),
        daemon.child.id().to_string().as_bytes()
    );
    // This one is in the queue when the daemon dies.
    let mut queued = transport.connect(LONG).unwrap();

    drop(daemon);
    assert_eq!(read_all(&mut queued), b"");
    assert!(socket(home.path()).exists());
    assert!(matches!(
        transport.connect(LONG),
        Err(ConnectError::NotRunning)
    ));
    let mut listener = transport.bind().unwrap();
    assert_reachable(&transport, &mut *listener);
}

#[test]
fn two_daemons_race_exactly_one_survives() {
    let mut daemons: Vec<_> = (0..4).map(|_| Process::spawn("daemon")).collect();
    for round in 0..300 {
        let (home, transport) = home();
        // With nothing on disk, with an orphan, and after an orderly exit.
        match round % 3 {
            0 => {}
            1 => leave_orphan(home.path()),
            _ => drop(transport.bind().unwrap()),
        }

        let at = now() + Duration::from_millis(1);
        for daemon in &mut daemons {
            daemon.bind(home.path(), at);
        }
        let answers: Vec<_> = daemons.iter_mut().map(Process::answer).collect();
        let winners: Vec<_> = (0..daemons.len())
            .filter(|&i| answers[i] == "won")
            .collect();
        let losers = answers.iter().filter(|a| *a == "already running").count();
        assert_eq!(
            (winners.len(), losers),
            (1, daemons.len() - 1),
            "round {round}: {answers:?}"
        );

        let winner = &mut daemons[winners[0]];
        let mut client = transport.connect(LONG).unwrap();
        assert_eq!(
            read_all(&mut client),
            winner.child.id().to_string().as_bytes(),
            "round {round}"
        );
        winner.send("leave");
        assert_eq!(winner.answer(), "left");
        assert!(!socket(home.path()).exists());
    }
}

/// A daemon that leaves must not take away the socket of the next one.
#[test]
fn daemons_that_come_and_go_are_never_two() {
    let (_home, transport) = home();
    let alive = AtomicUsize::new(0);
    let barrier = Barrier::new(4);
    thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                barrier.wait();
                let mut turns = 0;
                while turns < 200 {
                    match transport.bind() {
                        Ok(mut listener) => {
                            assert_eq!(alive.fetch_add(1, Ordering::SeqCst), 0);
                            assert_reachable(&transport, &mut *listener);
                            alive.fetch_sub(1, Ordering::SeqCst);
                            drop(listener);
                            turns += 1;
                        }
                        Err(BindError::AlreadyRunning) => thread::yield_now(),
                        Err(error) => panic!("{error:?}"),
                    }
                }
            });
        }
    });
}

#[test]
fn deleted_files_do_not_confuse_daemons() {
    let (home, transport) = home();
    let mut first = transport.bind().unwrap();
    fs::remove_file(home.path().join("run/ldictd.lock")).unwrap();
    assert_already_running(transport.bind());
    // `bind` asked who was there.
    drop(first.accept().unwrap());
    assert_reachable(&transport, &mut *first);

    fs::remove_dir_all(directory(home.path())).unwrap();
    let mut second = transport.bind().unwrap();
    drop(first);
    assert_reachable(&transport, &mut *second);
}

// ---------------------------------------------------------------------------
// Permissions

#[test]
fn socket_dir_is_0700_and_socket_0600() {
    let (home, _) = home();
    // The data directory does not exist yet either.
    let data = home.path().join("a/b");
    let _listener = UnixTransport::new(&data).bind().unwrap();
    assert_eq!(mode(&data), 0o700);
    assert_eq!(mode(&directory(&data)), 0o700);
    assert_eq!(mode(&socket(&data)), 0o600);
    assert_eq!(mode(&data.join("run/ldictd.lock")), 0o600);
}

#[test]
fn existing_0755_dir_is_tightened_at_startup() {
    for permissions in [0o755, 0o777, 0o500] {
        let (home, transport) = home();
        let directory = directory(home.path());
        fs::create_dir(&directory).unwrap();
        fs::set_permissions(&directory, Permissions::from_mode(permissions)).unwrap();
        let _listener = transport.bind().unwrap();
        assert_eq!(mode(&directory), 0o700, "from {permissions:o}");
    }
}

#[test]
fn directory_that_is_not_a_real_one_is_refused() {
    let (home, transport) = home();
    let (target, run) = (home.path().join("target"), directory(home.path()));

    symlink(&target, &run).unwrap();
    assert_insecure(transport.bind());
    assert!(!target.exists());

    fs::create_dir(&target).unwrap();
    fs::set_permissions(&target, Permissions::from_mode(0o755)).unwrap();
    assert_insecure(transport.bind());
    assert_eq!(mode(&target), 0o755);
    assert_eq!(fs::read_dir(&target).unwrap().count(), 0);

    fs::remove_file(&run).unwrap();
    fs::write(&run, "").unwrap();
    assert_insecure(transport.bind());
}

#[test]
fn directory_of_another_user_is_refused() {
    // A directory called `run` that belongs to root on every system.
    let data = Path::new(if cfg!(target_os = "macos") {
        "/private/var"
    } else {
        "/"
    });
    if rustix::process::geteuid().is_root() {
        return;
    }
    assert_eq!(fs::symlink_metadata(directory(data)).unwrap().uid(), 0);
    assert_insecure(UnixTransport::new(data).bind());
}

#[test]
fn only_sockets_are_removed() {
    let (home, transport) = home();
    let (path, target) = (socket(home.path()), home.path().join("target"));
    fs::create_dir(directory(home.path())).unwrap();

    fs::write(&path, "precious").unwrap();
    assert_insecure(transport.bind());
    assert_eq!(fs::read(&path).unwrap(), b"precious");

    fs::remove_file(&path).unwrap();
    symlink(&target, &path).unwrap();
    assert_insecure(transport.bind());
    assert!(path.is_symlink());
}

#[test]
fn lock_that_is_not_a_regular_file_is_refused_without_blocking() {
    let (home, transport) = home();
    let (lock, target) = (
        home.path().join("run/ldictd.lock"),
        home.path().join("target"),
    );
    // Makes `connect` look at the lock.
    leave_orphan(home.path());
    let check = || {
        let transport = transport.clone();
        let (done, result) = mpsc::channel();
        thread::spawn(move || {
            assert!(matches!(
                transport.connect(LONG),
                Err(ConnectError::NotRunning)
            ));
            done.send(transport.bind()).unwrap();
        });
        assert_insecure(result.recv_timeout(LONG).expect("the lock file blocks"));
    };

    let status = Command::new("mkfifo").arg(&lock).status().unwrap();
    assert!(status.success());
    check();

    fs::remove_file(&lock).unwrap();
    symlink(&target, &lock).unwrap();
    check();
    assert!(!target.exists());
    fs::write(&target, "").unwrap();
    check();

    fs::remove_file(&lock).unwrap();
    fs::create_dir(&lock).unwrap();
    check();
}

/// macOS allows hard links to the files of others, which stay theirs.
#[test]
#[cfg(target_os = "macos")]
fn files_of_another_user_are_refused() {
    if rustix::process::geteuid().is_root() {
        return;
    }
    for (name, original) in [
        ("ldictd.sock", "/private/var/run/mDNSResponder"),
        ("ldictd.lock", "/private/etc/hosts"),
    ] {
        let (home, transport) = home();
        let path = directory(home.path()).join(name);
        fs::create_dir(directory(home.path())).unwrap();
        fs::hard_link(original, &path).unwrap();
        assert_eq!(fs::symlink_metadata(&path).unwrap().uid(), 0);
        assert_insecure(transport.bind());
        assert!(path.exists(), "{name}");
    }
}

#[test]
fn too_long_path_is_a_clear_error() {
    let (home, _) = home();
    let data = home.path().join("x".repeat(100));
    let transport = UnixTransport::new(&data);

    let Err(BindError::Io(error)) = transport.bind() else {
        panic!("the address was accepted");
    };
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    let message = error.to_string();
    assert!(message.contains("too long"), "{message}");
    assert!(message.contains(data.to_str().unwrap()), "{message}");
    assert!(!data.exists());

    assert!(matches!(
        transport.connect(LONG),
        Err(ConnectError::Io(error)) if error.kind() == ErrorKind::InvalidInput
    ));
}

#[test]
fn every_path_that_is_not_too_long_works() {
    let (home, _) = home();
    let mut accepted = 0;
    for length in 1..=100 {
        let data = home.path().join("x".repeat(length));
        let transport = UnixTransport::new(&data);
        match transport.bind() {
            Ok(mut listener) => {
                assert_eq!(accepted, length - 1);
                accepted = length;
                assert_reachable(&transport, &mut *listener);
                assert_already_running(transport.bind());
            }
            Err(BindError::Io(error)) => assert_eq!(error.kind(), ErrorKind::InvalidInput),
            Err(error) => panic!("{error:?}"),
        }
    }
    assert!((1..100).contains(&accepted), "{accepted}");
}

// ---------------------------------------------------------------------------
// Clients

#[test]
fn connect_fails_at_once_without_a_daemon() {
    let (home, transport) = home();
    let start = Instant::now();
    let not_running = || {
        assert!(matches!(
            transport.connect(LONG),
            Err(ConnectError::NotRunning)
        ));
    };
    not_running();
    leave_orphan(home.path());
    not_running();
    // The lock file of a dead daemon is there, but nobody holds it.
    drop(transport.bind().unwrap());
    leave_orphan(home.path());
    not_running();
    assert!(start.elapsed() < LONG);
}

/// The daemon of another user is played by a service of the system.
#[test]
fn daemon_of_another_user_is_refused() {
    let services = [
        "/private/var/run/mDNSResponder",
        "/run/systemd/journal/stdout",
        "/run/dbus/system_bus_socket",
    ];
    let service = services.iter().find(|path| Path::new(path).exists());
    let Some(service) = service.filter(|_| !rustix::process::geteuid().is_root()) else {
        // A container without services, or nobody is another user.
        assert!(!cfg!(target_os = "macos") || rustix::process::geteuid().is_root());
        return;
    };
    let (home, transport) = home();
    fs::create_dir(directory(home.path())).unwrap();
    symlink(service, socket(home.path())).unwrap();
    match transport.connect(LONG) {
        Err(ConnectError::Io(error)) => {
            assert_eq!(error.kind(), ErrorKind::PermissionDenied);
            // Said by the check, not by the permissions of the service.
            assert!(error.to_string().contains("belongs to"), "{error}");
        }
        Err(error) => panic!("unexpected error: {error:?}"),
        Ok(_) => panic!("{service} was taken for the daemon"),
    }
}

/// In its own process, because it takes every descriptor.
#[test]
fn accept_waits_for_free_descriptors() {
    let mut process = Process::spawn("descriptors");
    assert_eq!(process.answer(), "accepted");
    assert!(process.child.wait().unwrap().success());
}

fn descriptors_process() {
    let limit = Rlimit {
        current: Some(64),
        ..getrlimit(Resource::Nofile)
    };
    setrlimit(Resource::Nofile, limit).unwrap();

    let (_home, transport) = home();
    let mut listener = transport.bind().unwrap();
    let mut client = transport.connect(LONG).unwrap();
    client.writer.write_all(b"hello").unwrap();
    client.writer.shutdown();

    let mut hoard = Vec::new();
    let error = loop {
        match fs::File::open("/dev/null") {
            Ok(file) => hoard.push(file),
            Err(error) => break error,
        }
    };
    assert_eq!(Errno::from_io_error(&error), Some(Errno::MFILE));

    let accepting = thread::spawn(move || read_all(&mut listener.accept().unwrap()));
    thread::sleep(SETTLE);
    assert!(!accepting.is_finished());
    drop(hoard);
    assert_eq!(accepting.join().unwrap(), b"hello");
    eprintln!("accepted");
}

#[test]
fn client_waits_for_room_in_the_queue() {
    let (_home, transport) = home();
    let mut listener = transport.bind().unwrap();
    let mut queued = Vec::new();
    let error = loop {
        match transport.connect(Duration::ZERO) {
            Ok(client) => queued.push(client),
            Err(error) => break error,
        }
        assert!(queued.len() < 1000, "the queue has no end");
    };
    assert!(matches!(error, ConnectError::TimedOut), "{error:?}");
    assert!(queued.len() >= 8, "only {} clients queued", queued.len());

    let start = Instant::now();
    let timeout = Duration::from_millis(30);
    assert!(matches!(
        transport.connect(timeout),
        Err(ConnectError::TimedOut)
    ));
    assert!(start.elapsed() >= timeout);

    thread::scope(|scope| {
        let waiting = scope.spawn(|| transport.connect(LONG).map(drop));
        thread::sleep(SETTLE);
        assert!(!waiting.is_finished());
        listener.accept().unwrap();
        waiting.join().unwrap().unwrap();
    });
}

#[test]
fn queued_clients_see_the_daemon_leave() {
    let (_home, transport) = home();
    let listener = transport.bind().unwrap();
    let mut queued = transport.connect(LONG).unwrap();
    queued.writer.write_all(b"anybody?").unwrap();
    drop(listener);
    assert_eq!(read_all(&mut queued), b"");
    let error = queued.writer.write(b"x").unwrap_err();
    assert_eq!(error.kind(), ErrorKind::BrokenPipe);
    assert!(matches!(
        transport.connect(LONG),
        Err(ConnectError::NotRunning)
    ));
}

#[test]
fn client_that_vanishes_is_not_an_error() {
    let (_home, transport) = home();
    let mut listener = transport.bind().unwrap();
    drop(transport.connect(LONG).unwrap());
    let mut last_words = transport.connect(LONG).unwrap();
    last_words.writer.write_all(b"last words").unwrap();
    drop(last_words);
    let mut present = transport.connect(LONG).unwrap();
    present.writer.write_all(b"present").unwrap();
    present.writer.shutdown();

    let mut received = Vec::new();
    while received.last().is_none_or(|bytes| bytes != b"present") {
        let mut server = listener.accept().unwrap();
        received.push(read_all(&mut server));
        if received.last().unwrap() != b"present" {
            let error = server.writer.write(b"x").unwrap_err();
            assert_eq!(error.kind(), ErrorKind::BrokenPipe);
        }
    }
    assert_eq!(received, [&b""[..], b"last words", b"present"]);
}

// ---------------------------------------------------------------------------
// Streams

#[test]
fn both_directions_carry_more_than_the_buffers_at_once() {
    let (a, b) = pair();
    let sent: Vec<u8> = (0..=255).cycle().take(3 << 20).collect();
    thread::scope(|scope| {
        for (mut reader, mut writer) in [(a.reader, b.writer), (b.reader, a.writer)] {
            let sent = &sent;
            scope.spawn(move || {
                writer.write_all(sent).unwrap();
                writer
            });
            scope.spawn(move || {
                let mut received = vec![0; sent.len()];
                reader.read_exact(&mut received).unwrap();
                assert!(received == *sent);
                reader
            });
        }
    });
}

#[test]
fn peer_reads_what_was_written_before_the_close() {
    for shutdown in [true, false] {
        // What the closing side has not read must not turn into an error.
        for unread in [true, false] {
            let (mut a, mut b) = pair();
            if unread {
                b.writer.write_all(b"unread").unwrap();
            }
            a.writer.write_all(b"last words").unwrap();
            // Kept until the end if closed by `shutdown`.
            let a = if shutdown {
                a.writer.shutdown();
                a.writer.shutdown();
                Some(a)
            } else {
                drop(a);
                None
            };
            let error = b.writer.write(b"x").unwrap_err();
            assert_eq!(error.kind(), ErrorKind::BrokenPipe);
            assert_eq!(read_all(&mut b), b"last words");
            assert_eq!(read_all(&mut b), b"");
            let error = b.writer.write(b"x").unwrap_err();
            assert_eq!(error.kind(), ErrorKind::BrokenPipe);

            if let Some(mut a) = a {
                assert_eq!(read_all(&mut a), b"");
                let error = a.writer.write(b"x").unwrap_err();
                assert_eq!(error.kind(), ErrorKind::BrokenPipe);
            }
        }
    }
}

#[test]
fn dropping_one_half_keeps_the_connection_open() {
    let (a, mut b) = pair();
    let Connection { mut reader, writer } = a;
    drop(writer);
    b.writer.write_all(b"x").unwrap();
    let mut buffer = [0; 1];
    reader.read_exact(&mut buffer).unwrap();
    drop(reader);
    assert_eq!(read_all(&mut b), b"");

    let (a, mut b) = pair();
    let Connection { reader, mut writer } = a;
    drop(reader);
    b.writer.write_all(b"nobody reads this").unwrap();
    writer.write_all(b"x").unwrap();
    drop(writer);
    assert_eq!(read_all(&mut b), b"x");
}

#[test]
fn shutdown_wakes_up_the_local_reader() {
    let (a, _b) = pair();
    let Connection {
        mut reader,
        mut writer,
    } = a;
    let (done, result) = mpsc::channel();
    thread::spawn(move || done.send(reader.read(&mut [0; 1]).unwrap()));
    thread::sleep(SETTLE);
    assert!(result.try_recv().is_err());
    writer.shutdown();
    assert_eq!(result.recv_timeout(LONG), Ok(0));
}

#[test]
fn write_times_out_when_the_peer_does_not_read() {
    let (mut a, mut b) = pair();
    let written = fill(&mut a);
    assert!(written > 0);

    let timeout = Duration::from_millis(100);
    a.writer.set_write_timeout(Some(timeout)).unwrap();
    let start = Instant::now();
    let error = a.writer.write(b"x").unwrap_err();
    assert_eq!(error.kind(), ErrorKind::TimedOut);
    assert!(start.elapsed() >= timeout);
    assert!(start.elapsed() < LONG);

    // The connection survives, with the bytes that fitted.
    b.reader.read_exact(&mut vec![0; written]).unwrap();
    a.writer.write_all(b"ok").unwrap();
    let mut buffer = [0; 2];
    b.reader.read_exact(&mut buffer).unwrap();
    assert_eq!(&buffer, b"ok");

    let error = a.writer.set_write_timeout(Some(Duration::ZERO));
    assert_eq!(error.unwrap_err().kind(), ErrorKind::InvalidInput);
    a.writer.set_write_timeout(Some(Duration::MAX)).unwrap();
    a.writer.write_all(b"ok").unwrap();
}

#[test]
fn blocked_write_resumes_when_the_peer_reads() {
    let (mut a, mut b) = pair();
    let written = fill(&mut a);
    let writer = thread::spawn(move || {
        a.writer.write_all(b"at last").unwrap();
        a.writer.shutdown();
    });
    thread::sleep(SETTLE);
    assert!(!writer.is_finished());
    let received = read_all(&mut b);
    assert_eq!(&received[written..], b"at last");
    writer.join().unwrap();
}

#[test]
fn blocked_write_fails_when_the_connection_closes() {
    #[derive(Debug, Clone, Copy)]
    enum Closing {
        PeerShutdown,
        PeerDrop,
    }
    for closing in [Closing::PeerShutdown, Closing::PeerDrop] {
        let (mut a, mut b) = pair();
        fill(&mut a);
        // Unread input must neither wake up the writer nor hide the close.
        b.writer.write_all(b"unread").unwrap();
        let (done, result) = mpsc::channel();
        let writer = thread::spawn(move || {
            done.send(a.writer.write(b"x").map_err(|error| error.kind()))
                .unwrap();
            a
        });
        thread::sleep(SETTLE);
        assert!(result.try_recv().is_err(), "{closing:?}");
        let _b = match closing {
            Closing::PeerShutdown => {
                b.writer.shutdown();
                Some(b)
            }
            Closing::PeerDrop => {
                drop(b);
                None
            }
        };
        assert_eq!(
            result.recv_timeout(LONG),
            Ok(Err(ErrorKind::BrokenPipe)),
            "{closing:?}"
        );
        assert_eq!(read_all(&mut writer.join().unwrap()), b"unread");
    }
}

#[test]
fn empty_reads_and_writes_do_not_block() {
    let (mut a, _b) = pair();
    assert_eq!(a.reader.read(&mut []).unwrap(), 0);
    fill(&mut a);
    assert_eq!(a.writer.write(&[]).unwrap(), 0);
}

/// Rust programs ignore SIGPIPE, unless someone restores it.
#[test]
fn broken_pipe_does_not_kill_the_process() {
    let mut process = Process::spawn("sigpipe");
    assert_eq!(process.answer(), "survived");
    assert!(process.child.wait().unwrap().success());
}

fn sigpipe_process() {
    sigpipe::reset();
    for server_writes in [true, false] {
        // Many attempts, because `poll` may notice the close before `send`.
        for _ in 0..200 {
            let (client, server) = pair();
            let (mut writing, closing) = if server_writes {
                (server, client)
            } else {
                (client, server)
            };
            let closer = thread::spawn(move || drop(closing));
            let error = loop {
                if let Err(error) = writing.writer.write(b"x") {
                    break error;
                }
            };
            assert_eq!(error.kind(), ErrorKind::BrokenPipe);
            closer.join().unwrap();
        }
    }
    eprintln!("survived");
}
