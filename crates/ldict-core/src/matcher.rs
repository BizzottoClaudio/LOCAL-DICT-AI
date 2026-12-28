//! Detection and removal of the stop keyword.

use std::cmp::Reverse;

use ldict_proto::CloseReason;
use unicode_normalization::UnicodeNormalization;

use crate::normalize::{Folded, fold, normalize};

/// Looks for the stop keywords of one session.
///
/// It has no memory: the outcome for a segment never depends on the previous
/// ones, hence `&self`.
#[derive(Debug, Clone)]
pub struct StopMatcher {
    /// `(as written by the caller, normalized)`, longest normalized first.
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
        let mut keywords = keywords
            .iter()
            .map(|keyword| match normalize(keyword) {
                normalized if normalized.is_empty() => Err(EmptyKeyword {
                    keyword: keyword.clone(),
                }),
                normalized => Ok((keyword.clone(), normalized)),
            })
            .collect::<Result<Vec<_>, _>>()?;
        keywords.sort_by_key(|(_, normalized)| Reverse(normalized.len()));
        Ok(Self {
            keywords,
            keep_keyword,
        })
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
    /// (`.`, `!`, `?`, `…`) stays, unless there is no sentence for it to
    /// close.
    ///
    /// With the keyword "fine dettatura":
    ///
    /// | Segment | Text |
    /// |---|---|
    /// | `Ciao a tutti. Fine dettatura.` | `Ciao a tutti.` |
    /// | `Ciao a tutti, fine dettatura.` | `Ciao a tutti` |
    /// | `Fine dettatura.` | empty |
    /// | `… fine dettatura.` | empty |
    pub fn apply(&self, text: &str, close_reason: CloseReason) -> Matched {
        let found = match close_reason {
            CloseReason::Silence => self.find(text),
            CloseReason::Forced => None,
        };
        Matched {
            text: match found {
                Some((_, normalized)) if !self.keep_keyword => remove_keyword(text, normalized),
                _ => text.trim().to_owned(),
            },
            keyword: found.map(|(keyword, _)| keyword.clone()),
        }
    }

    /// The longest keyword at the end of the text.
    fn find(&self, text: &str) -> Option<&(String, String)> {
        let text = normalize(text);
        self.keywords.iter().find(|(_, keyword)| {
            text.strip_suffix(keyword.as_str())
                .is_some_and(|before| before.is_empty() || before.ends_with(' '))
        })
    }
}

/// The text before `keyword`, which is normalized and known to be at the end.
fn remove_keyword(text: &str, keyword: &str) -> String {
    let is_letter = |char: char| char != ' ';
    let letters: Vec<Folded> = fold(text).filter(|folded| is_letter(folded.char)).collect();
    let length = keyword.chars().filter(|char| is_letter(*char)).count();
    let start = letters[letters.len() - length];

    // The keyword can start inside a character: "2" in "½", which is "1⁄2".
    // The part before it is dictated text and must survive.
    let (before, from_start) = text.split_at(start.source);
    let pieces = from_start.chars().take(1).nfkd().take(start.piece);
    let before: String = before.chars().chain(pieces).collect();

    let before = strip_dangling(&before).trim_start();
    if before
        .chars()
        .all(|char| is_sentence_end(char) || char.is_whitespace())
    {
        return String::new();
    }
    before.to_owned()
}

/// Removes the spaces and the punctuation that introduced the keyword.
fn strip_dangling(text: &str) -> &str {
    let mut text = text.trim_end();
    while let Some((at, last)) = text.char_indices().next_back()
        && is_dangling(last, &text[..at])
    {
        text = text[..at].trim_end();
    }
    text
}

/// Whether `char`, found after `before`, only makes sense if something
/// follows it.
fn is_dangling(char: char, before: &str) -> bool {
    match char {
        ',' | ':' | ';' => true,
        // These open and close: they open at the start of a word. Elsewhere
        // they belong to the text, as in `un po'` or `ha detto "ciao"`.
        '"' | '\'' => before.chars().next_back().is_none_or(|previous| {
            previous.is_whitespace() || opens(previous) || is_dash(previous)
        }),
        _ => opens(char) || is_dash(char),
    }
}

