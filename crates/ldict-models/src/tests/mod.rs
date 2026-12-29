mod server;

use std::cell::Cell;
use std::fs;
use std::io::{self, BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use proptest::prelude::*;
use rustls::ServerConfig;
use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use ureq::tls::{Certificate, RootCerts};

use self::server::{Reply, Request, Server};
use crate::store::{hex, verify};
use crate::{Backend, CATALOG, Error, Model, Progress, SUGGESTED, State, Store, find};

const FILE: &[u8] = b"The quick brown fox jumps over the lazy dog, then dictates it.";

fn model() -> Model {
    Model {
        id: "tiny",
        name: "Tiny",
        url_path: "some/path/tiny.gguf",
        file: "tiny.gguf",
        size: FILE.len() as u64,
        sha256: hex(&Sha256::digest(FILE)).leak(),
        license: "MIT",
        languages: &["it"],
        min_backend: Backend::Cpu,
    }
}

struct Fixture {
    store: Store,
    model: Model,
    server: Server,
    directory: TempDir,
}

impl Fixture {
    fn new(answer: impl FnMut(&Request) -> Reply + Send + 'static) -> Self {
        Self::with_server(Server::start(answer))
    }

    /// Answers with each reply in turn, then correctly.
    fn scripted(replies: Vec<Reply>) -> Self {
        let mut replies = replies.into_iter();
        Self::new(move |request| {
            replies
                .next()
                .unwrap_or_else(|| Reply::honest(request, FILE))
        })
    }

    fn with_server(server: Server) -> Self {
        let directory = tempfile::tempdir().unwrap();
        Self {
            store: Store::new(directory.path().join("models")).with_base_url(&server.url),
            model: model(),
            server,
            directory,
        }
    }

    fn pull(&self) -> Result<PathBuf, Error> {
        self.store.pull(&self.model, &mut |_| {}, &|| false)
    }

    fn part(&self) -> PathBuf {
        self.store.path(&self.model).with_extension("gguf.part")
    }

    fn leave_part(&self, bytes: &[u8]) {
        fs::create_dir_all(self.part().parent().unwrap()).unwrap();
        fs::write(self.part(), bytes).unwrap();
    }

    /// The property of `TEST-PLAN.md`.
    fn final_file_is_right_or_absent(&self) -> bool {
        match fs::read(self.store.path(&self.model)) {
            Ok(bytes) => bytes == FILE,
            Err(error) => error.kind() == io::ErrorKind::NotFound,
        }
    }

    #[track_caller]
    fn assert_complete(&self) {
        assert_eq!(fs::read(self.store.path(&self.model)).unwrap(), FILE);
        assert!(!self.part().exists());
        assert_eq!(self.store.state(&self.model).unwrap(), State::Present);
    }

    #[track_caller]
    fn assert_no_final_file(&self) {
        assert!(!self.store.path(&self.model).exists());
    }
}

/// The whole file, with the size declared.
fn whole(bytes: &[u8]) -> Reply {
    Reply::new(200, &[format!("Content-Length: {}", bytes.len())], bytes)
}

#[test]
fn catalog_is_well_formed() {
    let mut ids: Vec<_> = CATALOG.iter().map(|model| model.id).collect();
    ids.dedup();
    assert_eq!(ids.len(), 4);
    for model in CATALOG {
        assert_eq!(find(model.id), Some(model));
        assert_eq!(model.sha256.len(), 64);
        assert!(model.url_path.ends_with(&format!("/{}", model.file)));
        assert!(model.languages.contains(&"it"));
        let commit = model.url_path.split('/').nth(3).unwrap();
        assert!(commit.len() == 40 && commit.bytes().all(|b| b.is_ascii_hexdigit()));
    }
    assert_eq!(find("unknown"), None);
    assert_eq!(find(SUGGESTED).unwrap().min_backend, Backend::Cpu);
}

#[test]
fn pull_downloads_verifies_and_reports_progress() {
    let fixture = Fixture::scripted(vec![]);
    assert_eq!(fixture.store.state(&fixture.model).unwrap(), State::Absent);

    let mut seen = Vec::new();
    let path = fixture
        .store
        .pull(&fixture.model, &mut |progress| seen.push(progress), &|| {
            false
        })
        .unwrap();

    assert_eq!(path, fixture.store.path(&fixture.model));
    fixture.assert_complete();
    let total = FILE.len() as u64;
    assert_eq!(seen[0], Progress::Downloading { received: 0, total });
    assert!(seen.contains(&Progress::Downloading {
        received: total,
        total
    }));
    assert_eq!(
        seen.last(),
        Some(&Progress::Verifying {
            checked: total,
            total
        })
    );
    assert_eq!(
        fixture.server.requests(),
        [Request {
            path: "/some/path/tiny.gguf".to_owned(),
            user_agent: "model-downloader/1.0".to_owned(),
            start: None,
        }]
    );
}

#[test]
fn present_file_is_verified_and_not_downloaded_again() {
    let fixture = Fixture::scripted(vec![]);
    fixture.pull().unwrap();
    fixture.pull().unwrap();
    assert_eq!(fixture.server.requests().len(), 1);

    let mut damaged = FILE.to_vec();
    damaged[3] ^= 1;
    for bytes in [&damaged[..], b"short"] {
        fs::write(fixture.store.path(&fixture.model), bytes).unwrap();
        fixture.pull().unwrap();
        fixture.assert_complete();
    }
    assert_eq!(fixture.server.requests().len(), 3);
}

#[test]
fn list_and_remove() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::new(directory.path().join("models"));
    let model = &CATALOG[1];
    assert!(!store.remove(model).unwrap());
    assert!(!directory.path().join("models").exists());
    assert!(
        store
            .list()
            .unwrap()
            .iter()
            .all(|(_, state)| *state == State::Absent)
    );

    fs::create_dir(directory.path().join("models")).unwrap();
    let part = store.path(model).with_extension("gguf.part");
    fs::write(&part, b"12345").unwrap();
    let list = store.list().unwrap();
    assert_eq!(list[1], (model, State::Partial { received: 5 }));
    assert_eq!(list[0].1, State::Absent);

    fs::write(store.path(model), b"wrong size").unwrap();
    assert_eq!(store.state(model).unwrap(), State::Partial { received: 5 });
    assert!(store.remove(model).unwrap());
    assert!(!part.exists() && !store.path(model).exists());
    assert!(!store.remove(model).unwrap());
}

