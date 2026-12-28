//! The decisions of the daemon, as pure code: no I/O, no threads, no clock.
//!
//! | Module | Decides |
//! |---|---|
//! | [`normalize`] | When two pieces of text count as equal |
//! | [`matcher`] | Whether a segment ends with a stop keyword |
//! | [`segmenter`] | Where the audio is cut into segments |
//! | [`session`] | What happens next, given what just happened |
//!
//! The modules do not call each other, except for `matcher`, which uses
//! `normalize`. The daemon connects them:
//!
//! ```text
//! samples -> Vad -> Segmenter -> Machine -> Engine -> StopMatcher -> Machine
//!                   (where)      (whether)  (text)    (keyword?)     (what next)
//! ```

pub mod matcher;
pub mod normalize;
pub mod segmenter;
pub mod session;
