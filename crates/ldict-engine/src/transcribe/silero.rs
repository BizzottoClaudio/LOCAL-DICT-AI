use std::path::Path;
use std::{fs, io, process};

use transcribe_cpp::{Backend, Model, ModelOptions, VadSession, VadSessionOptions};

use super::{failed, silence};
use crate::{LoadError, Vad, VadError};

/// The model. Origin, licence and hash are in `assets/README.md`.
static GGUF: &[u8] = include_bytes!("../../assets/silero-vad-v6.2-F32.gguf");

pub(super) const FILE_NAME: &str = "silero-vad-v6.2-F32.gguf";

/// Silero VAD. Its model is part of the program.
#[derive(Debug)]
pub struct SileroVad {
    session: VadSession,
    frame_samples: u32,
}

impl SileroVad {
    /// Loads the detector, after writing its model to `directory`, because the
    /// library only reads files. A file that is already there is used if it is
    /// intact and replaced otherwise.
    ///
    /// # Errors
    ///
    /// [`LoadError::Failed`], also if the file cannot be written.
    pub fn install(directory: &Path) -> Result<Self, LoadError> {
        let path = directory.join(FILE_NAME);
        extract(&path).map_err(|error| failed(&path, error))?;
        Self::load(&path).map_err(|error| failed(&path, error))
    }

    fn load(path: &Path) -> transcribe_cpp::Result<Self> {
        silence();
        // A second of audio takes 2 ms, and more threads do not help.
        let model = Model::load_with(
            path,
            &ModelOptions {
                backend: Backend::Cpu,
                ..ModelOptions::default()
            },
        )?;
        Ok(Self {
            session: model.vad_session_with(&VadSessionOptions { n_threads: 1 })?,
            frame_samples: model.vad_info()?.frame_samples.unsigned_abs(),
        })
    }
}

/// Makes sure that the file has the right contents. It never exists with
/// partial ones.
fn extract(path: &Path) -> io::Result<()> {
    let intact = || fs::read(path).is_ok_and(|contents| contents == GGUF);
    if intact() {
        return Ok(());
    }
    if let Some(directory) = path.parent() {
        fs::create_dir_all(directory)?;
    }
    let temporary = path.with_extension(format!("{}.part", process::id()));
    let outcome = fs::write(&temporary, GGUF).and_then(|()| fs::rename(&temporary, path));
    if outcome.is_err() {
        let _ = fs::remove_file(&temporary);
        // Another daemon that is starting may have been faster, and Windows
        // does not replace a file in use.
        if intact() {
            return Ok(());
        }
    }
    outcome
}

impl Vad for SileroVad {
    fn frame_samples(&self) -> u32 {
        self.frame_samples
    }

    fn feed(&mut self, samples: &[f32]) -> Result<Vec<f32>, VadError> {
        self.session
            .stream_feed(samples)
            .map(|result| result.probs)
            .map_err(|error| VadError(error.to_string()))
    }

    fn reset(&mut self) {
        self.session.stream_reset();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A buzz with the harmonics and the rhythm of a voice, to have
    /// probabilities that change without having a recording.
    fn buzz(samples: usize) -> Vec<f32> {
        (0..samples)
            .map(|index| {
                let time = index as f32 / 16_000.0;
                let turn = std::f32::consts::TAU * time;
                let voice: f32 = (1..20)
                    .map(|n| (turn * 120.0 * n as f32).sin() / n as f32)
                    .sum();
                voice * 0.2 * (turn * 2.0).sin().max(0.0)
            })
            .collect()
    }

    #[test]
    fn probabilities_do_not_depend_on_the_blocks_nor_on_the_past() {
        let directory = tempfile::tempdir().unwrap();
        let mut vad = SileroVad::install(directory.path()).unwrap();
        assert_eq!(vad.frame_samples(), 512);

        let audio = buzz(32_000 + 100);
        let whole = vad.feed(&audio).unwrap();
        assert_eq!(whole.len(), audio.len() / 512);
        assert!(whole.iter().all(|p| (0.0..=1.0).contains(p)), "{whole:?}");
        assert!(whole.iter().any(|p| (p - whole[0]).abs() > 0.01));

        for block in [1_600, 333] {
            vad.reset();
            let blocks = audio.chunks(block);
            let split: Vec<f32> = blocks.flat_map(|b| vad.feed(b).unwrap()).collect();
            assert_eq!(split, whole, "blocks of {block}");
        }
    }

    #[test]
    fn silence_is_not_speech() {
        let directory = tempfile::tempdir().unwrap();
        let mut vad = SileroVad::install(directory.path()).unwrap();
        let probabilities = vad.feed(&[0.0; 32_000]).unwrap();
        assert!(probabilities.iter().all(|p| *p < 0.5), "{probabilities:?}");
    }

    #[test]
    fn invalid_audio_is_an_error_and_a_reset_recovers() {
        let directory = tempfile::tempdir().unwrap();
        let mut vad = SileroVad::install(directory.path()).unwrap();
        vad.feed(&[f32::NAN; 512]).unwrap_err();
        vad.reset();
        assert_eq!(vad.feed(&[0.0; 512]).unwrap().len(), 1);
    }

    #[test]
    fn damaged_file_is_replaced_and_an_intact_one_is_kept() {
        let directory = tempfile::tempdir().unwrap();
        // Created if missing.
        let directory = directory.path().join("models");
        let path = directory.join(FILE_NAME);
        extract(&path).unwrap();
        assert!(fs::read(&path).unwrap() == GGUF);

        fs::write(&path, &GGUF[..GGUF.len() / 2]).unwrap();
        extract(&path).unwrap();
        assert!(fs::read(&path).unwrap() == GGUF);

        let modified = || fs::metadata(&path).unwrap().modified().unwrap();
        let before = modified();
        extract(&path).unwrap();
        assert_eq!(modified(), before);
        // No temporary files are left.
        assert_eq!(fs::read_dir(&directory).unwrap().count(), 1);
    }

    #[test]
    fn unwritable_directory_is_an_error_that_names_the_file() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("file");
        fs::write(&file, "").unwrap();
        let error = SileroVad::install(&file).unwrap_err();
        assert!(error.to_string().contains(FILE_NAME), "{error}");
    }
}
