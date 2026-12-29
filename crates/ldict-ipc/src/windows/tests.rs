//! What needs the names and the handles of the pipes, or many quick rounds.
//! Tests with more than one process are in `tests/windows_processes.rs`.

#![allow(unsafe_code)]

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::null_mut;
use std::sync::Barrier;
use std::thread;

use windows_sys::Win32::Security::{
    GetTokenInformation, RevertToSelf, SECURITY_IMPERSONATION_LEVEL, SecurityIdentification,
    TOKEN_QUERY, TokenImpersonationLevel,
};
use windows_sys::Win32::System::Pipes::ImpersonateNamedPipeClient;
use windows_sys::Win32::System::Threading::{GetCurrentThread, OpenThreadToken};

use super::*;

/// Enough for a slow machine; reached only by a failing test.
const LONG: Duration = Duration::from_secs(30);
const NO_WAIT: Duration = Duration::ZERO;

/// An address that no other test uses. Nothing is created on disk.
fn address(test: &str) -> PipeTransport {
    PipeTransport::new(Path::new(&format!(
        r"C:\local-dict-ai-test\{}\{test}",
        std::process::id()
    )))
}

fn connected(test: &str) -> (Connection, Connection) {
    let transport = address(test);
    let mut listener = transport.bind().unwrap();
    let client = transport.connect(NO_WAIT).unwrap();
    (client, listener.accept().unwrap())
}

fn read_all(connection: &mut Connection) -> Vec<u8> {
    let mut bytes = Vec::new();
    connection.reader.read_to_end(&mut bytes).unwrap();
    bytes
}

/// Sends a byte each way.
fn assert_works(a: &mut Connection, b: &mut Connection) {
    let mut buffer = [0; 1];
    a.writer.write_all(b"?").unwrap();
    b.reader.read_exact(&mut buffer).unwrap();
    b.writer.write_all(b"!").unwrap();
    a.reader.read_exact(&mut buffer).unwrap();
    assert_eq!(&buffer, b"!");
}

#[test]
fn a_closed_reader_is_noticed_without_writing() {
    let (mut reader, mut writer) = io::pipe().unwrap();
    assert_eq!(reader_is_gone(&writer), Some(false));
    writer.write_all(b"x").unwrap();
    assert_eq!(reader_is_gone(&writer), Some(false));
    let mut buffer = [0; 8];
    // The question left no trace.
    assert_eq!(reader.read(&mut buffer).unwrap(), 1);
    writer.write_all(b"unread").unwrap();
    drop(reader);
    assert_eq!(reader_is_gone(&writer), Some(true));
}

#[test]
fn a_closed_reader_of_a_named_pipe_is_noticed() {
    // Other programs often use a named pipe as the output of a process.
    let name = address("reader").name;
    let security = format!("D:P(A;;FA;;;{})", sys::current_user().unwrap());
    let reader = Pipe::create(&name, &security, true).unwrap();
    let writer = std::fs::OpenOptions::new().write(true).open(&name).unwrap();
    assert_eq!(reader_is_gone(&writer), Some(false));
    drop(reader);
    assert_eq!(reader_is_gone(&writer), Some(true));
}

#[test]
fn only_a_pipe_has_a_reader() {
    let file = tempfile::tempfile().unwrap();
    assert_eq!(reader_is_gone(&file), None);
    let null = std::fs::OpenOptions::new().write(true).open("NUL").unwrap();
    assert_eq!(reader_is_gone(&null), None);
}

/// Writes until the timeout and returns how much was accepted.
fn fill(writer: &mut dyn ConnectionWriter) -> usize {
    let mut total = 0;
    loop {
        match writer.write(&[7; 1000]) {
            Ok(count) => total += count,
            Err(error) => {
                assert_eq!(error.kind(), io::ErrorKind::TimedOut);
                return total;
            }
        }
    }
}

#[test]
fn hash_is_fnv1a() {
    assert_eq!(fnv1a([].into_iter()), 0x6c62272e07bb014262b821756295c58d);
    assert_eq!(
        fnv1a(b"a".iter().copied()),
        0xd228cb696f1a8caf78912b704e4a8964
    );
}

