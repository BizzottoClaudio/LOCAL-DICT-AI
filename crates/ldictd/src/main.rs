//! `ldictd`, the dictation daemon.
//!
//! It turns the effects of [`ldict_core::session::Machine`] into calls to the
//! traits of `ldict-engine` and `ldict-ipc`, and their outcomes into inputs.

// No console window: the daemon runs in the background.
#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() {
    todo!("daemon")
}