/// Quotes and brackets that can only open.
fn opens(char: char) -> bool {
    matches!(
        char,
        '(' | '[' | '{' | '«' | '‹' | '“' | '„' | '‟' | '‘' | '‚' | '‛'
    )
}

/// Hyphens, dashes and the minus sign.
fn is_dash(char: char) -> bool {
    matches!(char, '-' | '\u{2010}'..='\u{2015}' | '\u{2212}')
}

fn is_sentence_end(char: char) -> bool {
    matches!(char, '.' | '!' | '?' | '…')
}

#[cfg(test)]
mod tests {
    use CloseReason::{Forced, Silence};
    use proptest::prelude::*;

    use super::*;

    fn matcher(keywords: &[&str], keep_keyword: bool) -> StopMatcher {
        let keywords: Vec<String> = keywords.iter().map(|k| (*k).to_owned()).collect();
        StopMatcher::new(&keywords, keep_keyword).unwrap()
    }

    fn matched(text: &str, keyword: Option<&str>) -> Matched {
        Matched {
            text: text.to_owned(),
            keyword: keyword.map(str::to_owned),
        }
    }

    /// Checks the text left by the removal of "fine dettatura".
    fn assert_leaves(segment: &str, text: &str) {
        assert_eq!(
            matcher(&["fine dettatura"], false).apply(segment, Silence),
            matched(text, Some("fine dettatura")),
            "{segment:?}"
        );
    }

    fn assert_untouched(keyword: &str, segment: &str, close_reason: CloseReason) {
        assert_eq!(
            matcher(&[keyword], false).apply(segment, close_reason),
            matched(segment, None),
            "{segment:?}"
        );
    }

    #[test]
    fn keyword_at_tail_of_forced_cut_does_not_stop() {
        assert_untouched("fine dettatura", "Ciao a tutti. Fine dettatura.", Forced);
    }

    #[test]
    fn keyword_mid_sentence_does_not_stop() {
        assert_untouched("fine dettatura", "La fine dettatura arriva dopo.", Silence);
    }

    #[test]
    fn keyword_split_by_pause_does_not_stop_and_stays_in_text() {
        assert_untouched("fine dettatura", "Ciao a tutti. Fine", Silence);
        assert_untouched("fine dettatura", "Dettatura.", Silence);
    }

    #[test]
    fn keyword_inside_a_longer_word_does_not_stop() {
        assert_untouched("fine", "Siamo al confine.", Silence);
        assert_untouched("fine", "Va bene, finezza", Silence);
        assert_untouched("fine dettatura", "Alla fine della dettatura.", Silence);
    }

    #[test]
    fn keyword_empty_after_normalization_is_usage_error() {
        for keyword in ["", " ", "...", "«»", "😀"] {
            let keywords = ["fine".to_owned(), keyword.to_owned(), "!".to_owned()];
            let error = StopMatcher::new(&keywords, false).unwrap_err();
            assert_eq!(error.keyword, keyword);
        }
    }

    #[test]
    fn diacritics_fold_matches_both_ways() {
        for (keyword, spoken) in [
            ("così è", "Cosi e."),
            ("cosi e", "Così è."),
            ("cosi\u{300} e\u{300}", "Così è."),
        ] {
            assert_eq!(
                matcher(&[keyword], false).apply(&format!("Va bene. {spoken}"), Silence),
                matched("Va bene.", Some(keyword)),
            );
        }
    }

    #[test]
    fn apostrophe_and_hyphen_separate_words() {
        assert_eq!(
            matcher(&["dall'inizio"], false).apply("Leggi dall’inizio.", Silence),
            matched("Leggi", Some("dall'inizio")),
        );
        assert_eq!(
            matcher(&["stop-dettatura"], false).apply("Leggi. Stop dettatura", Silence),
            matched("Leggi.", Some("stop-dettatura")),
        );
    }

    #[test]
    fn without_keywords_nothing_matches() {
        assert_eq!(
            matcher(&[], false).apply(" Fine dettatura. \n", Silence),
            matched("Fine dettatura.", None),
        );
        assert_eq!(matcher(&[], false).apply(" ", Silence), matched("", None));
    }