#[test]
fn name_ignores_case_and_kind_of_separator() {
    let name = |path: &str| PipeTransport::new(Path::new(path)).name;
    let expected = name(r"C:\Users\Niccolò\ΣΑΣ\local-dict-ai");
    assert_eq!(expected, name(r"c:\users\NICCOLÒ\σασ\LOCAL-DICT-AI"));
    assert_eq!(expected, name(r"C:/Users/Niccolò//ΣΑΣ/local-dict-ai/"));
    assert_ne!(expected, name(r"C:\Users\Niccolo\ΣΑΣ\local-dict-ai"));
    // Different files for NTFS, although Unicode has rules that unite them.
    assert_ne!(expected, name(r"C:\Users\Niccolò\σας\local-dict-ai"));
    assert_ne!(name(r"C:\straße"), name(r"C:\STRASSE"));

    // A daemon and a CLI from different builds must find each other.
    assert_eq!(
        name(r"C:\Users\someone\AppData\Local\local-dict-ai"),
        r"\\.\pipe\local-dict-ai-bb4150f54d8c7480eabd0b604d52b7e1"
    );
}

#[test]
fn pipe_created_with_reject_remote_and_first_instance() {
    let transport = address("flags");
    let local = transport.name.clone();

    // A pipe that is already there is not joined, not even one of this user.
    let squatter = Pipe::create(&local, "D:(A;;FA;;;WD)", true).unwrap();
    assert!(matches!(transport.bind(), Err(BindError::Insecure(_))));
    drop(squatter);

    let _listener = transport.bind().unwrap();
    let error = Pipe::create(&local, "D:(A;;FA;;;WD)", true).err().unwrap();
    assert_eq!(code(&error), Some(ERROR_ACCESS_DENIED));

    let remote = local.replace(r"\\.\", r"\\localhost\");
    let error = Pipe::open(&remote).err().unwrap();
    assert_eq!(code(&error), Some(ERROR_ACCESS_DENIED));
    // It was the flag, not the access list.
    drop(Pipe::open(&local).unwrap());
}

#[test]
fn only_the_current_user_has_access() {
    let user = sys::current_user().unwrap();
    let transport = address("access");
    let mut listener = transport.bind().unwrap();
    let assert_private = |name: &str| {
        let pipe = Pipe::open(name).unwrap();
        assert_eq!(pipe.owner().unwrap(), user);
        // SDDL may abbreviate the user, but the same way in both places.
        let security = pipe.security().unwrap();
        let (owner, _) = security[2..].split_once("D:").unwrap();
        assert_eq!(security, format!("O:{owner}D:P(A;;FA;;;{owner})"));
    };
    assert_private(&transport.guard_name());
    // The first instance, and one created by `accept`.
    assert_private(&transport.name);
    listener.accept().unwrap();
    assert_private(&transport.name);
}

#[test]
fn client_refuses_the_pipe_of_another_user() {
    // A pipe of the system that every user can open.
    let transport = PipeTransport {
        name: r"\\.\pipe\lsass".into(),
    };
    let start = Instant::now();
    loop {
        match transport.connect(NO_WAIT) {
            Err(ConnectError::Io(error)) => {
                assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
                assert!(error.to_string().contains("belongs to S-1-5-"), "{error}");
                return;
            }
            // Momentarily busy: there is no guard next to this pipe.
            Err(ConnectError::NotRunning) if start.elapsed() < LONG => {
                thread::sleep(Duration::from_millis(10));
            }
            Err(error) => panic!("{error}"),
            Ok(_) => panic!("connected to a pipe of the system"),
        }
    }
}

#[test]
fn server_can_identify_the_client_but_not_impersonate_it() {
    let name = address("impersonation").name;
    let server = Pipe::create(&name, "D:(A;;FA;;;WD)", true).unwrap();
    let client = Pipe::open(&name).unwrap();
    let mut done = Event::new().unwrap();
    let never = Event::new().unwrap();
    // The server must have read something before it can impersonate.
    client.write(b"x", &mut done, &never, None).unwrap();
    server.read(&mut [0; 1], &mut done, &never).unwrap();

    let mut token = null_mut();
    let mut level: SECURITY_IMPERSONATION_LEVEL = -1;
    // SAFETY: the handles are valid, the outputs have the sizes given, and the
    // thread takes its identity back before anything else happens.
    unsafe {
        assert_ne!(ImpersonateNamedPipeClient(server.as_raw_handle()), 0);
        let opened = OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, 1, &mut token);
        assert_ne!(RevertToSelf(), 0);
        assert_ne!(opened, 0);
        let token = OwnedHandle::from_raw_handle(token);
        let read = GetTokenInformation(
            token.as_raw_handle(),
            TokenImpersonationLevel,
            (&raw mut level).cast(),
            size_of_val(&level) as u32,
            &mut 0,
        );
        assert_ne!(read, 0);
    }
    assert_eq!(level, SecurityIdentification);
}