#[test]
fn model_is_recognized_from_its_file_however_it_is_written() {
    let directory = tempfile::tempdir().unwrap();
    fs::create_dir_all(directory.path().join("models")).unwrap();
    let store = Store::new(directory.path().join("models"));
    let model = &CATALOG[1];
    let path = store.path(model);
    assert_eq!(store.model_at(&path), Some(model));

    let detour = directory.path().join("models/../models").join(model.file);
    let elsewhere = directory.path().join(model.file);
    for file in [&path, &elsewhere] {
        fs::write(file, "").unwrap();
    }
    assert_eq!(store.model_at(&detour), Some(model));
    assert_eq!(store.model_at(&elsewhere), None);
    assert_eq!(store.model_at(&path.with_file_name("other.gguf")), None);
    if cfg!(windows) {
        let shouted = path.with_file_name(model.file.to_uppercase());
        assert_eq!(store.model_at(&shouted), Some(model));
    }
}

#[test]
fn catalog_can_be_replaced() {
    let catalog: &[Model] = vec![model()].leak();
    let store = Store::new("models").with_catalog(catalog);
    assert_eq!(store.find("tiny"), Some(&catalog[0]));
    assert_eq!(store.find(CATALOG[0].id), None);
    assert_eq!(store.list().unwrap().len(), 1);
}

/// Every point of interruption, then a resume with and without `Range`.
#[test]
fn connection_closed_at_any_byte_is_resumed() {
    for cut in 0..FILE.len() {
        for ranges in [true, false] {
            let mut first = true;
            let fixture = Fixture::new(move |request| {
                if std::mem::take(&mut first) {
                    whole(FILE).cut(cut)
                } else if ranges {
                    Reply::honest(request, FILE)
                } else {
                    whole(FILE)
                }
            });
            assert!(matches!(fixture.pull(), Err(Error::Network(_))));
            fixture.assert_no_final_file();
            assert_eq!(fs::read(fixture.part()).unwrap(), &FILE[..cut]);

            fixture.pull().unwrap();
            fixture.assert_complete();
            let resumed = (cut > 0).then_some(cut);
            assert_eq!(fixture.server.starts(), [None, resumed]);
        }
    }
}

