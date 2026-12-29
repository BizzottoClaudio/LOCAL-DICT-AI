use std::io::Read;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use ldict_proto::{DeviceInfo, InputDevice, Permission, SAMPLE_RATE_HZ};

use super::Gate;
use crate::{
    AudioEvent, AudioFault, AudioSink, AudioSource, CancelToken, Capture, DeviceList, ListError,
    OpenError, lock,
};

/// Samples per block, unless chosen with [`ScriptedSource::with_block`].
const DEFAULT_BLOCK: usize = 480;

/// A microphone that plays a script, as fast as the sink accepts it.
///
/// Every `open` plays the script from the start, whichever device it opens. After the last step the
/// device stays open and mute, like one that stalls, until it is closed.
#[derive(Debug)]
pub struct ScriptedSource {
    steps: Vec<SourceStep>,
    block: usize,
    devices: ScriptedDevices,
    open_error: Option<OpenError>,
    probe: SourceProbe,
}

/// One step of a [`ScriptedSource`].
#[derive(Debug, Clone)]
pub enum SourceStep {
    /// Delivers these samples, for example from [`read_wav`].
    Samples(Vec<f32>),
    /// Delivers this many zeros. Enough whenever a
    /// [`ScriptedVad`](super::ScriptedVad) decides what is speech.
    Silence(usize),
    /// Delivers nothing until the gate opens.
    Wait(Gate),
    /// Breaks. The following steps are not played.
    Fail(AudioFault),
}

impl ScriptedSource {
    /// A device that opens and plays the steps.
    pub fn new(steps: impl IntoIterator<Item = SourceStep>) -> Self {
        Self {
            steps: steps.into_iter().collect(),
            block: DEFAULT_BLOCK,
            devices: ScriptedDevices::default(),
            open_error: None,
            probe: SourceProbe::default(),
        }
    }

    /// A device that cannot be opened.
    pub fn failing(error: OpenError) -> Self {
        Self {
            open_error: Some(error),
            ..Self::new([])
        }
    }

    /// Delivers blocks of at most this many samples.
    ///
    /// # Panics
    ///
    /// If `samples` is zero.
    pub fn with_block(mut self, samples: usize) -> Self {
        assert!(samples > 0, "a block needs samples");
        self.block = samples;
        self
    }

    /// Opens one of these devices instead of the only one of the default.
    pub fn with_devices(mut self, devices: &ScriptedDevices) -> Self {
        self.devices = devices.clone();
        self
    }

    /// A view on the device, to be used after the source has been given away.
    pub fn probe(&self) -> SourceProbe {
        self.probe.clone()
    }
}

/// The devices of one or more [`ScriptedSource`]s. The clones share them.
///
/// By default there is only one, `scripted`.
#[derive(Debug, Clone)]
pub struct ScriptedDevices(Arc<Mutex<Vec<InputDevice>>>);

impl ScriptedDevices {
    /// These devices are connected.
    pub fn new(devices: Vec<InputDevice>) -> Self {
        Self(Arc::new(Mutex::new(devices)))
    }

    /// From now on these are, instead. An open capture does not notice.
    pub fn replace(&self, devices: Vec<InputDevice>) {
        *lock(&self.0) = devices;
    }

    fn find(&self, id: Option<&str>) -> Result<DeviceInfo, OpenError> {
        let devices = lock(&self.0);
        let found = devices.iter().find(|device| match id {
            Some(id) => device.id == id,
            None => device.default,
        });
        match (found, id) {
            (Some(device), _) => Ok(DeviceInfo {
                id: device.id.clone(),
                name: device.name.clone(),
            }),
            (None, Some(_)) => Err(OpenError::NotConnected),
            (None, None) => Err(OpenError::Unavailable("no default device".into())),
        }
    }
}

impl Default for ScriptedDevices {
    fn default() -> Self {
        Self::new(vec![InputDevice {
            id: "scripted".into(),
            name: "Scripted microphone".into(),
            default: true,
        }])
    }
}

impl DeviceList for ScriptedDevices {
    fn list(&self) -> Result<Vec<InputDevice>, ListError> {
        Ok(lock(&self.0).clone())
    }

    fn permission(&self) -> Permission {
        Permission::Authorized
    }
}

/// Observes a [`ScriptedSource`].
#[derive(Debug, Clone, Default)]
pub struct SourceProbe(Arc<Counters>);

#[derive(Debug, Default)]
struct Counters {
    opened: AtomicUsize,
    closed: AtomicUsize,
}