#[test]
fn two_daemons_race_exactly_one_survives() {
    const ROUNDS: usize = 300;
    let transport = address("race");
    let barrier = Barrier::new(4);
    let won = thread::scope(|scope| {
        let daemons: Vec<_> = (0..4)
            .map(|_| {
                scope.spawn(|| {
                    let mut won = Vec::new();
                    for round in 0..ROUNDS {
                        barrier.wait();
                        let result = transport.bind();
                        barrier.wait();
                        match result {
                            Ok(_) => won.push(round),
                            Err(BindError::AlreadyRunning) => {}
                            Err(error) => panic!("round {round}: {error}"),
                        }
                    }
                    won
                })
            })
            .collect();
        let mut won: Vec<_> = daemons
            .into_iter()
            .flat_map(|daemon| daemon.join().unwrap())
            .collect();
        won.sort_unstable();
        won
    });
    assert_eq!(won, Vec::from_iter(0..ROUNDS));
}

#[test]
fn concurrent_clients_never_see_pipe_busy() {
    const CLIENTS: usize = 8;
    const ROUNDS: usize = 200;
    let transport = address("busy");
    let mut listener = transport.bind().unwrap();
    let barrier = Barrier::new(CLIENTS);
    thread::scope(|scope| {
        for _ in 0..CLIENTS {
            scope.spawn(|| {
                for _ in 0..ROUNDS {
                    barrier.wait();
                    let mut client = transport.connect(LONG).unwrap();
                    client.writer.write_all(b"?").unwrap();
                    assert_eq!(read_all(&mut client), b"!");
                }
            });
        }
        for _ in 0..CLIENTS * ROUNDS {
            let mut server = listener.accept().unwrap();
            server.reader.read_exact(&mut [0; 1]).unwrap();
            server.writer.write_all(b"!").unwrap();
        }
    });
}

#[test]
fn client_waits_for_its_turn_at_most_the_timeout() {
    let transport = address("turn");
    let mut listener = transport.bind().unwrap();
    let mut first = transport.connect(NO_WAIT).unwrap();

    for timeout in [NO_WAIT, Duration::from_millis(120)] {
        let start = Instant::now();
        assert!(matches!(
            transport.connect(timeout),
            Err(ConnectError::TimedOut)
        ));
        assert!(start.elapsed() >= timeout);
    }

    let second = thread::spawn(move || transport.connect(Duration::MAX).unwrap());
    let mut server = listener.accept().unwrap();
    assert_works(&mut first, &mut server);
    let mut server = listener.accept().unwrap();
    assert_works(&mut second.join().unwrap(), &mut server);
}

