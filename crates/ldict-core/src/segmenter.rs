//! Splits a session into segments from the speech probabilities of the VAD.
//!
//! The segmenter never sees audio. It works on frame probabilities and
//! answers with sample positions, counted from the first captured sample; the
//! daemon keeps the samples and cuts them.

#![expect(
    unused_variables,
    dead_code,
    reason = "stub: remove when implementing the segmenter"
)]

use std::ops::Range;

use ldict_proto::CloseReason;

/// Shortest accepted [`SegmenterConfig::silence_ms`].
pub const MIN_SILENCE_MS: u32 = 400;

/// Parameters of the segmentation. Durations are rounded up to whole frames,
/// except the caps, which are rounded down.
#[derive(Debug, Clone, PartialEq)]
pub struct SegmenterConfig {
    /// Samples covered by one probability: the frame size of the VAD.
    pub frame_samples: u32,
    /// A frame is speech if its probability is at least this.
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
}

/// Incremental segmenter for one session.
///
/// Guarantees, for any sequence of probabilities:
///
/// - segments are ordered, disjoint and within the cap;
/// - every speech frame is in exactly one segment;
/// - the events do not depend on how the probabilities are split into calls.
#[derive(Debug, Clone)]
pub struct Segmenter {
    config: SegmenterConfig,
}

impl Segmenter {
    /// A segmenter at sample 0.
    ///
    /// # Errors
    ///
    /// [`InvalidConfig`] if a value is zero or out of range, `silence_ms` is
    /// below [`MIN_SILENCE_MS`], `cut_window_ms` exceeds `max_segment_ms`, or
    /// pre-roll and silence do not fit in the cap.
    pub fn new(config: SegmenterConfig) -> Result<Self, InvalidConfig> {
        todo!("segmenter")
    }

    /// Consumes the probabilities of the next frames.
    ///
    /// A segment closes with [`CloseReason::Silence`] after `silence_ms`
    /// without speech. At the cap it closes with [`CloseReason::Forced`], cut
    /// at the start of the frame with the lowest probability in the last
    /// `cut_window_ms`, the most recent one if tied. If there is speech after
    /// the cut, the next segment starts exactly at the cut; otherwise it opens
    /// later, as usual, and its pre-roll never reaches back over the cut.
    pub fn push(&mut self, probabilities: &[f32]) -> Vec<SegmenterEvent> {
        todo!("segmenter")
    }

    /// Declares the end of the audio and closes the open segment, if any,
    /// with [`CloseReason::Forced`].
    pub fn finish(self) -> Option<Segment> {
        todo!("segmenter")
    }

    /// The first sample that a future segment may still include. The daemon
    /// can free the audio before it, once the segments already returned have
    /// been copied out.
    pub fn retained_from(&self) -> u64 {
        todo!("segmenter")
    }
}
