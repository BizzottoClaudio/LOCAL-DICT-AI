//! The real microphone, on top of `handy-recorder`.

use std::fmt;
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Duration;

use handy_recorder::{
    AudioChunk, Error, ErrorKind, Recorder, RecorderConfig, Sink, list_input_devices,
    permission_status,
};
use ldict_proto::{DeviceInfo, InputDevice, Permission, SAMPLE_RATE_HZ};

use crate::{
    AudioEvent, AudioFault, AudioSink, AudioSource, Capture, Clock, DeviceList, ListError,
    OpenError, lock,
};

/// Longest pause between two blocks of a working microphone. The recorder has
/// the same limit, but on macOS it does not count the time spent suspended.
const LONGEST_PAUSE: Duration = Duration::from_secs(5);

/// The same for the first block, which can take long with Bluetooth. The
/// recorder gives up after 10 seconds, so this only notices a suspension.
const LONGEST_START: Duration = Duration::from_secs(11);

/// How long the system has to list the devices: as long as the recorder gives
/// it to open one.
const LONGEST_LIST: Duration = Duration::from_secs(10);

/// Captures from an input device of the system, looked up at every
/// [`open`](AudioSource::open).
///
/// A device that is lost, or whose configuration changes, breaks the capture:
/// there is no fallback on another one. When it breaks, the last few
/// hundredths of a second may not be delivered.
///
/// `open` gives up after 10 seconds. Closing can take 5 seconds if the system
/// does not answer; the device is then released as soon as it does.
pub struct Microphone {
    clock: Arc<dyn Clock>,
}

impl Microphone {
    /// The clock is only used to notice that the computer was suspended.
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self { clock }
    }
}

impl fmt::Debug for Microphone {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Microphone").finish_non_exhaustive()
    }
}

impl AudioSource for Microphone {
    fn open(
        &mut self,
        device: Option<&str>,
        sink: AudioSink,
    ) -> Result<Box<dyn Capture>, OpenError> {
        allowed(permission())?;
        let capture = start(device, sink, self.clock.clone(), |config, on_failure| {
            Recorder::open_with_failure_handler(config, on_failure)
        })?;
        Ok(Box::new(capture))
    }

    fn devices(&self) -> Arc<dyn DeviceList> {
        Arc::new(SystemDevices)
    }
}

/// The input devices of the system.
struct SystemDevices;

impl DeviceList for SystemDevices {
    fn list(&self) -> Result<Vec<InputDevice>, ListError> {
        let devices = within(LONGEST_LIST, list_input_devices)?;
        let devices = devices.map_err(|error| ListError(error.to_string()))?;
        Ok(devices
            .into_iter()
            .map(|device| InputDevice {
                id: device.id,
                name: device.name,
                default: device.is_default,
            })
            .collect())
    }

    fn permission(&self) -> Permission {
        permission()
    }
}

/// Runs an operation that may never end. In that case its thread is lost.
fn within<T: Send + 'static>(
    limit: Duration,
    operation: impl FnOnce() -> T + Send + 'static,
) -> Result<T, ListError> {
    let (done, outcome) = mpsc::channel();
    thread::Builder::new()
        .name("devices".into())
        .spawn(move || done.send(operation()))
        .map_err(|error| ListError(error.to_string()))?;
    outcome.recv_timeout(limit).map_err(|error| {
        ListError(match error {
            mpsc::RecvTimeoutError::Timeout => "the audio system does not answer".into(),
            mpsc::RecvTimeoutError::Disconnected => "unexpected failure".into(),
        })
    })
}

/// Whether this process can use the microphone. Never provokes the prompt.
pub fn permission() -> Permission {
    match permission_status() {
        handy_recorder::Permission::Granted => Permission::Authorized,
        handy_recorder::Permission::Denied => Permission::Denied,
        handy_recorder::Permission::NotDetermined => Permission::NotDetermined,
        _ => Permission::Unknown,
    }
}