#[test]
fn address_belongs_to_the_listener_and_not_to_its_connections() {
    let transport = address("ownership");
    let not_running = || matches!(transport.connect(LONG), Err(ConnectError::NotRunning));
    assert!(not_running());

    let mut listener = transport.bind().unwrap();
    assert!(matches!(transport.bind(), Err(BindError::AlreadyRunning)));
    let mut old_client = transport.connect(NO_WAIT).unwrap();
    let mut old_server = listener.accept().unwrap();
    let mut queued = transport.connect(NO_WAIT).unwrap();

    drop(listener);
    assert_eq!(read_all(&mut queued), b"");
    assert!(not_running());

    // A new daemon starts while a connection of the old one is still open.
    let mut listener = transport.bind().unwrap();
    assert!(matches!(transport.bind(), Err(BindError::AlreadyRunning)));
    let mut client = transport.connect(NO_WAIT).unwrap();
    assert_works(&mut client, &mut listener.accept().unwrap());
    assert_works(&mut old_client, &mut old_server);
}

#[test]
fn client_that_vanishes_before_accept_is_still_heard() {
    let transport = address("vanished");
    let mut listener = transport.bind().unwrap();
    let mut client = transport.connect(NO_WAIT).unwrap();
    client.writer.write_all(b"stop").unwrap();
    drop(client);
    assert_eq!(read_all(&mut listener.accept().unwrap()), b"stop");

    let mut client = transport.connect(LONG).unwrap();
    assert_works(&mut client, &mut listener.accept().unwrap());
}

#[test]
fn peer_reads_what_was_written_before_the_close() {
    let sent: Vec<u8> = (0..60_000).map(|i| i as u8).collect();
    for shutdown in [true, false] {
        for server_closes in [true, false] {
            let (client, server) = connected(&format!("last-{shutdown}-{server_closes}"));
            let (mut a, mut b) = if server_closes {
                (server, client)
            } else {
                (client, server)
            };
            // Unread bytes in the other direction are of no use to anyone.
            b.writer.write_all(b"unread").unwrap();
            a.writer.write_all(&sent).unwrap();
            if shutdown {
                a.writer.shutdown();
                a.writer.shutdown();
                assert_eq!(a.reader.read(&mut [0; 1]).unwrap(), 0);
                let error = a.writer.write(b"x").unwrap_err();
                assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
            } else {
                drop(a);
            }
            let error = b.writer.write(b"x").unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
            assert_eq!(read_all(&mut b), sent);
            let error = b.writer.write(b"x").unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
        }
    }
}

#[test]
fn dropping_one_half_keeps_the_connection_open() {
    let (a, mut b) = connected("half");
    let Connection { mut reader, writer } = a;
    drop(writer);
    b.writer.write_all(b"x").unwrap();
    reader.read_exact(&mut [0; 1]).unwrap();
    drop(reader);
    assert_eq!(read_all(&mut b), b"");
}

#[test]
fn empty_write_is_not_the_end_of_the_stream() {
    let transport = address("empty");
    let mut listener = transport.bind().unwrap();
    let client = Pipe::open(&transport.name).unwrap();
    let mut server = listener.accept().unwrap();
    let mut done = Event::new().unwrap();
    let never = Event::new().unwrap();
    for bytes in [&b""[..], b"x"] {
        client.write(bytes, &mut done, &never, None).unwrap();
    }
    drop(client);
    assert_eq!(server.writer.write(b"").unwrap(), 0);
    assert_eq!(read_all(&mut server), b"x");
}

#[test]
fn blocked_read_does_not_block_writes() {
    let (client, mut server) = connected("duplex");
    let Connection {
        mut reader,
        mut writer,
    } = client;
    let blocked = thread::spawn(move || {
        let mut buffer = [0; 1];
        reader.read_exact(&mut buffer).unwrap();
        buffer
    });
    // Long enough for the read to have started.
    thread::sleep(Duration::from_millis(50));
    for _ in 0..100 {
        writer.write_all(b"ping").unwrap();
        server.reader.read_exact(&mut [0; 4]).unwrap();
    }
    assert!(!blocked.is_finished());
    server.writer.write_all(b"!").unwrap();
    assert_eq!(&blocked.join().unwrap(), b"!");
}

