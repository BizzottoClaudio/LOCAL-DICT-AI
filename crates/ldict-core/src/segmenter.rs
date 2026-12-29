//! Splits a session into segments from the speech probabilities of the VAD.
//!
//! The segmenter never sees audio. It works on frame probabilities and
//! answers with sample positions, counted from the first captured sample; the
//! daemon keeps the samples and cuts them.

use std::ops::Range;

use ldict_proto::{CloseReason, SAMPLE_RATE_HZ};

/// Shortest accepted [`SegmenterConfig::silence_ms`].
pub const MIN_SILENCE_MS: u32 = 400;

/// Parameters of the segmentation. Durations are rounded up to whole frames,
/// except the caps (`max_segment_ms` and `cut_window_ms`), which are rounded
/// down.
#[derive(Debug, Clone, PartialEq)]
pub struct SegmenterConfig {
    /// Samples covered by one probability: the frame size of the VAD.
    pub frame_samples: u32,
    /// A frame is speech if its probability is at least this. In
    /// `0.0..=1.0`, zero excluded.
    pub speech_threshold: f32,
    /// Silence that closes a segment. At least [`MIN_SILENCE_MS`].
    pub silence_ms: u32,
    /// Audio kept before the first speech frame of a segment.
    pub pre_roll_ms: u32,
    /// Cap on the length of a segment, pre-roll and closing silence included.
    pub max_segment_ms: u32,
    /// How far back from the cap a forced cut may be placed.
    pub cut_window_ms: u32,
}

impl SegmenterConfig {
    /// The defaults, for a VAD with the given frame size.
    ///
    /// `silence_ms` and `speech_threshold` are provisional until spike 3.
    pub fn new(frame_samples: u32) -> Self {
        Self {
            frame_samples,
            speech_threshold: 0.5,
            silence_ms: 600,
            pre_roll_ms: 300,
            max_segment_ms: 30_000,
            cut_window_ms: 5_000,
        }
    }
}

/// Unusable [`SegmenterConfig`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid segmentation parameters: {0}")]
pub struct InvalidConfig(pub String);

/// What the segmenter found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SegmenterEvent {
    /// A segment was opened by its first speech frame. Always followed by the
    /// `Closed` of the same segment, before any other `Opened`. Speech that
    /// continues after a forced cut opens a new segment, with its own
    /// `Opened`.
    Opened,
    /// A segment is complete.
    Closed(Segment),
}

/// A complete segment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    /// Samples to transcribe, pre-roll included.
    pub samples: Range<u64>,
    /// Why it was closed.
    pub close_reason: CloseReason,
    /// Silence before its first speech frame, counted from the end of the
    /// last speech frame of the previous segment, or from sample 0. Zero
    /// after a forced cut inside speech.
    pub gap_ms: u64,
    /// Sample at which its speech ends: the end of its last speech frame, or
    /// the cut if there is already speech after it.
    pub speech_end: u64,
}

/// Incremental segmenter for one session.
///
/// Guarantees, for any sequence of probabilities:
///
/// - segments are ordered, disjoint and within the cap;
/// - every speech frame is in exactly one segment;
/// - the events do not depend on how the probabilities are split into calls.
///
/// A probability that is not a number counts as `0.0`.
#[derive(Debug, Clone)]
pub struct Segmenter {
    frame_samples: u64,
    speech_threshold: f32,
    // From here on everything is measured in frames.
    silence: u64,
    pre_roll: u64,
    max_segment: u64,
    cut_window: usize,
    /// Next frame to arrive.
    next: u64,
    /// End of the last closed segment: later ones cannot start before it.
    closed_until: u64,
    /// End of the last speech frame.
    speech_end: u64,
    open: Option<OpenSegment>,
}

/// The segment in progress, in frames.
#[derive(Debug, Clone)]
struct OpenSegment {
    start: u64,
    gap: u64,
    first_speech: u64,
    /// From `first_speech` on.
    probabilities: Vec<f32>,
}

