//! Deterministic stand-ins that follow a script. None of them sleeps: whatever
//! has to happen "later" waits for a [`Gate`] or for [`ManualClock::advance`].

mod clock;
mod engine;
mod gate;
mod source;
mod vad;

pub use clock::ManualClock;
pub use engine::{DecodeStep, EngineCall, EngineLog, LoadStep, ScriptedEngine};
pub use gate::Gate;
pub use source::{ScriptedDevices, ScriptedSource, SourceProbe, SourceStep, WavError, read_wav};
pub use vad::ScriptedVad;
