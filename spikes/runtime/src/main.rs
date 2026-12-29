//! Measurement program for spike 2: inference runtime and audio capture.
//!
//! Every subcommand prints exactly one JSON document on stdout; diagnostics
//! of the native library go to stderr. No audio is ever written to disk.

mod asr;
mod capture;
mod stats;

use std::error::Error;
use std::path::PathBuf;
use std::time::Duration;

use clap::{Args, Parser, Subcommand, ValueEnum};
use transcribe_cpp::Backend;

pub type Result<T> = std::result::Result<T, Box<dyn Error>>;

#[derive(Parser)]
#[command(about = "Runtime and capture measurements, as JSON on stdout")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// List the compute devices this build can see.
    Devices,
    /// Measure model load and decode times.
    Bench {
        #[command(flatten)]
        model: ModelArgs,
        /// WAV files, 16 kHz mono.
        #[arg(required = true)]
        audio: Vec<PathBuf>,
        /// Decodes of each file after the first one.
        #[arg(long, default_value_t = 5)]
        runs: usize,
        /// Pause before each decode, to let the GPU clocks drop.
        #[arg(long, default_value_t = 0)]
        idle_ms: u64,
        /// Drop the model file from the OS cache before loading (Windows only).
        #[arg(long)]
        evict_cache: bool,
        /// Read the model file once, in large blocks, before loading it.
        #[arg(long)]
        preread: bool,
    },
    /// Measure how long a decode takes to return after a cancel request.
    Cancel {
        #[command(flatten)]
        model: ModelArgs,
        audio: PathBuf,
        /// Repetitions for each cancel point.
        #[arg(long, default_value_t = 10)]
        runs: usize,
    },
    /// Load, transcribe and unload repeatedly, sampling memory.
    Cycles {
        #[command(flatten)]
        model: ModelArgs,
        audio: PathBuf,
        #[arg(long, default_value_t = 200)]
        cycles: usize,
        /// Keep one sample every N cycles in the output.
        #[arg(long, default_value_t = 10)]
        sample_every: usize,
    },
    /// List microphones and time the first audio block. Audio is discarded.
    Capture {
        /// Device id, as listed by this same command. Default: system default.
        #[arg(long)]
        device: Option<String>,
        /// Number of open/close repetitions; 0 only lists the devices.
        #[arg(long, default_value_t = 10)]
        runs: usize,
        /// Seconds to keep each capture open after the first block. Raise it
        /// to unplug the microphone or suspend the machine meanwhile.
        #[arg(long, default_value_t = 1)]
        hold_s: u64,
        /// Load this model in parallel, as a cold `listen` would.
        #[arg(long)]
        load_model: Option<PathBuf>,
        #[arg(long, value_enum, default_value_t = BackendArg::Cpu)]
        backend: BackendArg,
    },
}

#[derive(Args)]
pub struct ModelArgs {
    #[arg(long)]
    model: PathBuf,
    #[arg(long, value_enum)]
    backend: BackendArg,
    /// Language hint. Leave unset for Parakeet, which detects it.
    #[arg(long)]
    language: Option<String>,
    /// CPU threads; 0 is the library default.
    #[arg(long, default_value_t = 0)]
    threads: i32,
    /// Read the weights instead of memory-mapping the model file.
    #[arg(long)]
    no_mmap: bool,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum BackendArg {
    /// Let the library choose.
    Auto,
    Cpu,
    Metal,
    Vulkan,
    Cuda,
}

impl From<BackendArg> for Backend {
    fn from(value: BackendArg) -> Self {
        match value {
            BackendArg::Auto => Backend::Auto,
            BackendArg::Cpu => Backend::Cpu,
            BackendArg::Metal => Backend::Metal,
            BackendArg::Vulkan => Backend::Vulkan,
            BackendArg::Cuda => Backend::Cuda,
        }
    }
}

fn main() -> Result<()> {
    let report = match Cli::parse().command {
        Command::Devices => asr::devices()?,
        Command::Bench {
            model,
            audio,
            runs,
            idle_ms,
            evict_cache,
            preread,
        } => {
            let file = asr::FileCache {
                evict: evict_cache,
                preread,
            };
            asr::bench(&model, &audio, runs, idle_ms, file)?
        }
        Command::Cancel { model, audio, runs } => asr::cancel(&model, &audio, runs)?,
        Command::Cycles {
            model,
            audio,
            cycles,
            sample_every,
        } => asr::cycles(&model, &audio, cycles, sample_every)?,
        Command::Capture {
            device,
            runs,
            hold_s,
            load_model,
            backend,
        } => capture::run(
            device,
            runs,
            Duration::from_secs(hold_s),
            load_model,
            backend,
        )?,
    };
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}
