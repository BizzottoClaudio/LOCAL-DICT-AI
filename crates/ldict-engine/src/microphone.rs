//! The real microphone.

#![expect(
    unused_variables,
    reason = "stub: remove when implementing the microphone"
)]

use crate::{AudioSink, AudioSource, Capture, OpenError};

/// Captures from the default input device of the system.
#[derive(Debug, Default)]
pub struct Microphone {}

impl AudioSource for Microphone {
    fn open(&mut self, sink: AudioSink) -> Result<Box<dyn Capture>, OpenError> {
        todo!("microphone")
    }
}