#[test]
fn body_without_length_that_ends_early_is_an_interruption() {
    let fixture = Fixture::scripted(vec![Reply::new(200, &[], &FILE[..10])]);
    assert!(matches!(fixture.pull(), Err(Error::Network(_))));
    fixture.assert_no_final_file();
    fixture.pull().unwrap();
    fixture.assert_complete();
}

#[test]
fn hash_mismatch_leaves_no_final_file() {
    let wrong = vec![b'x'; FILE.len()];
    let fixture = Fixture::scripted(vec![whole(&wrong)]);
    assert!(matches!(fixture.pull(), Err(Error::HashMismatch)));
    fixture.assert_no_final_file();
    assert!(!fixture.part().exists());

    fixture.pull().unwrap();
    fixture.assert_complete();
}

#[test]
fn refused_range_restarts_from_zero() {
    let total = FILE.len();
    let range = |value: String| Reply::new(206, &[format!("Content-Range: {value}")], b"zz");
    for refusal in [
        Reply::new(416, &[], b""),
        Reply::new(206, &[], b"zz"),
        range(format!("bytes 3-{}/{total}", total - 1)),
        range(format!("bytes 10-{total}/{}", total + 1)),
    ] {
        let fixture = Fixture::scripted(vec![refusal]);
        fixture.leave_part(&FILE[..10]);
        fixture.pull().unwrap();
        fixture.assert_complete();
        assert_eq!(fixture.server.starts(), [Some(10), None]);
    }
}

#[test]
fn refusal_without_a_range_is_an_error_and_not_a_loop() {
    for status in [206, 404, 416, 503] {
        let fixture = Fixture::new(move |_| Reply::new(status, &[], b""));
        assert!(matches!(fixture.pull(), Err(Error::Status(s)) if s == status));
        fixture.leave_part(&FILE[..10]);
        assert!(matches!(fixture.pull(), Err(Error::Status(s)) if s == status));
        fixture.assert_no_final_file();
    }
}

#[test]
fn part_longer_than_the_file_is_discarded() {
    let fixture = Fixture::scripted(vec![]);
    fixture.leave_part(&[FILE, b"more"].concat());
    fixture.pull().unwrap();
    fixture.assert_complete();
    assert_eq!(fixture.server.starts(), [None]);
}

#[test]
fn complete_part_is_verified_without_the_network() {
    let fixture = Fixture::scripted(vec![]);
    fixture.leave_part(FILE);
    fixture.pull().unwrap();
    fixture.assert_complete();
    assert_eq!(fixture.server.starts(), []);
}

#[test]
fn content_changed_between_attempts_is_downloaded_again() {
    let old = vec![b'x'; FILE.len()];
    let fixture = Fixture::scripted(vec![whole(&old).cut(20)]);
    assert!(matches!(fixture.pull(), Err(Error::Network(_))));
    fixture.pull().unwrap();
    fixture.assert_complete();
    assert_eq!(fixture.server.starts(), [None, Some(20), None]);
}

#[test]
fn file_of_another_size_is_refused() {
    let longer = [FILE, b"more"].concat();
    for reply in [
        whole(&longer),
        whole(b"short"),
        Reply::new(200, &[], &longer),
    ] {
        let fixture = Fixture::scripted(vec![reply]);
        assert!(matches!(fixture.pull(), Err(Error::UnexpectedSize { .. })));
        fixture.assert_no_final_file();
        fixture.pull().unwrap();
        fixture.assert_complete();
    }
}

#[test]
fn full_disk_is_noticed_before_the_request() {
    let mut fixture = Fixture::scripted(vec![]);
    fixture.leave_part(&FILE[..10]);
    let needed = FILE.len() as u64 - 10;
    fixture.store.disk.available = |_| Ok(FILE.len() as u64 - 11);
    assert!(matches!(
        fixture.pull(),
        Err(Error::NotEnoughSpace { needed: n, available }) if n == needed && available == n - 1
    ));
    assert_eq!(fixture.server.starts(), []);
    assert_eq!(fs::read(fixture.part()).unwrap(), &FILE[..10]);

    fixture.store.disk.available = |_| Ok(FILE.len() as u64 - 10);
    fixture.pull().unwrap();
    fixture.assert_complete();
}

