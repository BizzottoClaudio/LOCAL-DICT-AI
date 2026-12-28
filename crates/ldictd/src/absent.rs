//! What this build lacks: microphone, voice detector and engine. The daemon
//! starts, answers, and refuses every session with the reason.

use std::path::Path;

use ldict_engine::{AudioSink, AudioSource, Capture, Engine, LoadError, Model, OpenError};
use ldict_engine::{Vad, VadError};

pub struct NoMicrophone;

impl AudioSource for NoMicrophone {
    fn open(&mut self, _sink: AudioSink) -> Result<Box<dyn Capture>, OpenError> {
        Err(OpenError::Unavailable(
            "this build has no microphone support".into(),
        ))
    }
}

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
    fn load(&mut self, path: &Path) -> Result<Box<dyn Model>, LoadError> {
        Err(LoadError::Failed {
            path: path.into(),
            reason: "this build has no speech engine".into(),
        })
    }
}
