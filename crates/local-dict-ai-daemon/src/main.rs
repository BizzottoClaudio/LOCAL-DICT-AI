//! `local-dict-ai-daemon`, the dictation daemon.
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

use ldict_engine::{AudioSource, Clock, Engine, Gpu, LoadError, SystemClock, Vad};
use ldict_ipc::paths::Paths;
use ldict_ipc::{NativeTransport, Transport};
use ldict_models::Store;
use ldict_proto::Reply;
use ldict_proto::codec::encode;
use ldict_proto::names::DAEMON;

use config::Config;
use daemon::examine::{self, Examiner};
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
            let _ = writeln!(io::stderr(), "{DAEMON}: {error}");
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
    if std::env::args_os().skip(1).eq(["--examine"]) {
        examine_and_print(paths)?;
        return Ok(());
    }
    logging::start(&paths.log_file())?;
    log::info!(
        "{DAEMON} {} starting, process {}",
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
        config,
        config_file: paths.config,
        write_timeout,
    };
    let transport = NativeTransport::new(&paths.data);
    let listener = transport.bind()?;
    log::info!("listening");

    let daemon = Daemon::new(backends, settings);
    let shutdown = daemon.shutdown_handle();
    // SIGINT, SIGTERM and SIGHUP; on Windows, where `local-dict-ai service
    // stop` uses the pipe instead, the events of a console, if the daemon has
    // one. Being told about the end of the Windows session would take a window,
    // hence unsafe code.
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

/// Answers an `Examine` on stdout, without a daemon. Writes nothing else, not
/// even to the log.
fn examine_and_print(paths: Paths) -> io::Result<()> {
    let print = |reply: Reply| {
        let mut stdout = io::stdout().lock();
        stdout.write_all(&encode(&reply))?;
        stdout.flush()
    };
    print(Reply::Program(examine::this_program()))?;
    let examiner = Examiner {
        devices: microphone(Arc::new(SystemClock::new())).devices(),
        models: Store::new(paths.data.join("models")),
        config_file: paths.config,
        running: None,
    };
    examiner.run(
        |gpu| engine(gpu).device(),
        // Without a reader the last one fails, too.
        |check| drop(print(Reply::Check(check))),
    );
    print(Reply::Done)
}

/// The real ones, as far as this build has them.
fn backends(paths: &Paths, models: Store, gpu: Gpu) -> Result<Backends, LoadError> {
    let clock = Arc::new(SystemClock::new());
    Ok(Backends {
        source: microphone(clock.clone()),
        vad: vad(paths)?,
        engine: engine(gpu),
        clock,
        models,
    })
}

#[cfg(feature = "microphone")]
fn microphone(clock: Arc<dyn Clock>) -> Box<dyn AudioSource> {
    Box::new(ldict_engine::microphone::Microphone::new(clock))
}

#[cfg(not(feature = "microphone"))]
fn microphone(_clock: Arc<dyn Clock>) -> Box<dyn AudioSource> {
    Box::new(absent::NoMicrophone)
}

#[cfg(feature = "transcribe-cpp")]
fn engine(gpu: Gpu) -> Box<dyn Engine> {
    Box::new(ldict_engine::transcribe::TranscribeEngine::new(gpu))
}

#[cfg(not(feature = "transcribe-cpp"))]
fn engine(_gpu: Gpu) -> Box<dyn Engine> {
    Box::new(absent::NoEngine)
}

#[cfg(feature = "transcribe-cpp")]
fn vad(paths: &Paths) -> Result<Box<dyn Vad>, LoadError> {
    use ldict_engine::transcribe::SileroVad;
    Ok(Box::new(SileroVad::install(&paths.data.join("models"))?))
}

#[cfg(not(feature = "transcribe-cpp"))]
fn vad(_paths: &Paths) -> Result<Box<dyn Vad>, LoadError> {
    Ok(Box::new(absent::NoVad))
}