impl Segmenter {
    /// A segmenter at sample 0.
    ///
    /// # Errors
    ///
    /// [`InvalidConfig`] if a value is zero or out of range, `silence_ms` is
    /// below [`MIN_SILENCE_MS`], `cut_window_ms` exceeds `max_segment_ms` or
    /// is shorter than a frame, or pre-roll and silence do not leave room in
    /// the cap for a frame of speech.
    pub fn new(config: SegmenterConfig) -> Result<Self, InvalidConfig> {
        let SegmenterConfig {
            frame_samples,
            speech_threshold,
            silence_ms,
            pre_roll_ms,
            max_segment_ms,
            cut_window_ms,
        } = config;
        let require = |valid: bool, message: &str| {
            valid
                .then_some(())
                .ok_or_else(|| InvalidConfig(message.to_owned()))
        };

        require(frame_samples > 0, "frame_samples is zero")?;
        require(
            speech_threshold > 0.0 && speech_threshold <= 1.0,
            "speech_threshold is not between 0 and 1",
        )?;
        require(silence_ms >= MIN_SILENCE_MS, "silence_ms is too short")?;
        require(pre_roll_ms > 0, "pre_roll_ms is zero")?;
        require(
            cut_window_ms <= max_segment_ms,
            "cut_window_ms exceeds max_segment_ms",
        )?;

        let samples = |ms: u32| u64::from(ms) * u64::from(SAMPLE_RATE_HZ) / 1000;
        let frame_samples = u64::from(frame_samples);
        let silence = samples(silence_ms).div_ceil(frame_samples);
        let pre_roll = samples(pre_roll_ms).div_ceil(frame_samples);
        let max_segment = samples(max_segment_ms) / frame_samples;
        let cut_window = (samples(cut_window_ms) / frame_samples) as usize;
        require(cut_window > 0, "cut_window_ms is shorter than a frame")?;
        require(
            pre_roll + silence < max_segment,
            "pre_roll_ms and silence_ms do not fit in max_segment_ms",
        )?;

        Ok(Self {
            frame_samples,
            speech_threshold,
            silence,
            pre_roll,
            max_segment,
            cut_window,
            next: 0,
            closed_until: 0,
            speech_end: 0,
            open: None,
        })
    }

    /// Consumes the probabilities of the next frames.
    ///
    /// A segment closes with [`CloseReason::Silence`] after `silence_ms`
    /// without speech. At the cap it closes with [`CloseReason::Forced`], cut
    /// at the start of the frame with the lowest probability in the last
    /// `cut_window_ms`, the most recent one if tied; the cut always comes
    /// after the first speech frame of the segment. If there is speech after
    /// the cut, the next segment starts exactly at the cut; otherwise it opens
    /// later, as usual, and its pre-roll never reaches back over the cut.
    pub fn push(&mut self, probabilities: &[f32]) -> Vec<SegmenterEvent> {
        let mut events = Vec::new();
        for &probability in probabilities {
            self.push_frame(probability, &mut events);
        }
        events
    }

    fn push_frame(&mut self, probability: f32, events: &mut Vec<SegmenterEvent>) {
        let probability = if probability.is_nan() {
            0.0
        } else {
            probability
        };
        let frame = self.next;
        let is_speech = self.is_speech(probability);

        if is_speech && self.open.is_none() {
            self.open = Some(OpenSegment {
                start: self.earliest_start(),
                gap: frame - self.speech_end,
                first_speech: frame,
                probabilities: Vec::new(),
            });
            events.push(SegmenterEvent::Opened);
        }
        self.next = frame + 1;
        if is_speech {
            self.speech_end = self.next;
        }

        let Some(mut open) = self.open.take() else {
            return;
        };
        open.probabilities.push(probability);
        if self.next - self.speech_end == self.silence {
            events.push(self.close(&open, self.next, CloseReason::Silence));
        } else if self.next - open.start == self.max_segment {
            self.cut(&open, events);
        } else {
            self.open = Some(open);
        }
    }