    #[test]
    fn kept_keyword_leaves_the_text_untouched() {
        assert_eq!(
            matcher(&["fine dettatura"], true).apply(" Ciao, «fine dettatura». ", Silence),
            matched("Ciao, «fine dettatura».", Some("fine dettatura")),
        );
    }

    #[test]
    fn longest_matching_keyword_wins_in_any_order() {
        for keywords in [
            ["Dettatura", "fine, dettatura"],
            ["fine, dettatura", "Dettatura"],
        ] {
            assert_eq!(
                matcher(&keywords, false).apply("Ciao. Fine dettatura.", Silence),
                matched("Ciao.", Some("fine, dettatura")),
            );
        }
        // The longest one as written is not the longest one normalized.
        assert_eq!(
            matcher(&["!!! dettatura !!!", "fine dettatura"], false)
                .apply("Ciao. Fine dettatura.", Silence),
            matched("Ciao.", Some("fine dettatura")),
        );
    }

    #[test]
    fn sentence_end_before_the_keyword_stays() {
        assert_leaves("Ciao a tutti. Fine dettatura.", "Ciao a tutti.");
        assert_leaves("Ciao a tutti! Fine dettatura!", "Ciao a tutti!");
        assert_leaves("Ci siete? Fine dettatura", "Ci siete?");
        assert_leaves("Ciao a tutti… fine dettatura…", "Ciao a tutti…");
        assert_leaves("Ciao a tutti... Fine dettatura.", "Ciao a tutti...");
    }

    #[test]
    fn dangling_punctuation_before_the_keyword_goes() {
        assert_leaves("Ciao a tutti fine dettatura", "Ciao a tutti");
        for dangling in [
            ",", ":", ";", " -", " –", " —", " −", " (", " [", " {", " «", " ‹", " “", " „", " ‟",
            " ‘", " ‚", " ‛", " \"", " '", ", \"", " (\"", " —'", ": - «",
        ] {
            assert_leaves(&format!("Ciao{dangling}fine dettatura"), "Ciao");
            assert_leaves(&format!("Ciao{dangling} fine dettatura.»"), "Ciao");
        }
        assert_leaves("Ciao. - Fine dettatura", "Ciao.");
    }

    #[test]
    fn closing_punctuation_before_the_keyword_stays() {
        for text in [
            "Ha detto \"ciao\"",
            "Ha detto \"ciao.\"",
            "Ha detto 'ciao'",
            "Ha detto «ciao»",
            "Ha detto “ciao”",
            "Aspetta un po'",
            "Aspetta un po’",
            "Vedi sotto (forse)",
            "Al 50%",
        ] {
            assert_leaves(&format!("{text}, fine dettatura."), text);
        }
        assert_eq!(
            matcher(&["inizio"], false).apply("Riparti dall'inizio", Silence),
            matched("Riparti dall'", Some("inizio")),
        );
    }

    #[test]
    fn keyword_alone_leaves_nothing() {
        for segment in [
            "Fine dettatura.",
            "\"Fine dettatura\"",
            "- fine, dettatura!",
            "… fine dettatura",
            " ...  Fine dettatura.",
            "?! fine dettatura",
        ] {
            assert_leaves(segment, "");
        }
    }

    #[test]
    fn dictated_symbols_are_not_punctuation() {
        assert_leaves("😀 fine dettatura", "😀");
        assert_leaves("你好。fine dettatura", "你好。");
    }

    #[test]
    fn characters_that_change_length_do_not_move_the_cut() {
        // The first ones are longer than their normalized form, "İ" is
        // shorter; each stands before, inside and after the keyword.
        assert_leaves("Ｅ ﬁne perché İ. ＦＩＮＥ DETTATURA。", "Ｅ ﬁne perché İ.");
        assert_leaves("Così İİİ. ﬁne dettatura", "Così İİİ.");
        assert_leaves("Ok. Fi\u{301}ne\u{300} dettatùra\u{301}\u{301} 😀", "Ok.");
    }

    #[test]
    fn keyword_that_starts_inside_a_character_leaves_the_rest_of_it() {
        // "½" is "1⁄2".
        assert_eq!(
            matcher(&["2"], false).apply("Uno e ½", Silence),
            matched("Uno e 1⁄", Some("2")),
        );
        assert_eq!(
            matcher(&["1 2"], false).apply("Uno e ½", Silence),
            matched("Uno e", Some("1 2")),
        );
    }

