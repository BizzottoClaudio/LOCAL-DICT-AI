use std::path::PathBuf;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use handy_recorder::{
    AudioChunk, Recorder, RecorderConfig, Sink, list_input_devices, permission_status,
};
use serde_json::{Value, json};
use transcribe_cpp::{Model, ModelOptions, init_backends_default};

use crate::stats::{ms, round, summary};
use crate::{BackendArg, Result};

/// Reports the first chunk and counts frames. Samples are never kept.
struct CountingSink {
    first: Option<mpsc::Sender<Instant>>,
    frames: usize,
    silent_chunks: usize,
    chunks: usize,
}

impl Sink for CountingSink {
    fn process_chunk(&mut self, chunk: AudioChunk<'_>) {
        if let Some(first) = self.first.take() {
            let _ = first.send(Instant::now());
        }
        self.frames += chunk.valid_frames;
        self.chunks += 1;
        self.silent_chunks += usize::from(chunk.is_digital_silence());
    }
}

pub fn run(
    device: Option<String>,
    runs: usize,
    hold: Duration,
    load_model: Option<PathBuf>,
    backend: BackendArg,
) -> Result<Value> {
    let start = Instant::now();
    let devices = list_input_devices()?;
    let list_ms = ms(start);
    let devices: Vec<Value> = devices
        .iter()
        .map(|d| {
            json!({
                "id": d.id,
                "name": d.name,
                "backend": d.backend,
                "is_default": d.is_default,
                "id_is_stable": d.id_is_stable,
                "channels": d.channels,
            })
        })
        .collect();

    let mut attempts = Vec::new();
    let mut ready = Vec::new();
    for _ in 0..runs {
        let attempt = measure_once(device.clone(), hold, load_model.clone(), backend)?;
        ready.extend(attempt["first_chunk_ms"].as_f64());
        attempts.push(attempt);
    }
    Ok(json!({
        "permission": format!("{:?}", permission_status()),
        "list_devices_ms": list_ms,
        "devices": devices,
        "model_loaded_in_parallel": load_model.is_some(),
        "first_chunk_ms": summary(&ready),
        "attempts": attempts,
    }))
}

/// Times are counted from the request, as `listen` to `ready` would be.
fn measure_once(
    device: Option<String>,
    hold: Duration,
    load_model: Option<PathBuf>,
    backend: BackendArg,
) -> Result<Value> {
    let start = Instant::now();
    let loader = load_model.map(|path| {
        thread::spawn(move || {
            init_backends_default().map_err(|e| e.to_string())?;
            let options = ModelOptions {
                backend: backend.into(),
                ..Default::default()
            };
            let model = Model::load_with(path, &options).map_err(|e| e.to_string())?;
            let loaded_ms = ms(start);
            drop(model);
            Ok::<f64, String>(loaded_ms)
        })
    });

    let (failure_tx, failure_rx) = mpsc::channel();
    let config = RecorderConfig {
        device,
        ..RecorderConfig::speech()
    };
    let recorder = match Recorder::open_with_failure_handler(config, move |error| {
        let _ = failure_tx.send(error.to_string());
    }) {
        Ok(recorder) => recorder,
        Err(error) => {
            return Ok(json!({
                "open_error": error.to_string(),
                "kind": format!("{:?}", error.kind()),
            }));
        }
    };
    let open_ms = ms(start);
    let (first_tx, first_rx) = mpsc::channel();
    recorder.start(CountingSink {
        first: Some(first_tx),
        frames: 0,
        silent_chunks: 0,
        chunks: 0,
    })?;
    let first_chunk_ms = first_rx
        .recv_timeout(Duration::from_secs(10))
        .ok()
        .map(|at| round((at - start).as_secs_f64() * 1000.0));
    let hold_start = Instant::now();
    let failure = failure_rx.recv_timeout(hold).ok().map(|error| {
        json!({
            "error": error,
            "after_first_chunk_ms": ms(hold_start),
        })
    });
    let stop_start = Instant::now();
    let stopped = recorder.stop()?;
    let stop_ms = ms(stop_start);
    let info = recorder.info().clone();
    let close_start = Instant::now();
    recorder.close()?;
    let close_ms = ms(close_start);
    let model_loaded_ms = loader
        .map(|handle| handle.join().expect("model loader"))
        .transpose()?;

    Ok(json!({
        "device": info.device.name,
        "device_rate": info.device_format.sample_rate,
        "device_channels": info.device_format.channels,
        "open_ms": open_ms,
        "first_chunk_ms": first_chunk_ms,
        "model_loaded_ms": model_loaded_ms,
        "stop_ms": stop_ms,
        "close_ms": close_ms,
        "frames": stopped.sink.frames,
        "chunks": stopped.sink.chunks,
        "digitally_silent_chunks": stopped.sink.silent_chunks,
        "dropped_frames": stopped.dropped_frames,
        "end_reason": format!("{:?}", stopped.end_reason),
        "failure": failure,
    }))
}
