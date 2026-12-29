use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use transcribe_cpp::{
    CancelToken, Device, Error as AsrError, Feature, Model, ModelOptions, RunOptions, Session,
    SessionOptions, Transcript, init_backends_default,
};

use crate::stats::{ms, process_memory, round, summary};
use crate::{ModelArgs, Result};

pub fn devices() -> Result<Value> {
    let start = Instant::now();
    init_backends_default()?;
    let devices = transcribe_cpp::devices();
    Ok(json!({
        "enumeration_ms": ms(start),
        "devices": devices.iter().map(device_json).collect::<Vec<_>>(),
    }))
}

fn device_json(device: &Device) -> Value {
    json!({
        "index": device.index,
        "name": device.name,
        "description": device.description,
        "kind": device.kind,
        "type": format!("{:?}", device.device_type),
        "id": device.device_id,
        "memory_total_mib": device.memory_total >> 20,
        "memory_free_mib": device.memory_free >> 20,
    })
}

fn load(args: &ModelArgs) -> Result<Model> {
    let options = ModelOptions {
        backend: args.backend.into(),
        no_mmap: args.no_mmap,
        ..Default::default()
    };
    Ok(Model::load_with(&args.model, &options)?)
}

fn open_session(args: &ModelArgs, model: &Model) -> Result<Session> {
    Ok(model.session_with(&SessionOptions {
        n_threads: args.threads,
        ..Default::default()
    })?)
}

fn run_options(args: &ModelArgs) -> RunOptions {
    RunOptions {
        language: args.language.clone(),
        ..Default::default()
    }
}

/// One decode: wall-clock milliseconds and the transcript.
fn decode(session: &mut Session, pcm: &[f32], options: &RunOptions) -> Result<(f64, Transcript)> {
    let start = Instant::now();
    let transcript = session.run(pcm, options)?;
    Ok((ms(start), transcript))
}

fn read_wav(path: &Path) -> Result<Vec<f32>> {
    let mut reader = hound::WavReader::open(path)?;
    let spec = reader.spec();
    if spec.sample_rate != 16_000 || spec.channels != 1 {
        return Err(format!("{}: expected 16 kHz mono", path.display()).into());
    }
    Ok(match spec.sample_format {
        hound::SampleFormat::Float => reader.samples::<f32>().collect::<hound::Result<_>>()?,
        hound::SampleFormat::Int => {
            let scale = (1i64 << (spec.bits_per_sample - 1)) as f32;
            reader
                .samples::<i32>()
                .map(|s| s.map(|s| s as f32 / scale))
                .collect::<hound::Result<_>>()?
        }
    })
}

fn seconds(pcm: &[f32]) -> f64 {
    round(pcm.len() as f64 / 16_000.0)
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

/// Opening a file unbuffered makes Windows drop its cached pages, so that the
/// next load reads from disk. No administrator rights needed.
#[cfg(windows)]
fn evict_from_cache(path: &Path) -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_FLAG_NO_BUFFERING: u32 = 0x2000_0000;
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_NO_BUFFERING)
        .open(path)?;
    Ok(())
}

#[cfg(not(windows))]
fn evict_from_cache(_path: &Path) -> Result<()> {
    Err("--evict-cache is only implemented on Windows; on macOS run `sudo purge` first".into())
}

/// What to do with the model file before the first load.
pub struct FileCache {
    pub evict: bool,
    pub preread: bool,
}

/// transcribe.cpp 0.6.0 reads GPU weights in 4 KiB blocks on Windows, which is
/// very slow on an uncached file. Reading it in large blocks first avoids that.
fn preread(path: &Path) -> Result<()> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut block = vec![0; 4 << 20];
    while file.read(&mut block)? > 0 {}
    Ok(())
}

pub fn bench(
    args: &ModelArgs,
    audio: &[PathBuf],
    runs: usize,
    idle_ms: u64,
    file: FileCache,
) -> Result<Value> {
    let clips = audio
        .iter()
        .map(|path| Ok((file_name(path), read_wav(path)?)))
        .collect::<Result<Vec<_>>>()?;
    let options = run_options(args);
    if file.evict {
        evict_from_cache(&args.model)?;
    }

    // What the first `listen` after a daemon start has to wait for.
    let start = Instant::now();
    init_backends_default()?;
    let init_ms = ms(start);
    let start = Instant::now();
    if file.preread {
        preread(&args.model)?;
    }
    let preread_ms = file.preread.then(|| ms(start));
    let start = Instant::now();
    let model = load(args)?;
    let load_first_ms = ms(start);
    let start = Instant::now();
    let mut session = open_session(args, &model)?;
    let session_ms = ms(start);
    let (first_decode_ms, _) = decode(&mut session, &clips[0].1, &options)?;

    let mut files = Vec::new();
    let mut all = Vec::new();
    for (name, pcm) in &clips {
        let mut samples = Vec::new();
        let mut last = None;
        for _ in 0..runs {
            thread::sleep(Duration::from_millis(idle_ms));
            let (elapsed, transcript) = decode(&mut session, pcm, &options)?;
            samples.push(elapsed);
            last = Some(transcript);
        }
        all.extend_from_slice(&samples);
        files.push(json!({
            "file": name,
            "audio_s": seconds(pcm),
            "decode_ms": summary(&samples),
            "last_run": last.map(|t| json!({
                "mel_ms": round(t.timings.mel_ms.into()),
                "encode_ms": round(t.timings.encode_ms.into()),
                "decode_ms": round(t.timings.decode_ms.into()),
                "language": t.language,
                "text": t.text,
            })),
        }));
    }
    let loaded_memory = process_memory();
    let device = model.device()?;
    let info = json!({
        "arch": model.arch(),
        "variant": model.variant(),
        "backend": model.backend(),
        "device": device_json(&device),
        "supports_cancellation": model.supports(Feature::Cancellation),
        "supports_vocabulary": model.supports(Feature::Vocabulary),
    });
    drop(session);
    drop(model);

    // Same process, file cached and driver initialised: a wake after idle unload.
    let mut reloads = Vec::new();
    let mut reload_decodes = Vec::new();
    for _ in 0..3 {
        let start = Instant::now();
        let model = load(args)?;
        let mut session = open_session(args, &model)?;
        reloads.push(ms(start));
        reload_decodes.push(decode(&mut session, &clips[0].1, &options)?.0);
    }

    Ok(json!({
        "model_file": file_name(&args.model),
        "model": info,
        "threads": args.threads,
        "no_mmap": args.no_mmap,
        "language": args.language,
        "idle_ms": idle_ms,
        "cache_evicted": file.evict,
        "preread_ms": preread_ms,
        "backend_init_ms": init_ms,
        "load_first_ms": load_first_ms,
        "session_ms": session_ms,
        "first_decode_ms": first_decode_ms,
        "decode_ms": summary(&all),
        "reload_ms": summary(&reloads),
        "first_decode_after_reload_ms": summary(&reload_decodes),
        "memory_with_model": loaded_memory,
        "memory_after_unload": process_memory(),
        "files": files,
    }))
}

