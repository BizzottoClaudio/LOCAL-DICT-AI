//! The microphone of this computer. The audio is counted, never kept.
//!
//! ```sh
//! cargo test -p ldict-engine --features microphone --test microphone -- --ignored
//! ```

use std::io::{self, Write};
use std::sync::Arc;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use ldict_engine::microphone::Microphone;
use ldict_engine::{AudioEvent, AudioFault, AudioSource, OpenError, SystemClock};

/// Longer than the recorder waits before giving up on a mute device.
const LONG: Duration = Duration::from_secs(15);

#[test]
#[ignore = "opens the real microphone"]
fn delivers_and_closes_twice() {
    let mut microphone = Microphone::new(Arc::new(SystemClock::new()));
    for _ in 0..2 {
        let (heard, log) = mpsc::channel::<Result<usize, AudioFault>>();
        let sink = Box::new(move |event: AudioEvent<'_>| {
            let _ = heard.send(match event {
                AudioEvent::Samples(samples) => Ok(samples.len()),
                AudioEvent::Failed(fault) => Err(fault),
            });
        });
        let capture = match microphone.open(None, sink) {
            Ok(capture) => capture,
            // Never the prompt: without permission nothing is opened.
            Err(error @ (OpenError::PermissionDenied | OpenError::PermissionNotDetermined)) => {
                return skip(&error.to_string());
            }
            Err(error) => return skip(&error.to_string()),
        };
        assert!(!capture.device().id.is_empty());
        assert!(!capture.device().name.is_empty());

        // Half a second.
        let mut samples = 0;
        while samples < 8_000 {
            samples += log.recv_timeout(LONG).unwrap().unwrap();
        }
        drop(capture);
        // Only what was already in the queue, then the sink is gone.
        while let Ok(event) = log.try_recv() {
            event.unwrap();
        }
        assert_eq!(
            log.recv_timeout(Duration::ZERO),
            Err(RecvTimeoutError::Disconnected)
        );
    }
}

/// Opens nothing: it can be run alone, by its name.
#[test]
#[ignore = "asks the audio system of this computer"]
fn lists_the_devices_twice() {
    let devices = Microphone::new(Arc::new(SystemClock::new())).devices();
    let list = || {
        let start = Instant::now();
        let list = devices.list();
        let _ = writeln!(io::stderr(), "listed in {:?}", start.elapsed());
        list
    };
    let first = match list() {
        Ok(first) => first,
        Err(error) => return skip(&error.to_string()),
    };
    if first.is_empty() {
        return skip("no microphone");
    }
    assert!(first.iter().all(|device| !device.id.is_empty()));
    assert!(first.iter().filter(|device| device.default).count() <= 1);
    assert_eq!(list(), Ok(first));
}

/// Not with `eprintln`, which the test harness hides when a test passes.
fn skip(reason: &str) {
    let _ = writeln!(io::stderr(), "SKIPPED, nothing was tested: {reason}");
}
