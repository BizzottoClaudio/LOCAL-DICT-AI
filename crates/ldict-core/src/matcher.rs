//! Detection and removal of the stop keyword.

#![expect(
    unused_variables,
    dead_code,
    reason = "stub: remove when implementing the matcher"
)]

use ldict_proto::CloseReason;

/// Looks for the stop keywords of one session.
///
/// It has no memory: the outcome for a segment never depends on the previous
/// ones, hence `&self`.
#[derive(Debug, Clone)]
pub struct StopMatcher {
    /// `(as written by the caller, normalized)`.
    keywords: Vec<(String, String)>,
    keep_keyword: bool,
}

/// A keyword without letters or digits, which could never match.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the stop keyword {keyword:?} contains no letters or digits")]
pub struct EmptyKeyword {
    /// The keyword, as written by the caller.
    pub keyword: String,
}

/// Outcome for one segment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Matched {
    /// Text to emit, trimmed. Empty if there is nothing to emit.
    pub text: String,
    /// The keyword that stops the session, as written by the caller.
    pub keyword: Option<String>,
}

impl StopMatcher {
    /// Prepares the keywords. With no keywords nothing ever matches.
    ///
    /// # Errors
    ///
    /// [`EmptyKeyword`] for the first keyword that normalizes to nothing.
    pub fn new(keywords: &[String], keep_keyword: bool) -> Result<Self, EmptyKeyword> {
        todo!("matcher")
    }

    /// Examines the text of one segment.
    ///
    /// A keyword matches if and only if the segment was closed by
    /// [`CloseReason::Silence`] and its normalized text ends with the whole
    /// normalized keyword, starting at a word boundary. If several keywords
    /// match, the longest normalized one wins.
    ///
    /// Without a match, or with `keep_keyword`, the text is returned trimmed
    /// but otherwise untouched. On a match the keyword is removed together
    /// with the punctuation left dangling around it: everything after the
    /// keyword and, before it, opening quotes or brackets, commas, colons,
    /// semicolons and dashes. The mark that closes the previous sentence
    /// (`.`, `!`, `?`, `…`) stays.
    ///
    /// With the keyword "fine dettatura":
    ///
    /// | Segment | Text |
    /// |---|---|
    /// | `Ciao a tutti. Fine dettatura.` | `Ciao a tutti.` |
    /// | `Ciao a tutti, fine dettatura.` | `Ciao a tutti` |
    /// | `Fine dettatura.` | empty |
    pub fn apply(&self, text: &str, close_reason: CloseReason) -> Matched {
        todo!("matcher")
    }
}
