//! The log file.
//!
//! It never contains dictated text, except at the `debug` level, which has to
//! be asked for with [`LEVEL_VARIABLE`]. Panic messages count as dictated
//! text, because they can quote what was being processed.

use std::error::Error;
use std::fs::{self, OpenOptions};
use std::panic;
use std::path::Path;
use std::thread;

use log::LevelFilter;

/// Minimum level of the messages to log: `error`, `warn`, `info` (the
/// default) or `debug`.
const LEVEL_VARIABLE: &str = "LOCAL_DICT_AI_LOG";

/// Sends the log of this process to a file.
pub fn start(file: &Path) -> Result<(), Box<dyn Error>> {
    let level = match std::env::var(LEVEL_VARIABLE) {
        Ok(level) => level
            .parse()
            .map_err(|_| format!("{LEVEL_VARIABLE} is not a log level: {level}"))?,
        Err(_) => LevelFilter::Info,
    };

    if let Some(directory) = file.parent() {
        fs::create_dir_all(directory)?;
    }
    let mut options = OpenOptions::new();
    options.append(true).create(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options.open(file)?;

    env_logger::Builder::new()
        // Libraries do not know what must stay out of the log.
        .filter_level(LevelFilter::Off)
        .filter_module(env!("CARGO_CRATE_NAME"), level)
        // Except this one: from `warn` up, version 0.1.2 talks about devices,
        // durations, lost frames, errors of the system and panics of our sink,
        // which has never seen any text. To be checked again at every update.
        .filter_module("handy_recorder", level.min(LevelFilter::Warn))
        .target(env_logger::Target::Pipe(Box::new(file)))
        .try_init()?;
    panic::set_hook(Box::new(|info| {
        let thread = thread::current();
        let name = thread.name().unwrap_or("unnamed");
        let place = info.location().map(ToString::to_string).unwrap_or_default();
        log::error!("thread {name} panicked at {place}");
        log::debug!("{info}");
    }));
    Ok(())
}