impl SourceProbe {
    /// How many times the device was opened.
    pub fn times_opened(&self) -> usize {
        self.0.opened.load(Ordering::SeqCst)
    }

    /// Whether the device is open now. A broken device stays open until its
    /// capture is dropped.
    pub fn is_open(&self) -> bool {
        self.0.closed.load(Ordering::SeqCst) < self.times_opened()
    }
}

impl AudioSource for ScriptedSource {
    fn open(
        &mut self,
        device: Option<&str>,
        sink: AudioSink,
    ) -> Result<Box<dyn Capture>, OpenError> {
        if let Some(error) = &self.open_error {
            return Err(error.clone());
        }
        let device = self.devices.find(device)?;
        self.probe.0.opened.fetch_add(1, Ordering::SeqCst);
        let closed = CancelToken::new();
        let player = {
            let (steps, block, closed) = (self.steps.clone(), self.block, closed.clone());
            thread::spawn(move || play(&steps, block, sink, &closed))
        };
        Ok(Box::new(ScriptedCapture {
            device,
            closed,
            player: Some(player),
            probe: self.probe.clone(),
        }))
    }

    fn devices(&self) -> Arc<dyn DeviceList> {
        Arc::new(self.devices.clone())
    }
}

fn play(steps: &[SourceStep], block: usize, mut sink: AudioSink, closed: &CancelToken) {
    let mut deliver = |samples: &[f32]| {
        for block in samples.chunks(block) {
            if closed.is_cancelled() {
                return;
            }
            sink(AudioEvent::Samples(block));
        }
    };
    for step in steps {
        match step {
            SourceStep::Samples(samples) => deliver(samples),
            SourceStep::Silence(samples) => deliver(&vec![0.0; *samples]),
            SourceStep::Wait(gate) => {
                gate.wait(closed);
            }
            SourceStep::Fail(fault) => {
                if !closed.is_cancelled() {
                    sink(AudioEvent::Failed(fault.clone()));
                }
                return;
            }
        }
    }
}

struct ScriptedCapture {
    device: DeviceInfo,
    closed: CancelToken,
    player: Option<JoinHandle<()>>,
    probe: SourceProbe,
}

impl Capture for ScriptedCapture {
    fn device(&self) -> &DeviceInfo {
        &self.device
    }
}

impl Drop for ScriptedCapture {
    fn drop(&mut self) {
        self.closed.cancel();
        if let Some(player) = self.player.take() {
            // A sink that panicked has already reported it on its own thread.
            let _ = player.join();
        }
        self.probe.0.closed.fetch_add(1, Ordering::SeqCst);
    }
}