pub fn cancel(args: &ModelArgs, audio: &Path, runs: usize) -> Result<Value> {
    let pcm = read_wav(audio)?;
    let options = run_options(args);
    init_backends_default()?;
    let model = load(args)?;
    let mut session = open_session(args, &model)?;
    let mut full = Vec::new();
    decode(&mut session, &pcm, &options)?;
    for _ in 0..3 {
        full.push(decode(&mut session, &pcm, &options)?.0);
    }
    let full = summary(&full).expect("three samples");
    let full_ms = serde_json::to_value(&full)?["median"]
        .as_f64()
        .expect("median is a number");

    let token = CancelToken::new();
    session.set_cancel_token(&token);
    let mut points = Vec::new();
    for percent in [0, 10, 25, 50, 75, 90] {
        let delay = Duration::from_secs_f64(full_ms / 1000.0 * f64::from(percent) / 100.0);
        let mut latencies = Vec::new();
        let mut completed = 0;
        for _ in 0..runs {
            token.reset();
            let start = Instant::now();
            // The run stays on this thread; another one cancels, as in the daemon.
            let (outcome, end, cancelled_at) = thread::scope(|scope| {
                let canceller = scope.spawn(|| {
                    // `sleep` is too coarse on Windows for decodes of tens of ms.
                    while start.elapsed() < delay {
                        std::hint::spin_loop();
                    }
                    token.cancel();
                    Instant::now()
                });
                let outcome = session.run(&pcm, &options);
                let end = Instant::now();
                (outcome, end, canceller.join().expect("canceller"))
            });
            match outcome {
                Err(AsrError::Aborted { .. }) => {
                    let latency = end.saturating_duration_since(cancelled_at);
                    latencies.push(round(latency.as_secs_f64() * 1000.0));
                }
                // The decode ended before noticing the request.
                Ok(_) => completed += 1,
                Err(error) => return Err(error.into()),
            }
        }
        points.push(json!({
            "cancel_at_percent": percent,
            "aborted": latencies.len(),
            "completed_anyway": completed,
            "latency_ms": summary(&latencies),
        }));
    }
    token.reset();
    let usable_after = decode(&mut session, &pcm, &options).is_ok();

    Ok(json!({
        "model_file": file_name(&args.model),
        "backend": model.backend(),
        "audio_s": seconds(&pcm),
        "supports_cancellation": model.supports(Feature::Cancellation),
        "full_decode_ms": full,
        "points": points,
        "session_usable_after_cancel": usable_after,
    }))
}

pub fn cycles(args: &ModelArgs, audio: &Path, cycles: usize, sample_every: usize) -> Result<Value> {
    let pcm = read_wav(audio)?;
    let options = run_options(args);
    init_backends_default()?;
    let before = process_memory();
    let mut samples = Vec::new();
    let mut load_times = Vec::new();
    let mut decode_times = Vec::new();
    let mut texts = std::collections::BTreeSet::new();
    let start = Instant::now();
    for cycle in 1..=cycles {
        let load_start = Instant::now();
        let model = load(args)?;
        let mut session = open_session(args, &model)?;
        load_times.push(ms(load_start));
        let (elapsed, transcript) = decode(&mut session, &pcm, &options)?;
        decode_times.push(elapsed);
        texts.insert(transcript.text);
        // Device memory is system-wide: other applications add noise.
        let device = model.device()?;
        let loaded = process_memory();
        drop(session);
        drop(model);
        if cycle == 1 || cycle % sample_every == 0 {
            let free_after = transcribe_cpp::devices()
                .into_iter()
                .find(|d| *d == device)
                .map(|d| d.memory_free >> 20);
            samples.push(json!({
                "cycle": cycle,
                "loaded": loaded,
                "unloaded": process_memory(),
                "device_free_loaded_mib": device.memory_free >> 20,
                "device_free_unloaded_mib": free_after,
            }));
        }
    }
    Ok(json!({
        "model_file": file_name(&args.model),
        "backend": format!("{:?}", transcribe_cpp::Backend::from(args.backend)),
        "cycles": cycles,
        "total_s": round(start.elapsed().as_secs_f64()),
        "before": before,
        "load_ms": summary(&load_times),
        "decode_ms": summary(&decode_times),
        "distinct_transcripts": texts.len(),
        "samples": samples,
    }))
}
