//! What this build lacks: microphone, voice detector and engine. The daemon
//! starts, answers, and refuses every session with the reason.

#[cfg(not(feature = "microphone"))]
pub use microphone::NoMicrophone;
#[cfg(not(feature = "transcribe-cpp"))]
pub use speech::{NoEngine, NoVad};

#[cfg(not(feature = "microphone"))]
mod microphone {
    use std::sync::Arc;

    use ldict_engine::{AudioSink, AudioSource, Capture, DeviceList, ListError, OpenError};
    use ldict_proto::{InputDevice, Permission};

    const REASON: &str = "this build has no microphone support";

    pub struct NoMicrophone;

    impl AudioSource for NoMicrophone {
        fn open(
            &mut self,
            _device: Option<&str>,
            _sink: AudioSink,
        ) -> Result<Box<dyn Capture>, OpenError> {
            Err(OpenError::Unavailable(REASON.into()))
        }

        fn devices(&self) -> Arc<dyn DeviceList> {
            Arc::new(Self)
        }
    }

    impl DeviceList for NoMicrophone {
        fn list(&self) -> Result<Vec<InputDevice>, ListError> {
            Err(ListError(REASON.into()))
        }

        fn permission(&self) -> Permission {
            Permission::Unknown
        }
    }
}

#[cfg(not(feature = "transcribe-cpp"))]
mod speech {
    use std::path::Path;

    use ldict_engine::{Engine, LoadError, Model, Vad, VadError};

    pub struct NoVad;

    impl Vad for NoVad {
        fn frame_samples(&self) -> u32 {
            512
        }

        fn feed(&mut self, _samples: &[f32]) -> Result<Vec<f32>, VadError> {
            Err(VadError("this build has no detector".into()))
        }

        fn reset(&mut self) {}
    }

    pub struct NoEngine;

    impl Engine for NoEngine {
        fn load(&mut self, _path: &Path) -> Result<Box<dyn Model>, LoadError> {
            Err(LoadError::NoEngine)
        }

        fn device(&self) -> Result<String, LoadError> {
            Err(LoadError::NoEngine)
        }
    }
}