    /// Closes a segment that reached the cap and, if speech has already
    /// followed the cut, opens the next one.
    fn cut(&mut self, open: &OpenSegment, events: &mut Vec<SegmenterEvent>) {
        let probabilities = &open.probabilities;
        // Offsets are from the first speech frame. That frame is never a
        // candidate, so it stays in this segment. The last one always is:
        // pre-roll and silence fit in the cap, so there is more after it.
        let mut cut = probabilities.len() - 1;
        let earliest = probabilities.len().saturating_sub(self.cut_window).max(1);
        for candidate in (earliest..cut).rev() {
            if probabilities[candidate] < probabilities[cut] {
                cut = candidate;
            }
        }

        let (before, after) = probabilities.split_at(cut);
        let start = open.first_speech + cut as u64;
        events.push(self.close(open, start, CloseReason::Forced));

        let is_speech = |probability: &f32| self.is_speech(*probability);
        if let Some(lead) = after.iter().position(is_speech) {
            let trail = before.iter().rev().position(is_speech).unwrap_or_default();
            self.open = Some(OpenSegment {
                start,
                gap: (trail + lead) as u64,
                first_speech: start + lead as u64,
                probabilities: after[lead..].to_vec(),
            });
            events.push(SegmenterEvent::Opened);
        }
    }

    fn close(&mut self, open: &OpenSegment, end: u64, close_reason: CloseReason) -> SegmenterEvent {
        self.closed_until = end;
        SegmenterEvent::Closed(self.segment(open, end, close_reason))
    }

    fn segment(&self, open: &OpenSegment, end: u64, close_reason: CloseReason) -> Segment {
        Segment {
            samples: open.start * self.frame_samples..end * self.frame_samples,
            close_reason,
            gap_ms: open.gap * self.frame_samples * 1000 / u64::from(SAMPLE_RATE_HZ),
            speech_end: self.speech_end.min(end) * self.frame_samples,
        }
    }

    fn is_speech(&self, probability: f32) -> bool {
        probability >= self.speech_threshold
    }

    /// Where a segment opened by the next frame would start.
    fn earliest_start(&self) -> u64 {
        self.next
            .saturating_sub(self.pre_roll)
            .max(self.closed_until)
    }

    /// Declares the end of the audio and closes the open segment, if any,
    /// with [`CloseReason::Forced`].
    pub fn finish(self) -> Option<Segment> {
        self.open
            .as_ref()
            .map(|open| self.segment(open, self.next, CloseReason::Forced))
    }

    /// The first sample that a future segment may still include. The daemon
    /// can free the audio before it, once the segments already returned have
    /// been copied out.
    pub fn retained_from(&self) -> u64 {
        self.frame_samples
            * self
                .open
                .as_ref()
                .map_or_else(|| self.earliest_start(), |open| open.start)
    }
}

#[cfg(test)]
mod tests {
    use CloseReason::{Forced, Silence};
    use proptest::prelude::*;

    use super::*;

    /// Samples in 100 ms, the frame of most tests.
    const FRAME: u32 = 1_600;

    /// With frames of 100 ms: silence 4, pre-roll 2, cap 12, cut window 5.
    fn config() -> SegmenterConfig {
        SegmenterConfig {
            silence_ms: 400,
            pre_roll_ms: 200,
            max_segment_ms: 1_200,
            cut_window_ms: 500,
            ..SegmenterConfig::new(FRAME)
        }
    }

    /// One frame per character: a digit is its probability in tenths, `N` is
    /// not a number.
    fn frames(script: &str) -> Vec<f32> {
        script
            .chars()
            .map(|c| {
                c.to_digit(10)
                    .map_or(f32::NAN, |tenths| tenths as f32 / 10.0)
            })
            .collect()
    }

    /// The segments of a script, end of the audio included, as
    /// `(first frame, end, close reason, gap in ms)`.
    fn segments(config: SegmenterConfig, script: &str) -> Vec<(u64, u64, CloseReason, u64)> {
        let mut segmenter = Segmenter::new(config).unwrap();
        let events = segmenter.push(&frames(script));
        let closed = events.into_iter().filter_map(|event| match event {
            SegmenterEvent::Opened => None,
            SegmenterEvent::Closed(segment) => Some(segment),
        });
        closed
            .chain(segmenter.finish())
            .map(
                |Segment {
                     samples,
                     close_reason,
                     gap_ms,
                     ..
                 }| {
                    let frame = u64::from(FRAME);
                    (
                        samples.start / frame,
                        samples.end / frame,
                        close_reason,
                        gap_ms,
                    )
                },
            )
            .collect()
    }

    fn assert_segments(script: &str, expected: &[(u64, u64, CloseReason, u64)]) {
        assert_eq!(segments(config(), script), expected, "{script}");
    }