#[test]
fn disk_that_fills_up_during_the_download_leaves_no_final_file() {
    let mut fixture = Fixture::scripted(vec![]);
    let write = fixture.store.disk.write;
    fixture.store.disk.write = |file, bytes| {
        file.write_all(&bytes[..bytes.len() / 2])?;
        Err(io::ErrorKind::StorageFull.into())
    };
    assert!(matches!(fixture.pull(), Err(Error::Io(e)) if e.kind() == io::ErrorKind::StorageFull));
    fixture.assert_no_final_file();

    fixture.store.disk.write = write;
    fixture.pull().unwrap();
    fixture.assert_complete();
}

#[test]
fn silent_server_does_not_delay_the_cancellation() {
    let fixture = Fixture::scripted(vec![whole(FILE).cut(10).hang()]);
    let received = Cell::new(0);
    let mut cancelled_at = None;
    let result = fixture.store.pull(
        &fixture.model,
        &mut |progress| {
            if let Progress::Downloading { received: r, .. } = progress {
                received.set(r);
                cancelled_at = Some(Instant::now());
            }
        },
        &|| received.get() == 10,
    );
    assert!(matches!(result, Err(Error::Cancelled)));
    // Far below the stall timeout, which is 30 s.
    assert!(cancelled_at.unwrap().elapsed() < Duration::from_secs(5));
    fixture.assert_no_final_file();
    assert_eq!(
        fixture.store.state(&fixture.model).unwrap(),
        State::Partial { received: 10 }
    );
    fixture.pull().unwrap();
    fixture.assert_complete();
    assert_eq!(fixture.server.starts(), [None, Some(10)]);
}

#[test]
fn cancellation_during_the_verification_keeps_the_download() {
    let fixture = Fixture::scripted(vec![]);
    let verifying = Cell::new(false);
    let result = fixture.store.pull(
        &fixture.model,
        &mut |progress| verifying.set(matches!(progress, Progress::Verifying { .. })),
        &|| verifying.get(),
    );
    assert!(matches!(result, Err(Error::Cancelled)));
    fixture.assert_no_final_file();
    assert_eq!(fs::read(fixture.part()).unwrap(), FILE);
}

#[test]
fn stalled_transfer_times_out() {
    for reply in [
        whole(FILE).cut(10).hang(),
        // Not even the end of the headers.
        Reply::new(200, &["X".to_owned()], b"").hang(),
    ] {
        let mut fixture = Fixture::scripted(vec![reply]);
        fixture.store.options.stall_timeout = Duration::from_millis(300);
        let start = Instant::now();
        assert!(matches!(fixture.pull(), Err(Error::Network(_))));
        assert!(start.elapsed() < Duration::from_secs(10));
        fixture.assert_no_final_file();
    }
}

#[test]
fn concurrent_pull_same_id_single_writer() {
    let (asked, wait_asked) = mpsc::channel();
    let (release, wait_release) = mpsc::channel::<()>();
    let fixture = Fixture::new(move |request| {
        asked.send(()).unwrap();
        wait_release.recv().unwrap();
        Reply::honest(request, FILE)
    });
    thread::scope(|scope| {
        let winner = scope.spawn(|| fixture.pull());
        wait_asked.recv().unwrap();
        for _ in 0..8 {
            assert!(matches!(fixture.pull(), Err(Error::Busy)));
            assert!(matches!(
                fixture.store.remove(&fixture.model),
                Err(Error::Busy)
            ));
        }
        // Other models are independent.
        let other = Model {
            file: "other.gguf",
            ..fixture.model.clone()
        };
        assert!(!fixture.store.remove(&other).unwrap());
        release.send(()).unwrap();
        winner.join().unwrap().unwrap();
    });
    fixture.assert_complete();
    assert_eq!(fixture.server.requests().len(), 1);
}

const LOCK_DIRECTORY: &str = "LOCAL_DICT_AI_MODELS_TEST_LOCK";

