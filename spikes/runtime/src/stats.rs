use std::time::Instant;

use serde::Serialize;
use serde_json::{Value, json};

pub fn ms(start: Instant) -> f64 {
    round(start.elapsed().as_secs_f64() * 1000.0)
}

pub fn round(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

#[derive(Serialize)]
pub struct Summary {
    n: usize,
    min: f64,
    median: f64,
    p95: f64,
    max: f64,
}

/// `None` when there are no samples.
pub fn summary(samples: &[f64]) -> Option<Summary> {
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    let last = sorted.len().checked_sub(1)?;
    // Nearest-rank percentiles: always a value that was actually measured.
    let at = |q: f64| sorted[((q * sorted.len() as f64).ceil() as usize).clamp(1, last + 1) - 1];
    Some(Summary {
        n: sorted.len(),
        min: sorted[0],
        median: at(0.5),
        p95: at(0.95),
        max: sorted[last],
    })
}

/// Resident and committed memory of this process, in MiB.
pub fn process_memory() -> Value {
    match memory_stats::memory_stats() {
        Some(m) => json!({
            "resident_mib": m.physical_mem >> 20,
            "committed_mib": m.virtual_mem >> 20,
        }),
        None => Value::Null,
    }
}