fn allowed(permission: Permission) -> Result<(), OpenError> {
    match permission {
        Permission::Authorized => Ok(()),
        Permission::Denied => Err(OpenError::PermissionDenied),
        Permission::NotDetermined => Err(OpenError::PermissionNotDetermined),
        // Opening could provoke the prompt.
        Permission::Unknown if cfg!(target_os = "macos") => Err(OpenError::Unavailable(
            "the system does not say whether access is authorized".into(),
        )),
        // Windows has no prompt, and refuses to open if access is denied.
        Permission::Unknown => Ok(()),
    }
}

/// Makes the system ask the user for the microphone, if they have not decided
/// yet, and waits for the answer. This is the only function that does it.
///
/// The system asks when a capture starts, so this opens the default device,
/// which delivers silence until the user agrees, and throws the audio away.
///
/// The answer may not be visible to this process, which then waits until the
/// timeout: seen on macOS 26. A process started afterwards sees it.
///
/// # Errors
///
/// [`OpenError::PermissionDenied`]; [`OpenError::PermissionNotDetermined`] if
/// nobody answered in time; [`OpenError::Unavailable`] if there is no device to
/// ask for, or the system does not tell the answer.
#[cfg(target_os = "macos")]
pub fn request_permission(timeout: Duration) -> Result<(), OpenError> {
    use std::time::Instant;

    use handy_recorder::CollectingSink;

    if permission() != Permission::NotDetermined {
        return allowed(permission());
    }
    let deadline = Instant::now() + timeout;
    // Never started: the recorder discards what it receives.
    let _recorder = match Recorder::<CollectingSink>::open(RecorderConfig::speech()) {
        Ok(recorder) => Some(recorder),
        // Perhaps because the prompt is there.
        Err(error) if error.kind() == ErrorKind::OpenTimedOut => None,
        Err(error) => return Err(open_error(&error)),
    };
    while permission() == Permission::NotDetermined && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(200));
    }
    allowed(permission())
}

type FailureHandler = Box<dyn FnOnce(Error) + Send>;

/// Opens a recorder with `open`, on the device with this id or on the default
/// one, and starts it.
fn start(
    device: Option<&str>,
    sink: AudioSink,
    clock: Arc<dyn Clock>,
    open: impl FnOnce(RecorderConfig, FailureHandler) -> Result<Recorder<Blocks>, Error>,
) -> Result<MicrophoneCapture, OpenError> {
    let outlet = Arc::new(Outlet::default());
    let config = RecorderConfig {
        device: device.map(Into::into),
        sample_rate: Some(SAMPLE_RATE_HZ),
        ..RecorderConfig::speech()
    };
    let on_failure = {
        let outlet = outlet.clone();
        Box::new(move |error: Error| outlet.fail(fault(&error)))
    };
    let recorder = open(config, on_failure).map_err(|error| match error.kind() {
        // Without a choice, it means that there is no device at all.
        ErrorKind::DeviceUnavailable if device.is_some() => OpenError::NotConnected,
        _ => open_error(&error),
    })?;

    let blocks = Blocks {
        outlet: outlet.clone(),
        last: clock.now(),
        longest_pause: LONGEST_START,
        clock,
    };
    // Held until the outcome is known, so that a failure in the meantime is
    // reported once: by this function or to the sink.
    let mut slot = lock(&outlet.0);
    recorder
        .start(blocks)
        .map_err(|error| open_error(&error.error))?;
    *slot = Some(sink);
    drop(slot);

    let device = &recorder.info().device;
    Ok(MicrophoneCapture {
        device: DeviceInfo {
            id: device.id.clone(),
            name: device.name.clone(),
        },
        outlet,
        _recorder: recorder,
    })
}

struct MicrophoneCapture {
    device: DeviceInfo,
    outlet: Arc<Outlet>,
    /// Closes the device when dropped.
    _recorder: Recorder<Blocks>,
}

