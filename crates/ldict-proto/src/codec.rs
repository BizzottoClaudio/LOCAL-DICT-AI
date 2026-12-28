//! JSON lines framing of [`Request`](crate::Request) and
//! [`Reply`](crate::Reply).
//!
//! A message is one line of UTF-8 JSON ending in `\n`:
//!
//! ```json
//! {"v":1,"body":{"command":"status"}}
//! ```
//!
//! `v` is the [`PROTOCOL_VERSION`](crate::PROTOCOL_VERSION) of the sender. It
//! keeps this name and place in every version, and it is checked before
//! `body` is interpreted, so that two mismatched peers always recognize the
//! mismatch instead of reporting garbage.
//!
//! Pure code: the callers move the bytes.

#![expect(unused_variables, reason = "stub: remove when implementing the codec")]

use std::marker::PhantomData;

use serde::Serialize;
use serde::de::DeserializeOwned;

/// Longest accepted line, terminator excluded. Far above any real message.
pub const MAX_LINE_BYTES: usize = 1024 * 1024;

/// Encodes a message as one line, terminator and version included.
pub fn encode<T: Serialize>(message: &T) -> Vec<u8> {
    todo!("codec")
}

/// Why a line is not a message.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DecodeError {
    /// The peer speaks another version.
    #[error("the peer speaks protocol version {peer}")]
    VersionMismatch {
        /// Version of the peer.
        peer: u32,
    },
    /// Not UTF-8, not JSON, or not the expected message. The description is
    /// loggable: it must not quote the content, which may be dictated text.
    #[error("malformed message: {0}")]
    Malformed(String),
    /// Longer than [`MAX_LINE_BYTES`].
    #[error("message too long")]
    TooLong,
    /// The stream ended in the middle of a line.
    #[error("the connection ended in the middle of a message")]
    Truncated,
}

/// Incremental decoder of a byte stream into messages of type `T`.
///
/// - The results do not depend on how the stream is split into chunks.
/// - Arbitrary bytes never cause a panic.
/// - It never buffers more than [`MAX_LINE_BYTES`]. The rest of a longer line
///   is skipped and reported once, as [`DecodeError::TooLong`].
/// - An error concerns one line; decoding continues with the next one.
#[derive(Debug)]
pub struct Decoder<T> {
    message: PhantomData<fn() -> T>,
}

impl<T: DeserializeOwned> Decoder<T> {
    /// A decoder at the start of a stream.
    pub fn new() -> Self {
        todo!("codec")
    }

    /// Consumes a chunk and returns the messages it completes, in order.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Result<T, DecodeError>> {
        todo!("codec")
    }

    /// Declares the end of the stream.
    ///
    /// # Errors
    ///
    /// [`DecodeError::Truncated`] if a line was left unterminated.
    pub fn finish(self) -> Result<(), DecodeError> {
        todo!("codec")
    }
}

impl<T: DeserializeOwned> Default for Decoder<T> {
    fn default() -> Self {
        Self::new()
    }
}
