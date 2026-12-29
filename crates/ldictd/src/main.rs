//! `ldictd`, the dictation daemon.
//!
//! It turns the effects of [`ldict_core::session::Machine`] into calls to the
//! traits of `ldict-engine` and `ldict-ipc`, and their outcomes into inputs.

// No console window: the daemon runs in the background.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod absent;
mod config;
mod daemon;
mod logging;
#[cfg(all(target_os = "macos", feature = "microphone"))]
mod permission;
#[cfg(feature = "scripted")]
mod scripted;

use std::error::Error;
use std::io::{self, Write};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use ldict_engine::{Engine, Gpu, LoadError, SystemClock, Vad};
use ldict_ipc::paths::Paths;
use ldict_ipc::{NativeTransport, Transport};
use ldict_models::Store;

use config::Config;
use daemon::{Backends, Daemon, Settings};

/// How long a client can take to read a message before its session is cancelled.
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            // The CLI that started it looks for this line, to tell the reason.
            log::error!("process {}: {error}", std::process::id());
            // `eprintln` panics if nobody can read it.
            let _ = writeln!(io::stderr(), "ldictd: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    #[cfg(all(target_os = "macos", feature = "microphone"))]
    if permission::command()? {
        return Ok(());
    }
    let paths = Paths::from_env()?;
    logging::start(&paths.log_file())?;
    log::info!(
        "ldictd {} starting, process {}",
        env!("CARGO_PKG_VERSION"),
        std::process::id()
    );
    #[cfg(all(target_os = "macos", feature = "microphone"))]
    permission::warn_if_borrowed();
    let config = Config::load(&paths.config)?;

    let models = Store::new(paths.data.join("models"));
    let gpu = config.gpu();

    let mut arguments = std::env::args_os().skip(1);
    #[cfg(feature = "scripted")]
    let (backends, write_timeout, console) =
        scripted::load(&mut arguments, models, gpu, |models, gpu| {
            backends(&paths, models, gpu)
        })?;
    #[cfg(not(feature = "scripted"))]
    let (backends, write_timeout) = (backends(&paths, models, gpu)?, WRITE_TIMEOUT);
    if let Some(argument) = arguments.next() {
        return Err(format!("unexpected argument: {}", argument.display()).into());
    }

    let settings = Settings {
        session: config.session(),
        segmenter: config.segmenter(backends.vad.frame_samples()),
        decode: config.decode(),
        model: config.model,
        device: config.device,
        config_file: paths.config,
        write_timeout,
    };
    let transport = NativeTransport::new(&paths.data);
    let listener = transport.bind()?;
    log::info!("listening");

    let daemon = Daemon::new(backends, settings);
    let shutdown = daemon.shutdown_handle();
    // SIGINT, SIGTERM and SIGHUP; on Windows, where `ldict service stop` uses
    // the pipe instead, the events of a console, if the daemon has one. Being told about the end of the Windows session would
    // take a window, hence unsafe code.
    ctrlc::set_handler(move || shutdown.shut_down())?;
    #[cfg(feature = "scripted")]
    if let Some(console) = console {
        console.start(daemon.shutdown_handle());
    }

    daemon.run(listener, || {
        transport.connect(Duration::from_millis(100)).ok()
    })?;
    log::info!("stopped");
    Ok(())
}

/// The real ones, as far as this build has them.
fn backends(paths: &Paths, models: Store, gpu: Gpu) -> Result<Backends, LoadError> {
    let clock = Arc::new(SystemClock::new());
    #[cfg(feature = "microphone")]
    let source = ldict_engine::microphone::Microphone::new(clock.clone());
    #[cfg(not(feature = "microphone"))]
    let source = absent::NoMicrophone;
    let (engine, vad) = speech(paths, gpu)?;
    Ok(Backends {
        source: Box::new(source),
        vad,
        engine,
        clock,
        models,
    })
}

type Speech = (Box<dyn Engine>, Box<dyn Vad>);

#[cfg(feature = "transcribe-cpp")]
fn speech(paths: &Paths, gpu: Gpu) -> Result<Speech, LoadError> {
    use ldict_engine::transcribe::{SileroVad, TranscribeEngine};
    let vad = SileroVad::install(&paths.data.join("models"))?;
    Ok((Box::new(TranscribeEngine::new(gpu)), Box::new(vad)))
}

#[cfg(not(feature = "transcribe-cpp"))]
fn speech(_paths: &Paths, _gpu: Gpu) -> Result<Speech, LoadError> {
    Ok((Box::new(absent::NoEngine), Box::new(absent::NoVad)))
}
