//! The real `ldictd` and `ldict`, over the real transport, with scripted
//! microphone, engine and clock. "Livello 2" of `TEST-PLAN.md`: the tests have
//! the names used there.
//!
//! Needs both programs and the scripted mode:
//! `cargo test --workspace --features ldictd/scripted`.

mod devices;
mod doctor;
mod faults;
mod lifecycle;
mod models;
mod options;
mod output;
#[cfg(feature = "transcribe-cpp")]
mod real_models;
#[cfg_attr(target_os = "macos", path = "service_macos.rs")]
mod service;
mod sessions;
mod stdin;
mod support;
mod update;
