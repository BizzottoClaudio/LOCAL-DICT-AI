use crate::{Vad, VadError};

/// A detector that ignores the audio and recites probabilities, one per
/// frame. When they run out it hears silence.
#[derive(Debug, Clone)]
pub struct ScriptedVad {
    frame_samples: u32,
    probabilities: Vec<f32>,
    /// Samples received since the start of the stream.
    received: u64,
}

impl ScriptedVad {
    /// Runs of equal frames: `[(1.0, 30), (0.0, 20)]` is 30 frames of speech
    /// followed by 20 of silence. Every [`reset`](Vad::reset) starts over.
    ///
    /// # Panics
    ///
    /// If `frame_samples` is zero.
    pub fn new(frame_samples: u32, runs: &[(f32, usize)]) -> Self {
        assert!(frame_samples > 0, "a frame needs samples");
        Self {
            frame_samples,
            probabilities: runs
                .iter()
                .flat_map(|&(probability, frames)| std::iter::repeat_n(probability, frames))
                .collect(),
            received: 0,
        }
    }

    fn completed_frames(&self) -> u64 {
        self.received / u64::from(self.frame_samples)
    }
}

impl Vad for ScriptedVad {
    fn frame_samples(&self) -> u32 {
        self.frame_samples
    }

    fn feed(&mut self, samples: &[f32]) -> Result<Vec<f32>, VadError> {
        let first = self.completed_frames();
        self.received += samples.len() as u64;
        Ok((first..self.completed_frames())
            .map(|frame| {
                usize::try_from(frame)
                    .ok()
                    .and_then(|frame| self.probabilities.get(frame))
                    .copied()
                    .unwrap_or(0.0)
            })
            .collect())
    }

    fn reset(&mut self) {
        self.received = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn result_does_not_depend_on_the_split() {
        let script = [(0.9, 2), (0.1, 1), (0.7, 1)];
        let audio = [0.0; 23];
        let expected = [0.9, 0.9, 0.1, 0.7, 0.0];
        for chunk in 1..=audio.len() {
            let mut vad = ScriptedVad::new(4, &script);
            let probabilities: Vec<f32> = audio
                .chunks(chunk)
                .flat_map(|chunk| vad.feed(chunk).unwrap())
                .collect();
            assert_eq!(probabilities, expected, "chunks of {chunk}");
        }
    }

    #[test]
    fn reset_starts_over() {
        let mut vad = ScriptedVad::new(4, &[(0.9, 1)]);
        assert_eq!(vad.feed(&[0.0; 6]).unwrap(), [0.9]);
        vad.reset();
        assert_eq!(vad.feed(&[0.0; 3]).unwrap(), [0.0; 0]);
        assert_eq!(vad.feed(&[0.0; 1]).unwrap(), [0.9]);
    }
}