/// Not a test: the other process of `lock_of_a_killed_process_is_released`.
#[test]
fn helper_that_holds_the_lock() {
    let Some(directory) = std::env::var_os(LOCK_DIRECTORY) else {
        return;
    };
    let _lock = Store::new(directory).lock(&model()).unwrap();
    println!("\nlocked");
    thread::sleep(Duration::from_secs(60));
}

#[test]
fn lock_of_a_killed_process_is_released() {
    let fixture = Fixture::scripted(vec![]);
    fixture.leave_part(&FILE[..10]);
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "tests::helper_that_holds_the_lock",
            "--nocapture",
        ])
        .env(LOCK_DIRECTORY, fixture.directory.path().join("models"))
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let locked = BufReader::new(child.stdout.take().unwrap())
        .lines()
        .map_while(Result::ok)
        .any(|line| line == "locked");
    let busy = fixture.pull();
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(locked);
    assert!(matches!(busy, Err(Error::Busy)));

    // Windows does not promise that the lock goes away at once.
    let deadline = Instant::now() + Duration::from_secs(10);
    while matches!(fixture.pull(), Err(Error::Busy)) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(20));
    }
    fixture.assert_complete();
}

/// As it happens on Unix while another thread starts a process.
#[test]
fn lock_is_released_even_if_its_file_is_still_open_elsewhere() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::new(directory.path());
    let lock = store.lock(&model()).unwrap();
    let _shared = lock.0.try_clone().unwrap();
    assert!(matches!(store.lock(&model()), Err(Error::Busy)));
    drop(lock);
    assert!(store.lock(&model()).is_ok());
}

/// A server whose certificate is trusted only by the returned fixture.
fn https(answer: impl FnMut(&Request) -> Reply + Send + 'static) -> Fixture {
    let issued = rcgen::generate_simple_self_signed(["127.0.0.1".to_owned()]).unwrap();
    let certificate = issued.cert.der().clone();
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(issued.signing_key.serialize_der()));
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![certificate.clone()], key)
        .unwrap();
    let mut fixture = Fixture::with_server(Server::start_tls(config, answer));
    fixture.store.options.roots =
        RootCerts::new_with_certs(&[Certificate::from_der(&certificate).to_owned()]);
    fixture
}

#[test]
fn redirect_is_followed_over_https_but_never_to_http() {
    let plain = Server::start(|request| Reply::honest(request, FILE));
    let target = Arc::new(Mutex::new("/moved".to_owned()));
    let location = target.clone();
    let fixture = https(move |request| {
        if request.path == "/moved" {
            return Reply::honest(request, FILE);
        }
        let location = format!("Location: {}", location.lock().unwrap());
        Reply::new(302, &[location, "Content-Length: 0".to_owned()], b"")
    });

    // `Range` must survive the redirect: the real server always redirects.
    fixture.leave_part(&FILE[..10]);
    fixture.pull().unwrap();
    fixture.assert_complete();
    assert_eq!(fixture.server.starts(), [Some(10), Some(10)]);

    fixture.store.remove(&fixture.model).unwrap();
    *target.lock().unwrap() = format!("{}/moved", plain.url);
    assert!(matches!(fixture.pull(), Err(Error::NotHttps)));
    fixture.assert_no_final_file();
    assert_eq!(plain.requests(), []);
}

#[test]
fn untrusted_certificate_is_refused() {
    let mut fixture = https(|request| Reply::honest(request, FILE));
    fixture.store.options.roots = RootCerts::WebPki;
    assert!(matches!(fixture.pull(), Err(Error::Network(_))));
    assert_eq!(fixture.server.requests(), []);
}

#[test]
fn only_an_explicit_http_address_allows_http() {
    assert!(Store::new("x").options.https_only);
    for (url, https_only) in [
        ("https://localhost", true),
        ("HTTP://localhost", true),
        ("http://localhost", false),
    ] {
        let store = Store::new("x").with_base_url(url);
        assert_eq!(store.options.https_only, https_only, "{url}");
    }
}

/// One answer of an unreliable server.
#[derive(Debug, Clone)]
enum Fault {
    Cut(usize),
    IgnoreRangeAndCut(usize),
    OtherContentAndCut(usize),
    OtherSize(usize),
    Status(u16),
    WrongRange(usize),
}

