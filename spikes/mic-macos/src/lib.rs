//! Shared by the daemon (`micspiked`) and its client (`micspike`).
//!
//! Private protocol: one command line in, `key=value` lines out, then EOF.

use std::path::PathBuf;

/// Bundle identifier, code signing identifier and launchd label, all the same.
pub const LABEL: &str = "local.ldict.micspike";

/// Longest capture accepted by the daemon, in seconds.
pub const MAX_CAPTURE_SECS: u64 = 60;

/// How long `request` waits for the user to answer the prompt, in seconds.
pub const PROMPT_WAIT_SECS: u64 = 120;

pub fn runtime_dir() -> PathBuf {
    let home = std::env::var_os("HOME").expect("HOME is not set");
    PathBuf::from(home).join("Library/Application Support/LDictMicSpike/run")
}

pub fn socket_path() -> PathBuf {
    runtime_dir().join("daemon.sock")
}

/// Running level of a capture. Samples are folded in and dropped.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Level {
    pub samples: u64,
    pub nonzero: u64,
    pub peak: f32,
    sum_squares: f64,
}

impl Level {
    pub fn add(&mut self, data: &[f32]) {
        for &s in data {
            self.samples += 1;
            self.nonzero += u64::from(s != 0.0);
            self.peak = self.peak.max(s.abs());
            self.sum_squares += f64::from(s) * f64::from(s);
        }
    }

    pub fn rms_dbfs(&self) -> f64 {
        if self.samples == 0 {
            return f64::NEG_INFINITY;
        }
        10.0 * (self.sum_squares / self.samples as f64).log10()
    }

    pub fn peak_dbfs(&self) -> f64 {
        20.0 * f64::from(self.peak).log10()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_and_no_data_are_minus_infinity() {
        let mut level = Level::default();
        assert_eq!(level.rms_dbfs(), f64::NEG_INFINITY);
        level.add(&[0.0; 480]);
        assert_eq!((level.samples, level.nonzero), (480, 0));
        assert_eq!(level.rms_dbfs(), f64::NEG_INFINITY);
        assert_eq!(level.peak_dbfs(), f64::NEG_INFINITY);
    }

    #[test]
    fn level_accumulates_across_blocks() {
        let mut level = Level::default();
        level.add(&[0.5, -0.5]);
        level.add(&[0.5, -0.5]);
        assert_eq!((level.samples, level.nonzero), (4, 4));
        assert!((level.rms_dbfs() + 6.0206).abs() < 1e-3);
        assert!((level.peak_dbfs() + 6.0206).abs() < 1e-3);
    }
}