    #[test]
    fn silence_produces_nothing() {
        assert_segments("", &[]);
        assert_segments("000000000000000000000000000000", &[]);
        assert_segments("444444444444444444444444444444", &[]);
    }

    #[test]
    fn pause_closes_a_segment_with_pre_roll_and_closing_silence() {
        assert_segments("0000099900000", &[(3, 12, Silence, 500)]);
        // The threshold itself is speech; one frame of silence less is not a
        // pause.
        assert_segments("0000050005000", &[(3, 13, Forced, 500)]);
    }

    #[test]
    fn pre_roll_does_not_reach_before_the_audio_nor_into_the_previous_segment() {
        assert_segments("0900009000", &[(0, 6, Silence, 100), (6, 10, Forced, 400)]);
        assert_segments("900009000", &[(0, 5, Silence, 0), (5, 9, Forced, 400)]);
        assert_segments("90000090000", &[(0, 5, Silence, 0), (5, 11, Silence, 500)]);
        assert_segments(
            "9000000090000",
            &[(0, 5, Silence, 0), (6, 13, Silence, 700)],
        );
    }

    #[test]
    fn end_of_the_audio_closes_the_open_segment() {
        assert_segments("0000990", &[(2, 7, Forced, 400)]);
        assert_segments("9", &[(0, 1, Forced, 0)]);
    }

    #[test]
    fn forced_cut_picks_latest_vad_minimum_in_last_5s() {
        // The window is frames 7..12: the lower frame 6 is outside of it.
        assert_segments("999999567979", &[(0, 7, Forced, 0), (7, 12, Forced, 0)]);
        assert_segments("999999997979", &[(0, 10, Forced, 0), (10, 12, Forced, 0)]);
        assert_segments("999999999999", &[(0, 11, Forced, 0), (11, 12, Forced, 0)]);

        // With the defaults and 100 ms frames: cap 300, window from 250.
        let mut script = ["9"; 300];
        script[249] = "5";
        script[250] = "6";
        script[270] = "6";
        script[280] = "7";
        assert_eq!(
            segments(SegmenterConfig::new(FRAME), &script.concat()),
            [(0, 270, Forced, 0), (270, 300, Forced, 0)],
        );
        script[250] = "5";
        assert_eq!(
            segments(SegmenterConfig::new(FRAME), &script.concat())[0],
            (0, 250, Forced, 0),
        );
    }

    #[test]
    fn forced_cut_has_no_overlap() {
        // Three cuts in uninterrupted speech.
        assert_segments(
            &"9".repeat(35),
            &[
                (0, 11, Forced, 0),
                (11, 22, Forced, 0),
                (22, 33, Forced, 0),
                (33, 35, Forced, 0),
            ],
        );
    }

    #[test]
    fn segment_after_a_cut_includes_the_silence_before_its_speech() {
        // The cut is at frame 8, the speech resumes at 11: more than the
        // pre-roll, but no audio is skipped.
        assert_segments("999999990129", &[(0, 8, Forced, 0), (8, 12, Forced, 300)]);
        // It is cut in turn at the right place.
        assert_segments(
            "99999999012999999999",
            &[(0, 8, Forced, 0), (8, 19, Forced, 300), (19, 20, Forced, 0)],
        );
    }

    #[test]
    fn cut_in_a_silent_tail_does_not_open_a_segment() {
        assert_segments("999999999000", &[(0, 11, Forced, 0)]);
        assert_segments("9999999990000000", &[(0, 11, Forced, 0)]);
        // Speech resumes after the cap. The pre-roll stops at the cut at 11,
        // or is shorter if the speech comes later.
        assert_segments(
            "9999999990009",
            &[(0, 11, Forced, 0), (11, 13, Forced, 300)],
        );
        assert_segments(
            "99999999900009",
            &[(0, 11, Forced, 0), (11, 14, Forced, 400)],
        );
        assert_segments(
            "999999999000009",
            &[(0, 11, Forced, 0), (12, 15, Forced, 500)],
        );
    }

    #[test]
    fn pause_that_ends_at_the_cap_is_a_pause() {
        assert_segments("999999990000", &[(0, 12, Silence, 0)]);
    }