impl Fault {
    fn reply(&self, request: &Request) -> Reply {
        match *self {
            Self::Cut(length) => Reply::honest(request, FILE).cut(length),
            Self::IgnoreRangeAndCut(length) => whole(FILE).cut(length),
            Self::OtherContentAndCut(length) => {
                Reply::honest(request, &vec![b'x'; FILE.len()]).cut(length)
            }
            Self::OtherSize(size) => Reply::honest(request, &vec![b'x'; size]),
            Self::Status(status) => Reply::new(status, &[], b"sorry"),
            Self::WrongRange(first) => Reply::new(
                206,
                &[format!("Content-Range: bytes {first}-9/{}", FILE.len())],
                FILE,
            ),
        }
    }
}

fn fault() -> impl Strategy<Value = Fault> {
    let length = 0..=FILE.len();
    prop_oneof![
        length.clone().prop_map(Fault::Cut),
        length.clone().prop_map(Fault::IgnoreRangeAndCut),
        length.clone().prop_map(Fault::OtherContentAndCut),
        (1..2 * FILE.len()).prop_map(Fault::OtherSize),
        prop_oneof![Just(416), Just(200), Just(500)].prop_map(Fault::Status),
        length.prop_map(Fault::WrongRange),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(96))]

    #[test]
    fn final_file_is_right_or_absent_after_any_faults(
        faults in prop::collection::vec(fault(), 0..6),
        left in prop::option::of(prop::collection::vec(any::<u8>(), 0..2 * FILE.len())),
    ) {
        let attempts = faults.len() + 1;
        let mut faults = faults.into_iter();
        let fixture = Fixture::new(move |request| match faults.next() {
            Some(fault) => fault.reply(request),
            None => Reply::honest(request, FILE),
        });
        if let Some(bytes) = left {
            fixture.leave_part(&bytes);
        }
        let mut result = fixture.pull();
        for _ in 1..attempts {
            prop_assert!(fixture.final_file_is_right_or_absent());
            prop_assert_eq!(result.is_ok(), fixture.store.path(&fixture.model).exists());
            if result.is_ok() {
                break;
            }
            result = fixture.pull();
        }
        // Each attempt uses up at least one fault, so the last one is honest.
        prop_assert!(result.is_ok(), "{:?}", result);
        prop_assert!(fixture.final_file_is_right_or_absent());
    }
}

/// The models already on this machine: `LOCAL_DICT_AI_REAL_MODELS=<dir>`. Read
/// only.
#[test]
#[ignore = "needs the real models"]
fn real_files_match_the_catalog() {
    let directory =
        std::env::var_os("LOCAL_DICT_AI_REAL_MODELS").expect("LOCAL_DICT_AI_REAL_MODELS");
    let store = Store::new(directory);
    thread::scope(|scope| {
        for (model, state) in store.list().unwrap() {
            let path = store.path(model);
            scope.spawn(move || {
                assert_eq!(state, State::Present, "{}", model.id);
                let mut file = fs::File::open(path).unwrap();
                let right = verify(&mut file, model, &mut |_| {}, &|| false).unwrap();
                assert!(right, "{}", model.id);
            });
        }
    });
}

/// Downloads the smallest model (270 MB), interrupting it once.
#[test]
#[ignore = "downloads 270 MB"]
fn real_download() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::new(directory.path());
    let model = find("whisper-small").unwrap();

    let received = Cell::new(0);
    let mut progress = |progress| {
        if let Progress::Downloading { received: r, .. } = progress {
            received.set(r);
        }
    };
    let result = store.pull(model, &mut progress, &|| received.get() > 20_000_000);
    assert!(matches!(result, Err(Error::Cancelled)), "{result:?}");
    let State::Partial { received: kept } = store.state(model).unwrap() else {
        panic!("nothing was kept");
    };

    let mut first = None;
    let mut progress = |progress| {
        first.get_or_insert(progress);
    };
    store.pull(model, &mut progress, &|| false).unwrap();
    let total = model.size;
    let resumed = Progress::Downloading {
        received: kept,
        total,
    };
    assert_eq!(first, Some(resumed));
    assert_eq!(store.state(model).unwrap(), State::Present);
}