/// A WAV file that cannot be used as a script.
#[derive(Debug, thiserror::Error)]
pub enum WavError {
    /// Only mono at [`SAMPLE_RATE_HZ`] is accepted: resampling here would
    /// hide what is being tested.
    #[error("expected mono at {SAMPLE_RATE_HZ} Hz, found {channels} channels at {sample_rate} Hz")]
    Format {
        /// Channels in the file.
        channels: u16,
        /// Sample rate of the file.
        sample_rate: u32,
    },
    /// Not a readable WAV.
    #[error(transparent)]
    Wav(#[from] hound::Error),
}

/// Reads a mono 16 kHz WAV, with integer or float samples.
///
/// # Errors
///
/// See [`WavError`].
pub fn read_wav(input: impl Read) -> Result<Vec<f32>, WavError> {
    let reader = hound::WavReader::new(input)?;
    let spec = reader.spec();
    if (spec.channels, spec.sample_rate) != (1, SAMPLE_RATE_HZ) {
        return Err(WavError::Format {
            channels: spec.channels,
            sample_rate: spec.sample_rate,
        });
    }
    let samples: Result<_, hound::Error> = match spec.sample_format {
        hound::SampleFormat::Float => reader.into_samples::<f32>().collect(),
        hound::SampleFormat::Int => {
            let scale = 1.0 / (1_i64 << (spec.bits_per_sample - 1)) as f32;
            reader
                .into_samples::<i32>()
                .map(|sample| Ok(sample? as f32 * scale))
                .collect()
        }
    };
    Ok(samples?)
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::sync::mpsc::{self, Receiver};

    use super::*;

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

    #[test]
    fn plays_blocks_then_the_fault_at_its_offset() {
        let mut source = ScriptedSource::new([
            SourceStep::Samples(vec![0.1, 0.2, 0.3]),
            SourceStep::Silence(1),
            SourceStep::Fail(AudioFault::DeviceLost),
            SourceStep::Silence(100),
        ])
        .with_block(2);
        // Twice: every capture plays the script from the start.
        for _ in 0..2 {
            let (sink, heard) = sink();
            let capture = source.open(None, sink).unwrap();
            assert_eq!(capture.device().id, "scripted");
            // The sink is dropped with the player, which ends the iteration.
            assert_eq!(
                heard.iter().collect::<Vec<_>>(),
                [
                    Heard::Samples(vec![0.1, 0.2]),
                    Heard::Samples(vec![0.3]),
                    Heard::Samples(vec![0.0]),
                    Heard::Failed(AudioFault::DeviceLost),
                ]
            );
        }
        assert_eq!(source.probe().times_opened(), 2);
    }

    #[test]
    fn stalls_at_the_end_and_closes_on_drop() {
        let mut source = ScriptedSource::new([SourceStep::Silence(1)]);
        let probe = source.probe();
        assert!(!probe.is_open());
        let (sink, heard) = sink();
        let capture = source.open(None, sink).unwrap();
        assert_eq!(heard.recv(), Ok(Heard::Samples(vec![0.0])));
        assert!(probe.is_open());
        drop(capture);
        assert!(!probe.is_open());
        assert_eq!(probe.times_opened(), 1);
    }

    #[test]
    fn gate_holds_the_audio_and_does_not_block_the_close() {
        let gate = Gate::new();
        let mut source =
            ScriptedSource::new([SourceStep::Wait(gate.clone()), SourceStep::Silence(1)]);

        let (first, heard) = sink();
        drop(source.open(None, first).unwrap());
        assert_eq!(heard.iter().count(), 0);

        let (second, heard) = sink();
        let _capture = source.open(None, second).unwrap();
        gate.open();
        assert_eq!(heard.recv(), Ok(Heard::Samples(vec![0.0])));
    }

    #[test]
    fn failing_source_is_never_opened() {
        let mut source = ScriptedSource::failing(OpenError::PermissionNotDetermined);
        let (sink, _heard) = sink();
        assert_eq!(
            source.open(None, sink).err(),
            Some(OpenError::PermissionNotDetermined)
        );
        assert_eq!(source.probe().times_opened(), 0);
    }

    #[test]
    fn opens_the_chosen_device_while_it_is_connected() {
        let device = |id: &str, default| InputDevice {
            id: id.into(),
            name: "Same name".into(),
            default,
        };
        let devices = ScriptedDevices::new(vec![device("a", false), device("b", true)]);
        let mut source = ScriptedSource::new([]).with_devices(&devices);
        assert_eq!(source.devices().list().unwrap().len(), 2);
        let mut open = |id| {
            let capture = source.open(id, sink().0)?;
            Ok(capture.device().id.clone())
        };
        assert_eq!(open(None), Ok("b".into()));
        assert_eq!(open(Some("a")), Ok("a".into()));
        devices.replace(vec![device("a", false)]);
        assert_eq!(open(Some("b")), Err(OpenError::NotConnected));
        assert!(matches!(open(None), Err(OpenError::Unavailable(_))));
        assert_eq!(source.probe().times_opened(), 2);
    }

    fn wav(
        spec: hound::WavSpec,
        write: impl Fn(&mut hound::WavWriter<&mut Cursor<Vec<u8>>>),
    ) -> Vec<u8> {
        let mut file = Cursor::new(Vec::new());
        let mut writer = hound::WavWriter::new(&mut file, spec).unwrap();
        write(&mut writer);
        writer.finalize().unwrap();
        file.into_inner()
    }

    #[test]
    fn reads_integer_and_float_wav() {
        let mut spec = hound::WavSpec {
            channels: 1,
            sample_rate: SAMPLE_RATE_HZ,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let file = wav(spec, |writer| {
            for sample in [0_i16, 16384, -32768] {
                writer.write_sample(sample).unwrap();
            }
        });
        assert_eq!(read_wav(&file[..]).unwrap(), [0.0, 0.5, -1.0]);

        spec.bits_per_sample = 32;
        spec.sample_format = hound::SampleFormat::Float;
        let file = wav(spec, |writer| writer.write_sample(0.25_f32).unwrap());
        assert_eq!(read_wav(&file[..]).unwrap(), [0.25]);

        spec.channels = 2;
        let file = wav(spec, |_| ());
        assert!(matches!(
            read_wav(&file[..]),
            Err(WavError::Format { channels: 2, .. })
        ));
    }
}