    #[test]
    fn cut_never_precedes_the_first_speech() {
        let config = SegmenterConfig {
            cut_window_ms: 1_200,
            ..config()
        };
        assert_eq!(
            segments(config.clone(), "009999999999"),
            [(0, 11, Forced, 200), (11, 12, Forced, 0)],
        );
        assert_eq!(
            segments(config, "005999999999"),
            [(0, 11, Forced, 200), (11, 12, Forced, 0)],
        );
    }

    #[test]
    fn probability_that_is_not_a_number_is_silence() {
        assert_segments("NN9NNNN", &[(0, 7, Silence, 200)]);
        // It counts as 0.0 for the cut too, without hiding other minimums.
        assert_segments("99999999N991", &[(0, 8, Forced, 0), (8, 12, Forced, 100)]);
        assert_segments("99999999N909", &[(0, 10, Forced, 0), (10, 12, Forced, 100)]);
    }

    #[test]
    fn opened_and_closed_alternate() {
        let mut segmenter = Segmenter::new(config()).unwrap();
        let closed = |range: Range<u64>, close_reason, speech_end| {
            SegmenterEvent::Closed(Segment {
                samples: range.start * u64::from(FRAME)..range.end * u64::from(FRAME),
                close_reason,
                gap_ms: 0,
                speech_end: speech_end * u64::from(FRAME),
            })
        };
        assert_eq!(segmenter.push(&frames("9")), [SegmenterEvent::Opened]);
        assert_eq!(segmenter.push(&frames("9999999999")), []);
        assert_eq!(
            segmenter.push(&frames("9")),
            [closed(0..11, Forced, 11), SegmenterEvent::Opened],
        );
        assert_eq!(
            segmenter.push(&frames("0000")),
            [closed(11..16, Silence, 12)]
        );
        assert_eq!(segmenter.finish(), None);
    }

    #[test]
    fn retained_audio_covers_the_pre_roll_or_the_open_segment() {
        let mut segmenter = Segmenter::new(config()).unwrap();
        let mut retained = |script: &str| {
            segmenter.push(&frames(script));
            segmenter.retained_from() / u64::from(FRAME)
        };
        assert_eq!(retained(""), 0);
        assert_eq!(retained("00"), 0);
        assert_eq!(retained("000"), 3);
        assert_eq!(retained("9"), 3);
        assert_eq!(retained("9000"), 3);
        // Closed at 11, and nothing before it is needed again.
        assert_eq!(retained("0"), 11);
        assert_eq!(retained("0"), 11);
        assert_eq!(retained("00"), 12);
    }

    #[test]
    fn durations_round_up_to_frames_and_caps_round_down() {
        // Frames of 512 samples, 32 ms: silence 600 -> 19, pre-roll 300 -> 10,
        // cap 30000 -> 937, window 5000 -> 156.
        let mut segmenter = Segmenter::new(SegmenterConfig::new(512)).unwrap();
        let mut script = vec![0.0; 20];
        script.push(0.9);
        script.extend([0.0; 18]);
        assert_eq!(segmenter.push(&script), [SegmenterEvent::Opened]);
        let closed = SegmenterEvent::Closed(Segment {
            samples: 10 * 512..40 * 512,
            close_reason: Silence,
            gap_ms: 640,
            speech_end: 21 * 512,
        });
        assert_eq!(segmenter.push(&[0.0]), [closed]);

        let cut_at = |lowest: usize| {
            let mut segmenter = Segmenter::new(SegmenterConfig::new(512)).unwrap();
            let mut script = vec![0.9; 937];
            script[lowest] = 0.6;
            assert_eq!(segmenter.push(&script[..936]), [SegmenterEvent::Opened]);
            match &segmenter.push(&script[936..])[0] {
                SegmenterEvent::Closed(segment) => segment.samples.end / 512,
                SegmenterEvent::Opened => panic!("opened twice"),
            }
        };
        assert_eq!(cut_at(937 - 156), 937 - 156);
        assert_eq!(cut_at(937 - 157), 936);
    }

    #[test]
    fn gap_is_in_milliseconds_of_audio() {
        let mut segmenter = Segmenter::new(SegmenterConfig::new(100)).unwrap();
        // 7 frames of 6.25 ms.
        segmenter.push(&[0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0]);
        assert_eq!(segmenter.finish().unwrap().gap_ms, 43);
    }

