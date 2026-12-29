//! JSON lines framing of [`Request`](crate::Request) and
//! [`Reply`](crate::Reply).
//!
//! A message is one line of UTF-8 JSON ending in `\n`:
//!
//! ```json
//! {"v":6,"body":{"command":"status"}}
//! ```
//!
//! `v` is the [`PROTOCOL_VERSION`](crate::PROTOCOL_VERSION) of the sender. It
//! keeps this name and place in every version, and it is checked before
//! `body` is interpreted, so that two mismatched peers always recognize the
//! mismatch instead of reporting garbage.
//!
//! Pure code: the callers move the bytes.

use std::fmt;
use std::marker::PhantomData;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::PROTOCOL_VERSION;

/// Longest accepted line, terminator excluded. Far above any real message.
pub const MAX_LINE_BYTES: usize = 1024 * 1024;

/// The part of a line that every version can read.
#[derive(Deserialize)]
struct Header {
    v: u32,
}

#[derive(Serialize, Deserialize)]
struct Envelope<T> {
    v: u32,
    body: T,
}

/// Encodes a message as one line, terminator and version included.
///
/// # Panics
///
/// If `T` has no JSON form, which cannot happen with the types of
/// [`message`](crate::message).
pub fn encode<T: Serialize>(message: &T) -> Vec<u8> {
    let envelope = Envelope {
        v: PROTOCOL_VERSION,
        body: message,
    };
    // Compact JSON escapes the newlines inside strings and adds none.
    let mut line = serde_json::to_vec(&envelope).expect("protocol messages have a JSON form");
    line.push(b'\n');
    line
}

/// Decodes a line without its terminator.
fn decode<T: DeserializeOwned>(line: &[u8]) -> Result<T, DecodeError> {
    // Checked first because serde_json does not validate the text it skips.
    let line = std::str::from_utf8(line).map_err(|error| {
        DecodeError::Malformed(format!("invalid UTF-8 after byte {}", error.valid_up_to()))
    })?;
    let Header { v } = serde_json::from_str(line).map_err(|error| malformed(&error))?;
    if v != PROTOCOL_VERSION {
        return Err(DecodeError::VersionMismatch { peer: v });
    }
    let envelope: Envelope<T> = serde_json::from_str(line).map_err(|error| malformed(&error))?;
    Ok(envelope.body)
}

/// Describes a JSON error without its own message, which quotes the input.
fn malformed(error: &serde_json::Error) -> DecodeError {
    let problem = if error.is_data() {
        "not the expected message"
    } else {
        "invalid JSON"
    };
    DecodeError::Malformed(format!("{problem} at column {}", error.column()))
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
pub struct Decoder<T> {
    /// The current line so far.
    line: Vec<u8>,
    state: State,
    message: PhantomData<fn() -> T>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// Before the first byte of a line.
    LineStart,
    /// Inside a line that is being collected.
    Collecting,
    /// Inside a line already reported as too long.
    Skipping,
}

impl<T: DeserializeOwned> Decoder<T> {
    /// A decoder at the start of a stream.
    pub fn new() -> Self {
        Self {
            line: Vec::new(),
            state: State::LineStart,
            message: PhantomData,
        }
    }

    /// Consumes a chunk and returns the messages it completes, in order.
    ///
    /// [`DecodeError::TooLong`] is returned as soon as the limit is passed,
    /// without waiting for a terminator that may never come.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Result<T, DecodeError>> {
        let mut results = Vec::new();
        for piece in bytes.split_inclusive(|&byte| byte == b'\n') {
            let (content, terminated) = match piece.strip_suffix(b"\n") {
                Some(content) => (content, true),
                None => (piece, false),
            };
            if self.state != State::Skipping {
                if content.len() > MAX_LINE_BYTES - self.line.len() {
                    results.push(Err(DecodeError::TooLong));
                    self.line.clear();
                    self.state = State::Skipping;
                } else {
                    self.line.extend_from_slice(content);
                    self.state = State::Collecting;
                }
            }
            if terminated {
                if self.state == State::Collecting {
                    results.push(decode(&self.line));
                    self.line.clear();
                }
                self.state = State::LineStart;
            }
        }
        results
    }

    /// Declares the end of the stream.
    ///
    /// # Errors
    ///
    /// [`DecodeError::Truncated`] if a line was left unterminated.
    pub fn finish(self) -> Result<(), DecodeError> {
        match self.state {
            State::LineStart => Ok(()),
            State::Collecting | State::Skipping => Err(DecodeError::Truncated),
        }
    }
}