impl Capture for MicrophoneCapture {
    fn device(&self) -> &DeviceInfo {
        &self.device
    }
}

impl Drop for MicrophoneCapture {
    fn drop(&mut self) {
        // The recorder does not wait for its failure handler, nor forever for
        // a call to the sink. This does.
        let sink = lock(&self.outlet.0).take();
        drop(sink);
    }
}

/// The sink, until the capture breaks or is closed. It is called with the lock
/// held: whoever takes it out knows that no call is in progress.
#[derive(Default)]
struct Outlet(Mutex<Option<AudioSink>>);

impl Outlet {
    fn deliver(&self, samples: &[f32]) {
        if let Some(sink) = &mut *lock(&self.0) {
            sink(AudioEvent::Samples(samples));
        }
    }

    fn fail(&self, fault: AudioFault) {
        let mut slot = lock(&self.0);
        if let Some(mut sink) = slot.take() {
            sink(AudioEvent::Failed(fault));
        }
    }
}

/// Receives the audio from the recorder, on its thread.
struct Blocks {
    outlet: Arc<Outlet>,
    clock: Arc<dyn Clock>,
    /// When the last block arrived.
    last: Duration,
    longest_pause: Duration,
}

impl Sink for Blocks {
    fn process_chunk(&mut self, chunk: AudioChunk<'_>) {
        let now = self.clock.now();
        let pause = now.saturating_sub(self.last);
        if pause > self.longest_pause {
            self.outlet.fail(AudioFault::Stalled);
            return;
        }
        self.last = now;
        self.longest_pause = LONGEST_PAUSE;
        // One channel. The last block is padded with zeros.
        let samples = &chunk.samples[..chunk.valid_frames];
        if !samples.is_empty() {
            self.outlet.deliver(samples);
        }
    }
}

fn fault(error: &Error) -> AudioFault {
    match error.kind() {
        ErrorKind::DeviceLost => AudioFault::DeviceLost,
        ErrorKind::NoAudio | ErrorKind::Stalled => AudioFault::Stalled,
        _ => AudioFault::Other(error.to_string()),
    }
}