    #[test]
    fn defaults_are_valid_and_limits_are_checked() {
        type Change = fn(&mut SegmenterConfig);
        let check = |change: Change| {
            let mut config = config();
            change(&mut config);
            Segmenter::new(config).map(|_| ())
        };

        assert!(Segmenter::new(SegmenterConfig::new(512)).is_ok());
        let valid: [Change; 6] = [
            |_| {},
            |c| c.speech_threshold = 1.0,
            |c| c.speech_threshold = f32::MIN_POSITIVE,
            |c| c.cut_window_ms = c.max_segment_ms,
            |c| c.cut_window_ms = 100,
            |c| c.max_segment_ms = 700,
        ];
        for (index, change) in valid.into_iter().enumerate() {
            assert_eq!(check(change), Ok(()), "valid {index}");
        }

        let invalid: [(Change, &str); 12] = [
            (|c| c.frame_samples = 0, "frame_samples"),
            (|c| c.speech_threshold = 0.0, "speech_threshold"),
            (|c| c.speech_threshold = 1.1, "speech_threshold"),
            (|c| c.speech_threshold = f32::NAN, "speech_threshold"),
            (|c| c.silence_ms = MIN_SILENCE_MS - 1, "silence_ms"),
            (|c| c.pre_roll_ms = 0, "pre_roll_ms"),
            (|c| c.cut_window_ms = c.max_segment_ms + 1, "cut_window_ms"),
            (|c| c.cut_window_ms = 0, "cut_window_ms"),
            (|c| c.cut_window_ms = 99, "cut_window_ms"),
            // Room for pre-roll and silence, but not for speech.
            (|c| c.max_segment_ms = 699, "pre_roll_ms and silence_ms"),
            (|c| c.max_segment_ms = 0, "cut_window_ms"),
            (|c| c.silence_ms = u32::MAX, "pre_roll_ms and silence_ms"),
        ];
        for (index, (change, message)) in invalid.into_iter().enumerate() {
            let InvalidConfig(actual) = check(change).unwrap_err();
            assert!(actual.starts_with(message), "invalid {index}: {actual}");
        }
    }

    /// A configuration in frames of 100 ms.
    fn any_config() -> impl Strategy<Value = SegmenterConfig> {
        (4..8_u32, 1..5_u32, 1..15_u32, 1..=100_u32).prop_map(
            |(silence, pre_roll, room, window)| {
                let max_segment = silence + pre_roll + room;
                SegmenterConfig {
                    silence_ms: silence * 100,
                    pre_roll_ms: pre_roll * 100,
                    max_segment_ms: max_segment * 100,
                    cut_window_ms: (window * max_segment).div_ceil(100) * 100,
                    ..SegmenterConfig::new(FRAME)
                }
            },
        )
    }

    /// Runs of speech and silence, with a few close values to provoke ties.
    fn any_probabilities() -> impl Strategy<Value = Vec<f32>> {
        let speech = prop::sample::select(vec![0.5_f32, 0.7, 0.9, 1.0]);
        let silence = prop::sample::select(vec![0.0_f32, 0.2, 0.4, f32::NAN]);
        let run = prop_oneof![
            prop::collection::vec(speech, 1..25),
            prop::collection::vec(silence, 1..12),
        ];
        prop::collection::vec(run, 0..12).prop_map(|runs| runs.concat())
    }