/// Does not print the buffered bytes, which may be dictated text.
impl<T> fmt::Debug for Decoder<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Decoder")
            .field("buffered_bytes", &self.line.len())
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

impl<T: DeserializeOwned> Default for Decoder<T> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU64;

    use proptest::collection::vec;
    use proptest::option;
    use proptest::prelude::*;
    use proptest::sample::Index;
    use serde_json::json;

    use super::*;
    use crate::{
        Check, CheckName, CloseReason, DeviceInfo, End, ErrorKind, InputDevice, ListenEvent,
        ListenRequest, ModelFile, ModelInfo, ModelState, ProgramInfo, PullProgress, Reply, Request,
        SessionId, SessionStatus, StatusReport, StopReason,
    };

    /// The decoded results, and how the stream ended.
    type Decoded<T> = (Vec<Result<T, DecodeError>>, Result<(), DecodeError>);

    fn decode_chunks<'a, T: DeserializeOwned>(
        chunks: impl IntoIterator<Item = &'a [u8]>,
    ) -> Decoded<T> {
        let mut decoder = Decoder::new();
        let mut results = Vec::new();
        for chunk in chunks {
            results.extend(decoder.feed(chunk));
            assert!(decoder.line.len() <= MAX_LINE_BYTES);
        }
        (results, decoder.finish())
    }

    fn decode_line(line: &str) -> Result<Request, DecodeError> {
        let (mut results, end) = decode_chunks([line.as_bytes(), b"\n"]);
        assert_eq!((results.len(), end), (1, Ok(())), "{line}");
        results.remove(0)
    }

    /// A line of exactly `length` bytes, terminator excluded.
    fn status_line(length: usize) -> Vec<u8> {
        let mut line = encode(&Request::Status);
        line.pop();
        line.resize(length, b' ');
        line.push(b'\n');
        line
    }

    fn text() -> impl Strategy<Value = String> {
        // Favours what JSON has to escape.
        prop_oneof![any::<String>(), "[\n\r\"\\\\\u{2028}a😀]{0,8}"]
    }

    fn session_id() -> impl Strategy<Value = SessionId> {
        text().prop_map(SessionId)
    }

    fn request() -> impl Strategy<Value = Request> {
        let duration = || option::of(any::<NonZeroU64>());
        let listen = (
            session_id(),
            any::<u32>(),
            vec(text(), 0..3),
            any::<bool>(),
            option::of(text()),
            vec(text(), 0..3),
            [duration(), duration(), duration()],
        )
            .prop_map(
                |(session_id, client_pid, stop_keywords, flag, model, terms, timeouts)| {
                    Request::Listen(ListenRequest {
                        session_id,
                        client_pid,
                        stop_keywords,
                        keep_keyword: flag,
                        device: model.clone(),
                        language: model.clone(),
                        model,
                        vocabulary: terms,
                        max_duration_ms: timeouts[0],
                        no_speech_timeout_ms: timeouts[1],
                        silence_timeout_ms: timeouts[2],
                    })
                },
            );
        prop_oneof![
            listen,
            option::of(session_id()).prop_map(|session_id| Request::Stop { session_id }),
            option::of(session_id()).prop_map(|session_id| Request::Cancel { session_id }),
            Just(Request::Status),
            Just(Request::Examine),
            Just(Request::ListDevices),
            Just(Request::ListModels),
            text().prop_map(|id| Request::PullModel { id }),
            text().prop_map(|id| Request::RemoveModel { id }),
            text().prop_map(|id| Request::SetDefaultModel { id }),
        ]
    }

    fn error_kind() -> impl Strategy<Value = ErrorKind> {
        prop_oneof![
            Just(ErrorKind::Busy),
            Just(ErrorKind::ProtocolMismatch),
            Just(ErrorKind::AudioFault),
        ]
    }

    fn model_info() -> impl Strategy<Value = ModelInfo> {
        let file = prop_oneof![
            Just(ModelFile::Absent),
            any::<u64>().prop_map(|received_bytes| ModelFile::Partial { received_bytes }),
            Just(ModelFile::Downloaded),
        ];
        (text(), vec(text(), 0..3), any::<u64>(), file, any::<bool>()).prop_map(
            |(id, languages, size_bytes, file, flag)| ModelInfo {
                name: id.clone(),
                license: id.clone(),
                id,
                size_bytes,
                languages,
                needs_gpu: flag,
                default: !flag,
                file,
            },
        )
    }

    fn device() -> impl Strategy<Value = InputDevice> {
        (text(), text(), any::<bool>()).prop_map(|(id, name, default)| InputDevice {
            id,
            name,
            default,
        })
    }

    fn progress() -> impl Strategy<Value = PullProgress> {
        (any::<bool>(), any::<u64>(), any::<u64>()).prop_map(|(verifying, bytes, total_bytes)| {
            if verifying {
                PullProgress::Verifying { bytes, total_bytes }
            } else {
                PullProgress::Downloading { bytes, total_bytes }
            }
        })
    }

    fn reply() -> impl Strategy<Value = Reply> {
        let ready =
            (session_id(), text(), text()).prop_map(|(session_id, id, name)| ListenEvent::Ready {
                session_id,
                device: DeviceInfo { id, name },
            });
        let segment = (text(), any::<bool>(), any::<u64>()).prop_map(|(text, forced, gap_ms)| {
            ListenEvent::Segment {
                text,
                close_reason: if forced {
                    CloseReason::Forced
                } else {
                    CloseReason::Silence
                },
                gap_ms,
            }
        });
        let reason = prop_oneof![
            text().prop_map(|keyword| StopReason::Keyword { keyword }),
            Just(StopReason::Timeout),
            (error_kind(), text()).prop_map(|(error_kind, message)| StopReason::Error {
                error_kind,
                message
            }),
        ];
        let end =
            (text(), reason).prop_map(|(text, reason)| ListenEvent::End(End { text, reason }));
        let session =
            (session_id(), any::<u32>(), any::<u64>()).prop_map(|(id, client_pid, age_ms)| {
                SessionStatus {
                    id,
                    client_pid,
                    age_ms,
                }
            });
        prop_oneof![
            prop_oneof![Just(ListenEvent::ModelReady), ready, segment, end].prop_map(Reply::Event),
            Just(Reply::Done),
            (text(), any::<u32>())
                .prop_map(|(version, process)| Reply::Program(ProgramInfo { version, process })),
            (error_kind(), text(), text()).prop_map(|(error_kind, message, remedy)| {
                Reply::Check(Check::problem(
                    CheckName::Model,
                    error_kind,
                    message,
                    remedy,
                ))
            }),
            vec(model_info(), 0..3).prop_map(Reply::Models),
            vec(device(), 0..3).prop_map(Reply::Devices),
            progress().prop_map(Reply::Pull),
            (option::of(session), option::of(text())).prop_map(|(session, model_device)| {
                Reply::Status(StatusReport {
                    session,
                    model: ModelState::Loading,
                    model_device,
                })
            }),
            text().prop_map(|message| Reply::Warning { message }),
            (error_kind(), text()).prop_map(|(error_kind, message)| Reply::Error {
                error_kind,
                message
            }),
        ]
    }

    /// Pieces of a stream: messages, broken lines and noise.
    fn stream() -> impl Strategy<Value = Vec<u8>> {
        let piece = prop_oneof![
            request().prop_map(|request| encode(&request)),
            Just(b"{\"v\":1,\"body\":[]}\n".to_vec()),
            Just(b"\n".to_vec()),
            vec(any::<u8>(), 0..20),
        ];
        vec(piece, 0..6).prop_map(|pieces| pieces.concat())
    }

    proptest! {
        #[test]
        fn requests_round_trip(messages in vec(request(), 0..4)) {
            let bytes: Vec<u8> = messages.iter().flat_map(encode).collect();
            let expected = messages.into_iter().map(Ok).collect();
            prop_assert_eq!(decode_chunks([&bytes[..]]), (expected, Ok(())));
        }

        #[test]
        fn replies_round_trip(messages in vec(reply(), 0..4)) {
            let bytes: Vec<u8> = messages.iter().flat_map(encode).collect();
            let expected = messages.into_iter().map(Ok).collect();
            prop_assert_eq!(decode_chunks([&bytes[..]]), (expected, Ok(())));
        }

        #[test]
        fn arbitrary_bytes_give_one_result_per_line(bytes in vec(any::<u8>(), 0..300)) {
            let (results, end) = decode_chunks::<Request>([&bytes[..]]);
            prop_assert_eq!(results.len(), bytes.iter().filter(|&&byte| byte == b'\n').count());
            prop_assert_eq!(end.is_ok(), bytes.last().is_none_or(|&byte| byte == b'\n'));
        }

        #[test]
        fn chunking_does_not_matter(bytes in stream(), cuts in vec(any::<Index>(), 0..8)) {
            let mut cuts: Vec<usize> = cuts.iter().map(|cut| cut.index(bytes.len() + 1)).collect();
            cuts.extend([0, bytes.len()]);
            cuts.sort_unstable();
            let chunks = cuts.windows(2).map(|cut| &bytes[cut[0]..cut[1]]);

            let whole = decode_chunks::<Request>([&bytes[..]]);
            prop_assert_eq!(&decode_chunks(chunks), &whole);
            prop_assert_eq!(&decode_chunks(bytes.chunks(1)), &whole);
        }
    }

    #[test]
    fn wire_form_is_the_documented_one() {
        assert_eq!(
            encode(&Request::Status),
            b"{\"v\":6,\"body\":{\"command\":\"status\"}}\n"
        );
    }

    #[test]
    fn longest_line_is_accepted_and_one_more_byte_is_not() {
        for chunk in [usize::MAX, 4096, MAX_LINE_BYTES, MAX_LINE_BYTES + 1] {
            let mut bytes = status_line(MAX_LINE_BYTES);
            bytes.extend(status_line(MAX_LINE_BYTES + 1));
            bytes.extend(status_line(3 * MAX_LINE_BYTES));
            bytes.extend(encode(&Request::Status));
            let expected = vec![
                Ok(Request::Status),
                Err(DecodeError::TooLong),
                Err(DecodeError::TooLong),
                Ok(Request::Status),
            ];
            assert_eq!(
                decode_chunks(bytes.chunks(chunk)),
                (expected, Ok(())),
                "chunks of {chunk}"
            );
        }
    }

    #[test]
    fn endless_line_is_reported_at_once_and_uses_bounded_memory() {
        let mut decoder = Decoder::<Request>::new();
        let chunk = [b'x'; 64 * 1024];
        let mut results = Vec::new();
        for fed in 1..=200 {
            results.extend(decoder.feed(&chunk));
            assert_eq!(
                results.len(),
                usize::from(fed * chunk.len() > MAX_LINE_BYTES)
            );
            assert!(decoder.line.capacity() <= 2 * MAX_LINE_BYTES);
        }
        assert_eq!(results, [Err(DecodeError::TooLong)]);
        assert_eq!(decoder.finish(), Err(DecodeError::Truncated));
    }

    #[test]
    fn other_versions_are_recognized_whatever_the_body() {
        for (line, peer) in [
            (r#"{"v":1,"body":{"command":"status"}}"#, 1),
            (
                r#"{"v":2,"body":{"command":"unheard of","x":[1.5,null]}}"#,
                2,
            ),
            (r#"{"v":0,"body":"text"}"#, 0),
            (r#"{"extra":{"v":1},"body":[],"v":4294967295}"#, u32::MAX),
            (r#"{"v":7}"#, 7),
        ] {
            assert_eq!(
                decode_line(line),
                Err(DecodeError::VersionMismatch { peer }),
                "{line}"
            );
        }
        // Deeper than what serde_json would parse.
        let deep = format!(
            r#"{{"v":2,"body":{}{}}}"#,
            "[".repeat(9999),
            "]".repeat(9999)
        );
        assert_eq!(
            decode_line(&deep),
            Err(DecodeError::VersionMismatch { peer: 2 })
        );
    }

    #[test]
    fn lines_without_a_readable_version_are_malformed() {
        for line in [
            "",
            "status",
            "null",
            r#"{"body":{"command":"status"}}"#,
            r#"{"v":-1,"body":{"command":"status"}}"#,
            r#"{"v":"1","body":{"command":"status"}}"#,
            r#"{"v":4294967296,"body":{"command":"status"}}"#,
            r#"{"v":6}"#,
            r#"{"v":6,"body":{"command":"status"}} {}"#,
        ] {
            let result = decode_line(line);
            assert!(
                matches!(result, Err(DecodeError::Malformed(_))),
                "{line}: {result:?}"
            );
        }
    }

    #[test]
    fn errors_and_debug_output_never_quote_the_content() {
        const SECRET: &str = "segreto";
        let bodies = [
            json!(SECRET),
            json!({ "command": SECRET }),
            json!({ "command": "stop", "session_id": { SECRET: SECRET } }),
            json!({ "command": "listen", "session_id": "a", "client_pid": SECRET }),
            json!({ "reply": "event", "data": { "event": SECRET } }),
            json!({ "reply": "event", "data": {
                "event": "segment", "text": "a", "close_reason": SECRET, "gap_ms": 0,
            } }),
            json!({ "reply": "event", "data": {
                "event": "segment", "text": "a", "close_reason": "silence", "gap_ms": SECRET,
            } }),
        ];
        let mut lines: Vec<Vec<u8>> = bodies
            .iter()
            .map(|body| {
                json!({ "v": PROTOCOL_VERSION, "body": body })
                    .to_string()
                    .into_bytes()
            })
            .collect();
        lines.push(json!({ "v": SECRET }).to_string().into_bytes());
        lines.push(SECRET.into());
        lines.push(format!(r#"{{"v":6,"body":"{SECRET}"#).into_bytes());
        lines.push([SECRET.as_bytes(), b"\xff"].concat());

        fn check<T: DeserializeOwned + fmt::Debug>(line: &[u8]) {
            let mut decoder = Decoder::<T>::new();
            assert!(decoder.feed(line).is_empty());
            let debug = format!("{decoder:?}");
            assert!(!debug.contains(SECRET), "{debug}");
            assert!(!debug.contains("115, 101, 103"), "{debug}");

            let error = decoder.feed(b"\n").remove(0).unwrap_err();
            let printed = format!("{error} {error:?}");
            assert!(!printed.contains(SECRET), "{printed}");
        }
        for line in &lines {
            check::<Request>(line);
            check::<Reply>(line);
        }
    }

    #[test]
    fn stream_that_ends_inside_a_line_is_truncated() {
        let line = encode(&Request::Status);
        for cut in 1..line.len() {
            let (results, end) = decode_chunks::<Request>([&line[..cut]]);
            assert_eq!((results, end), (vec![], Err(DecodeError::Truncated)));
        }
        assert_eq!(decode_chunks::<Request>([]), (vec![], Ok(())));
    }
}
