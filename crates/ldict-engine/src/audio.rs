use std::sync::Arc;

use ldict_proto::names::CLI;
use ldict_proto::{DeviceInfo, ErrorKind, InputDevice, Permission};

/// Where the audio comes from: a microphone, or a script.
pub trait AudioSource: Send {
    /// Opens the device with this id, or the system default one, and starts
    /// delivering to `sink`.
    ///
    /// Checks the permission first and never provokes the system prompt: if
    /// the user has not decided yet, it fails without touching the device.
    ///
    /// It can take long, for example with Bluetooth headsets, and success
    /// does not mean that audio is flowing: the first
    /// [`AudioEvent::Samples`] does. A device that never delivers is reported
    /// as [`AudioFault::Stalled`].
    ///
    /// # Errors
    ///
    /// See [`OpenError`].
    fn open(
        &mut self,
        device: Option<&str>,
        sink: AudioSink,
    ) -> Result<Box<dyn Capture>, OpenError>;

    /// Lists the devices that can be opened, also while this source is busy.
    fn devices(&self) -> Arc<dyn DeviceList>;
}

/// The input devices of the system.
pub trait DeviceList: Send + Sync {
    /// The devices connected now, in the order of the system. Opens none, and
    /// never provokes the system prompt.
    ///
    /// It can take long if the audio system does not answer.
    ///
    /// # Errors
    ///
    /// If the system does not tell.
    fn list(&self) -> Result<Vec<InputDevice>, ListError>;

    /// Whether this process can open them. Never provokes the system prompt.
    fn permission(&self) -> Permission;
}

/// The devices cannot be listed; carries the reason.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("cannot list the microphones: {0}")]
pub struct ListError(pub String);

/// An open device. Dropping it closes the device.
///
/// When the drop returns, the device is closed and the sink will not be
/// called again. For this reason it must not be dropped from inside the sink.
pub trait Capture: Send {
    /// The device in use.
    fn device(&self) -> &DeviceInfo;
}

/// Receives the audio of one capture, on a thread owned by the source.
///
/// It must return promptly: hand the samples over and do the work elsewhere.
pub type AudioSink = Box<dyn FnMut(AudioEvent<'_>) + Send>;

/// What a capture delivers.
#[derive(Debug, Clone, PartialEq)]
pub enum AudioEvent<'a> {
    /// The next samples, without gaps. Never empty; the length varies.
    Samples(&'a [f32]),
    /// The capture broke. Always the last event.
    Failed(AudioFault),
}

/// Why a capture broke.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AudioFault {
    /// The device was unplugged or disabled.
    #[error("the microphone was disconnected")]
    DeviceLost,
    /// The device stopped delivering, or the computer was suspended.
    #[error("the microphone stopped delivering audio")]
    Stalled,
    /// Any other failure, with the message of the system.
    #[error("audio capture failed: {0}")]
    Other(String),
}

/// Why a device cannot be opened.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OpenError {
    /// The user, or a policy, denied access.
    #[error("access to the microphone is denied; `{CLI} doctor` tells where to allow it", CLI = CLI)]
    PermissionDenied,
    /// The user has not been asked yet.
    #[error(
        "access to the microphone has not been authorized yet; run `{CLI} doctor` in a terminal",
        CLI = CLI
    )]
    PermissionNotDetermined,
    /// The device with the requested id is not connected, or not any more.
    #[error("the microphone is not connected")]
    NotConnected,
    /// No device, or one that cannot be used.
    #[error("no usable microphone: {0}")]
    Unavailable(String),
}

impl From<&OpenError> for ErrorKind {
    fn from(error: &OpenError) -> Self {
        match error {
            OpenError::PermissionDenied => Self::MicDenied,
            OpenError::PermissionNotDetermined => Self::MicNotDetermined,
            OpenError::NotConnected | OpenError::Unavailable(_) => Self::MicUnavailable,
        }
    }
}