#[test]
fn shutdown_wakes_up_the_local_reader_and_the_peer() {
    const ROUNDS: u64 = 300;
    let transport = address("shutdown");
    let mut listener = transport.bind().unwrap();
    for round in 0..ROUNDS {
        let client = transport.connect(LONG).unwrap();
        let mut server = listener.accept().unwrap();
        let Connection {
            mut reader,
            mut writer,
        } = client;
        let blocked = thread::spawn(move || {
            let count = reader.read(&mut [0; 1]).unwrap();
            (count, reader)
        });
        // Before, while and after the read starts.
        if round % 10 == 0 {
            thread::sleep(Duration::from_millis(2));
        } else {
            (0..round * 50).for_each(|_| std::hint::spin_loop());
        }
        writer.shutdown();
        // The peer does not depend on the local halves being dropped.
        assert_eq!(read_all(&mut server), b"");
        let (count, _reader) = blocked.join().unwrap();
        assert_eq!(count, 0);
    }
}

#[test]
fn write_times_out_when_the_peer_does_not_read() {
    let (mut a, mut b) = connected("timeout");
    assert!(a.writer.set_write_timeout(Some(NO_WAIT)).is_err());

    let timeout = Duration::from_millis(100);
    a.writer.set_write_timeout(Some(timeout)).unwrap();
    let start = Instant::now();
    let accepted = fill(&mut *a.writer);
    // The system may wake up a thread one clock tick, about 16 ms, too early.
    assert!(start.elapsed() >= timeout - Duration::from_millis(20));
    assert!(accepted > 0);

    // The connection survives, with the bytes that fitted.
    b.reader.read_exact(&mut vec![0; accepted]).unwrap();
    a.writer.write_all(b"after").unwrap();
    a.writer.shutdown();
    assert_eq!(read_all(&mut b), b"after");
}

#[test]
fn writes_that_time_out_leave_no_trace() {
    const TIMEOUTS: usize = 50;
    let (mut a, mut b) = connected("retry");
    a.writer
        .set_write_timeout(Some(Duration::from_millis(1)))
        .unwrap();
    // The period is a prime, so any lost or repeated piece shows.
    let byte = |i: usize| (i % 251) as u8;
    let pattern: Vec<u8> = (0..251 + 200_000).map(byte).collect();
    let writer = thread::spawn(move || {
        let (mut sent, mut timeouts) = (0, 0);
        while timeouts < TIMEOUTS {
            let bytes = &pattern[sent % 251..][..1 + sent % 200_000];
            match a.writer.write(bytes) {
                Ok(count) => sent += count,
                Err(error) => {
                    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
                    timeouts += 1;
                }
            }
        }
        a.writer.shutdown();
        sent
    });
    let mut received = 0;
    let mut buffer = vec![0; 40_000];
    loop {
        let size = 1 + received * 7 % buffer.len();
        let count = b.reader.read(&mut buffer[..size]).unwrap();
        if count == 0 {
            break;
        }
        for (i, value) in buffer[..count].iter().enumerate() {
            assert_eq!(*value, byte(received + i), "at {}", received + i);
        }
        received += count;
        if received % 3 == 0 {
            thread::sleep(Duration::from_millis(1));
        }
    }
    assert_eq!(received, writer.join().unwrap());
}

#[test]
fn blocked_write_ends_when_the_peer_reads_or_leaves() {
    for leaves in [false, true] {
        let (mut a, mut b) = connected(&format!("blocked-{leaves}"));
        a.writer
            .set_write_timeout(Some(Duration::from_millis(1)))
            .unwrap();
        let accepted = fill(&mut *a.writer);
        a.writer.set_write_timeout(None).unwrap();
        let blocked = thread::spawn(move || {
            let result = a.writer.write_all(&[8; 200_000]);
            drop(a);
            result
        });
        thread::sleep(Duration::from_millis(50));
        assert!(!blocked.is_finished());
        if leaves {
            drop(b);
            let error = blocked.join().unwrap().unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
        } else {
            assert_eq!(read_all(&mut b).len(), accepted + 200_000);
            blocked.join().unwrap().unwrap();
        }
    }
}