fn open_error(error: &Error) -> OpenError {
    match error.kind() {
        ErrorKind::PermissionDenied => OpenError::PermissionDenied,
        _ => OpenError::Unavailable(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_undecided_or_unknown_permission_stops_macos() {
        assert_eq!(allowed(Permission::Authorized), Ok(()));
        assert_eq!(
            allowed(Permission::Denied),
            Err(OpenError::PermissionDenied)
        );
        assert_eq!(
            allowed(Permission::NotDetermined),
            Err(OpenError::PermissionNotDetermined)
        );
        assert_eq!(
            allowed(Permission::Unknown).is_err(),
            cfg!(target_os = "macos")
        );
    }

    #[test]
    fn a_list_that_never_comes_is_an_error() {
        assert_eq!(within(Duration::from_secs(20), || 7), Ok(7));
        let (_never, forever) = mpsc::channel::<()>();
        let error = within(Duration::ZERO, move || forever.recv()).unwrap_err();
        assert!(error.to_string().contains("does not answer"), "{error}");
        let failed: Result<(), _> = within(Duration::from_secs(20), || panic!("scripted panic"));
        failed.unwrap_err();
    }

    #[cfg(feature = "fake-microphone")]
    mod capture {
        use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
        use std::thread;

        use handy_recorder::testing::{FakeError, FakeMic};

        use super::*;
        use crate::scripted::ManualClock;

        /// More than any step takes, however slow the machine.
        const LONG: Duration = Duration::from_secs(20);

        #[derive(Debug, PartialEq)]
        enum Heard {
            Samples(Vec<f32>),
            Failed(AudioFault),
        }

        fn sink() -> (AudioSink, Receiver<Heard>) {
            let (heard, log) = mpsc::channel();
            let sink = move |event: AudioEvent<'_>| {
                let _ = heard.send(match event {
                    AudioEvent::Samples(samples) => Heard::Samples(samples.to_vec()),
                    AudioEvent::Failed(fault) => Heard::Failed(fault),
                });
            };
            (Box::new(sink), log)
        }

        fn open(
            device: &FakeMic,
            clock: &Arc<ManualClock>,
            sink: AudioSink,
        ) -> Result<MicrophoneCapture, OpenError> {
            open_by_id(None, device, clock, sink)
        }

        fn open_by_id(
            id: Option<&str>,
            device: &FakeMic,
            clock: &Arc<ManualClock>,
            sink: AudioSink,
        ) -> Result<MicrophoneCapture, OpenError> {
            start(id, sink, clock.clone(), |config, on_failure| {
                device.open(config, Some(on_failure), LONG)
            })
        }

        /// Until the sink is dropped, which must happen.
        fn rest(log: &Receiver<Heard>) -> Vec<Heard> {
            let mut events = Vec::new();
            loop {
                match log.recv_timeout(LONG) {
                    Ok(event) => events.push(event),
                    Err(RecvTimeoutError::Disconnected) => return events,
                    Err(RecvTimeoutError::Timeout) => panic!("the sink is still there"),
                }
            }
        }

        #[test]
        fn samples_arrive_unchanged_and_the_drop_closes() {
            let device = FakeMic::new(SAMPLE_RATE_HZ, 1);
            let (sink, log) = sink();
            let capture = open(&device, &Arc::default(), sink).unwrap();
            assert_eq!(capture.device().name, "Fake Mic");
            assert!(device.is_streaming());

            let sent: Vec<f32> = (0..960).map(|n| n as f32 / 960.0).collect();
            assert!(device.push(&sent));
            let mut heard = Vec::new();
            while heard.len() < sent.len() {
                match log.recv_timeout(LONG).unwrap() {
                    Heard::Samples(samples) => heard.extend(samples),
                    Heard::Failed(fault) => panic!("{fault}"),
                }
            }
            assert_eq!(heard, sent);

            drop(capture);
            assert!(!device.is_streaming());
            assert_eq!(rest(&log), []);
        }

        #[test]
        fn other_formats_become_mono_at_16_khz() {
            let device = FakeMic::new(48_000, 2);
            let (sink, log) = sink();
            let _capture = open(&device, &Arc::default(), sink).unwrap();
            // Left and right differ: their average is 0.5.
            for _ in 0..10 {
                assert!(device.push(&[0.25, 0.75].repeat(4800)));
            }
            let mut heard = Vec::new();
            // A second, less what the resampler holds back.
            while heard.len() < 15_000 {
                match log.recv_timeout(LONG).unwrap() {
                    Heard::Samples(samples) => heard.extend(samples),
                    Heard::Failed(fault) => panic!("{fault}"),
                }
            }
            assert!(heard.len() <= 16_000);
            assert!(heard[8_000..].iter().all(|s| (s - 0.5).abs() < 0.01));
        }

        #[test]
        fn a_fault_is_the_last_event_and_closes_the_device() {
            for (error, expected) in [
                (FakeError::DeviceNotAvailable, Some(AudioFault::DeviceLost)),
                (FakeError::Other, None),
            ] {
                let device = FakeMic::new(SAMPLE_RATE_HZ, 1);
                let (sink, log) = sink();
                let capture = open(&device, &Arc::default(), sink).unwrap();
                assert!(device.push(&[0.5; 480]));
                assert!(matches!(log.recv_timeout(LONG), Ok(Heard::Samples(_))));

                assert!(device.report_error(error));
                let events = rest(&log);
                assert!(!device.is_streaming());
                let Some((Heard::Failed(fault), before)) = events.split_last() else {
                    panic!("{events:?}");
                };
                assert!(before.iter().all(|e| matches!(e, Heard::Samples(_))));
                match expected {
                    Some(expected) => assert_eq!(*fault, expected),
                    None => assert!(matches!(fault, AudioFault::Other(_)), "{fault}"),
                }
                drop(capture);
            }
        }

        #[test]
        fn a_suspension_is_a_stall_even_if_the_audio_comes_back() {
            // Before the first block, and between two.
            for blocks_before in [0, 1] {
                let device = FakeMic::new(SAMPLE_RATE_HZ, 1);
                let clock = Arc::new(ManualClock::new());
                let (sink, log) = sink();
                let _capture = open(&device, &clock, sink).unwrap();
                for _ in 0..blocks_before {
                    assert!(device.push(&[0.5; 480]));
                    assert!(matches!(log.recv_timeout(LONG), Ok(Heard::Samples(_))));
                }
                clock.advance(Duration::from_secs(3600));
                assert!(device.push(&[0.5; 480]));
                assert_eq!(rest(&log), [Heard::Failed(AudioFault::Stalled)]);
            }
        }

        #[test]
        fn a_slow_device_is_not_a_stall() {
            let device = FakeMic::new(SAMPLE_RATE_HZ, 1);
            let clock = Arc::new(ManualClock::new());
            let (sink, log) = sink();
            let _capture = open(&device, &clock, sink).unwrap();
            for pause in [LONGEST_START, LONGEST_PAUSE] {
                clock.advance(pause);
                assert!(device.push(&[0.5; 480]));
                assert!(matches!(log.recv_timeout(LONG), Ok(Heard::Samples(_))));
            }
        }

        #[test]
        fn the_drop_waits_for_the_fault_being_reported() {
            let device = FakeMic::new(SAMPLE_RATE_HZ, 1);
            let (entered, reporting) = mpsc::channel();
            let (resume, resumed) = mpsc::channel::<()>();
            let sink = Box::new(move |event: AudioEvent<'_>| {
                assert_eq!(event, AudioEvent::Failed(AudioFault::DeviceLost));
                entered.send(()).unwrap();
                resumed.recv().unwrap();
            });
            let capture = open(&device, &Arc::default(), sink).unwrap();
            assert!(device.report_error(FakeError::DeviceNotAvailable));
            reporting.recv_timeout(LONG).unwrap();

            let dropping = thread::spawn(move || drop(capture));
            thread::sleep(Duration::from_millis(50));
            assert!(!dropping.is_finished());
            resume.send(()).unwrap();
            dropping.join().unwrap();
        }

        #[test]
        fn a_device_that_does_not_open_is_an_error() {
            let device = FakeMic::new(SAMPLE_RATE_HZ, 1);
            let open = |error| {
                device.fail_next_open(error);
                let (sink, log) = sink();
                let error = open(&device, &Arc::default(), sink).err().unwrap();
                assert_eq!(rest(&log), []);
                error
            };
            assert_eq!(
                open(FakeError::PermissionDenied),
                OpenError::PermissionDenied
            );
            for error in [FakeError::DeviceNotAvailable, FakeError::DeviceBusy] {
                assert!(matches!(open(error), OpenError::Unavailable(_)));
            }
        }

        #[test]
        fn a_chosen_device_is_opened_or_is_not_connected() {
            let device = FakeMic::new(SAMPLE_RATE_HZ, 1);
            let open = |id| open_by_id(Some(id), &device, &Arc::default(), sink().0);
            let capture = open("fake:mic").unwrap();
            assert_eq!(capture.device().id, "fake:mic");
            drop(capture);

            assert_eq!(open("fake:other").err(), Some(OpenError::NotConnected));
            // It was there when it was chosen.
            device.fail_next_open(FakeError::DeviceNotAvailable);
            assert_eq!(open("fake:mic").err(), Some(OpenError::NotConnected));
            // It is there, but cannot be used.
            device.fail_next_open(FakeError::DeviceBusy);
            assert!(matches!(
                open("fake:mic").err(),
                Some(OpenError::Unavailable(_))
            ));
        }
    }
}
