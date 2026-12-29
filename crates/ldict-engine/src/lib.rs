//! The parts of the daemon that touch hardware, native code or time, behind
//! traits.
//!
//! | Trait | Scripted | Real |
//! |---|---|---|
//! | [`Engine`], [`Model`] | [`ScriptedEngine`](scripted::ScriptedEngine) | `transcribe`, feature `transcribe-cpp` |
//! | [`Vad`] | [`ScriptedVad`](scripted::ScriptedVad) | `transcribe`, feature `transcribe-cpp` |
//! | [`AudioSource`], [`Capture`], [`DeviceList`] | [`ScriptedSource`](scripted::ScriptedSource) | `microphone`, feature `microphone` |
//! | [`Clock`] | [`ManualClock`](scripted::ManualClock) | [`SystemClock`] |
//!
//! The scripted versions are always compiled, because the daemon itself can
//! be started with them for black-box tests.
//!
//! All audio is mono `f32` at [`SAMPLE_RATE_HZ`](ldict_proto::SAMPLE_RATE_HZ).

mod audio;
mod cancel;
mod clock;
mod engine;
#[cfg(feature = "microphone")]
pub mod microphone;
pub mod scripted;
#[cfg(feature = "transcribe-cpp")]
pub mod transcribe;
mod vad;

pub use audio::{
    AudioEvent, AudioFault, AudioSink, AudioSource, Capture, DeviceList, ListError, OpenError,
};
pub use cancel::CancelToken;
pub use clock::{Clock, SystemClock};
pub use engine::{CPU, DecodeOptions, Engine, Gpu, LoadError, Model, ModelTraits, TranscribeError};
pub use vad::{Vad, VadError};

use std::sync::{Mutex, MutexGuard, PoisonError};

/// A panic in one thread must not hide behind a poisoned lock in another.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