    /// Words that overlap with each other and with the keywords.
    fn words(length: std::ops::Range<usize>) -> impl Strategy<Value = Vec<&'static str>> {
        prop::collection::vec(
            prop::sample::select(vec!["fine", "confine", "dettatura", "così", "a", "ﬁn"]),
            length,
        )
    }

    /// A segment as a model could write it, and its words.
    fn segment() -> impl Strategy<Value = (Vec<&'static str>, String, CloseReason)> {
        let decorations = prop::collection::vec((any::<bool>(), "[.,;:!?…'\"«»(-]{0,2} |[-'’]"), 6);
        (
            words(0..6),
            decorations,
            prop::sample::select(vec![Silence, Forced]),
        )
            .prop_map(|(words, decorations, close_reason)| {
                let text = words
                    .iter()
                    .zip(decorations)
                    .map(|(word, (upper, separator))| {
                        let word = if upper {
                            word.to_uppercase()
                        } else {
                            (*word).to_owned()
                        };
                        word + &separator
                    })
                    .collect();
                (words, text, close_reason)
            })
    }

    proptest! {
        #[test]
        fn stops_at_the_first_segment_that_ends_with_a_keyword_after_a_silence(
            segments in prop::collection::vec(segment(), 0..6),
            keywords in prop::collection::vec(words(1..3), 0..3),
            keep_keyword in any::<bool>(),
        ) {
            let written: Vec<String> = keywords.iter().map(|k| k.join(" ")).collect();
            let matcher = StopMatcher::new(&written, keep_keyword).unwrap();

            for (words, text, close_reason) in &segments {
                let expected = keywords
                    .iter()
                    .filter(|keyword| *close_reason == Silence && words.ends_with(keyword))
                    .map(|keyword| normalize(&keyword.join(" ")))
                    .max_by_key(String::len);
                let actual = matcher.apply(text, *close_reason);
                prop_assert_eq!(actual.keyword.as_deref().map(normalize), expected.clone());

                match expected {
                    // Only the keyword is missing from the words.
                    Some(keyword) if !keep_keyword => {
                        let kept = normalize(&actual.text) + " " + &keyword;
                        prop_assert_eq!(kept.trim_start(), normalize(text));
                        prop_assert!(text.trim_start().starts_with(&actual.text));
                    }
                    _ => prop_assert_eq!(actual.text, text.trim()),
                }
            }
        }

        #[test]
        fn emitted_segments_are_the_dictation_minus_the_keyword(
            segments in prop::collection::vec(segment(), 0..6),
        ) {
            let matcher = matcher(&["fine", "fine dettatura"], false);
            let mut emitted = Vec::new();
            let mut dictated = Vec::new();
            let mut stopped_by = None;
            for (_, text, close_reason) in &segments {
                let Matched { text: kept, keyword } = matcher.apply(text, *close_reason);
                dictated.push(text.as_str());
                emitted.push(kept);
                stopped_by = keyword;
                if stopped_by.is_some() {
                    break;
                }
            }
            emitted.extend(stopped_by);
            prop_assert_eq!(normalize(&emitted.join(" ")), normalize(&dictated.join(" ")));
        }

        /// Whatever surrounds the keyword, letters are never lost nor added.
        #[test]
        fn removal_is_exact_on_any_text(
            before in any::<String>(),
            keyword in "[a-zA-Zàéﬁ½İ0-9 '-]{0,8}[a-zé½ﬁ]",
            after in "[^a-zA-Z0-9]*",
        ) {
            let text = format!("{before} {keyword}{after}");
            let matched = matcher(&[&keyword], false).apply(&text, Silence);
            let normalized = normalize(&text);
            let expected = normalized
                .strip_suffix(&normalize(&keyword))
                .filter(|_| matched.keyword.is_some());
            // `after` can still contain letters, such as "ａ": then there is
            // no match, unless they happen to repeat the keyword.
            match expected {
                Some(expected) => prop_assert_eq!(normalize(&matched.text), expected.trim_end()),
                None => prop_assert_eq!(matched.text, text.trim()),
            }
        }
    }
}