    proptest! {
        #[test]
        fn segments_follow_the_documented_rules(
            config in any_config(),
            probabilities in any_probabilities(),
        ) {
            let ms_to_frames = |ms: u32| (ms / 100) as usize;
            let silence = ms_to_frames(config.silence_ms);
            let pre_roll = ms_to_frames(config.pre_roll_ms);
            let cap = ms_to_frames(config.max_segment_ms);
            let window = ms_to_frames(config.cut_window_ms);
            let value = |frame: usize| {
                let probability = probabilities[frame];
                if probability.is_nan() { 0.0 } else { probability }
            };
            let speech: Vec<bool> = (0..probabilities.len()).map(|f| value(f) >= 0.5).collect();

            let script_end = probabilities.len();
            let mut segmenter = Segmenter::new(config).unwrap();
            let mut events = segmenter.push(&probabilities);
            events.extend(segmenter.finish().map(SegmenterEvent::Closed));

            let mut covered = vec![0; script_end];
            let mut previous_end = 0;
            let mut previous_forced = false;
            for pair in events.chunks(2) {
                let [SegmenterEvent::Opened, SegmenterEvent::Closed(segment)] = pair else {
                    panic!("{events:?}");
                };
                let frame = u64::from(FRAME);
                prop_assert_eq!(segment.samples.start % frame, 0);
                prop_assert_eq!(segment.samples.end % frame, 0);
                let start = (segment.samples.start / frame) as usize;
                let end = (segment.samples.end / frame) as usize;

                // Ordered, disjoint, within the cap, and never without speech.
                prop_assert!(previous_end <= start && start < end && end <= start + cap);
                covered[start..end].iter_mut().for_each(|count| *count += 1);
                let first = (start..end).find(|f| speech[*f]).expect("speech");
                let last = (start..end).rfind(|f| speech[*f]).expect("speech");

                // The pre-roll, or exactly from a forced cut.
                let usual_start = first.saturating_sub(pre_roll).max(previous_end);
                prop_assert!(
                    start == usual_start || (previous_forced && start == previous_end),
                    "{} instead of {}", start, usual_start
                );

                let speech_end = speech[..first].iter().rposition(|s| *s).map_or(0, |f| f + 1);
                prop_assert_eq!(segment.gap_ms, (first - speech_end) as u64 * 100);

                let goes_on = segment.close_reason == Forced
                    && speech[end..script_end.min(start + cap)].contains(&true);
                let speech_end = if goes_on { end } else { last + 1 };
                prop_assert_eq!(segment.speech_end, speech_end as u64 * frame);

                let longest_pause = speech[first..end]
                    .split(|s| *s)
                    .map(<[bool]>::len)
                    .max()
                    .unwrap();
                match segment.close_reason {
                    Silence => {
                        prop_assert_eq!(end - last - 1, silence);
                        prop_assert_eq!(longest_pause, silence);
                    }
                    Forced => {
                        prop_assert!(longest_pause < silence);
                        // Either the end of the audio, or the best cut.
                        if end < script_end || end == start + cap {
                            let limit = start + cap;
                            let candidates = (limit - window).max(first + 1)..limit;
                            let best = candidates
                                .rev()
                                .min_by(|a, b| value(*a).total_cmp(&value(*b)));
                            prop_assert_eq!(Some(end), best);
                        }
                    }
                }
                previous_end = end;
                previous_forced = segment.close_reason == Forced;
            }
            for (frame, count) in covered.into_iter().enumerate() {
                prop_assert!(count <= 1);
                prop_assert!(count == 1 || !speech[frame], "speech lost at {}", frame);
            }
        }

        #[test]
        fn events_do_not_depend_on_the_chunks(
            config in any_config(),
            probabilities in any_probabilities(),
            lengths in prop::collection::vec(0..20_usize, 1..20),
        ) {
            let mut whole = Segmenter::new(config.clone()).unwrap();
            let expected = whole.push(&probabilities);

            let mut chunked = Segmenter::new(config).unwrap();
            let mut events = Vec::new();
            let mut rest = probabilities.as_slice();
            for length in lengths {
                let (chunk, others) = rest.split_at(length.min(rest.len()));
                events.extend(chunked.push(chunk));
                rest = others;
            }
            events.extend(chunked.push(rest));

            prop_assert_eq!(events, expected);
            prop_assert_eq!(chunked.retained_from(), whole.retained_from());
            prop_assert_eq!(chunked.finish(), whole.finish());
        }

        /// The daemon frees the audio before `retained_from` at every call.
        #[test]
        fn freed_audio_is_never_needed_again(
            config in any_config(),
            probabilities in any_probabilities(),
        ) {
            let mut segmenter = Segmenter::new(config).unwrap();
            let mut retained = 0;
            for probability in probabilities {
                for event in segmenter.push(&[probability]) {
                    if let SegmenterEvent::Closed(segment) = event {
                        prop_assert!(segment.samples.start >= retained);
                    }
                }
                prop_assert!(segmenter.retained_from() >= retained);
                retained = segmenter.retained_from();
            }
            if let Some(segment) = segmenter.finish() {
                prop_assert_eq!(segment.samples.start, retained);
            }
        }
    }
}
