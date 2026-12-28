//! Text normalization for keyword matching.

use std::iter;

use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

/// Reduces a text to the form in which keywords are compared.
///
/// In order: NFKC, lowercase, diacritics removed, every other character
/// (punctuation, apostrophes, hyphens, symbols) replaced by a space, runs of
/// spaces collapsed and trimmed.
///
/// The result contains only `[a-z0-9]` words separated by single spaces, and
/// is empty if nothing is left. The function is idempotent and total.
///
/// `"Così, dall'inizio!"` becomes `"cosi dall inizio"`.
pub fn normalize(text: &str) -> String {
    let folded: String = fold(text).map(|folded| folded.char).collect();
    folded.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// One character of the normalized text, before spaces are collapsed, and
/// where it comes from.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Folded {
    /// `[a-z0-9]`, or a space.
    pub(crate) char: char,
    /// Byte offset of the original character.
    pub(crate) source: usize,
    /// Position within the compatibility decomposition (NFKD) of the original
    /// character, which can yield several: `½` is `1⁄2`.
    pub(crate) piece: usize,
}

/// The normalization, character by character.
///
/// Decomposing without recomposing is equivalent to the documented NFKC,
/// because the diacritics are dropped anyway, and unlike NFKC it treats each
/// character on its own, which is what makes the origin known.
pub(crate) fn fold(text: &str) -> impl Iterator<Item = Folded> + '_ {
    text.char_indices().flat_map(|(source, original)| {
        iter::once(original)
            .nfkd()
            .enumerate()
            .filter(|(_, decomposed)| !is_combining_mark(*decomposed))
            .flat_map(move |(piece, decomposed)| {
                decomposed.to_lowercase().map(move |lower| Folded {
                    char: if lower.is_ascii_alphanumeric() {
                        lower
                    } else {
                        ' '
                    },
                    source,
                    piece,
                })
            })
    })
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    /// The documented steps, literally and on the whole text.
    fn reference(text: &str) -> String {
        let lower = text.nfkc().collect::<String>().to_lowercase();
        let mut result = String::new();
        for char in lower.nfd().filter(|char| !is_combining_mark(*char)) {
            if char.is_ascii_alphanumeric() {
                result.push(char);
            } else if !result.is_empty() && !result.ends_with(' ') {
                result.push(' ');
            }
        }
        result.trim_end().to_owned()
    }

    #[test]
    fn documented_example() {
        assert_eq!(normalize("Così, dall'inizio!"), "cosi dall inizio");
    }

    #[test]
    fn apostrophe_and_hyphen_normalize_to_space() {
        for text in [
            "dall'e-mail",
            "dall’e‑mail",
            "DALL' E - MAIL",
            "dall`e–mail",
        ] {
            assert_eq!(normalize(text), "dall e mail", "{text:?}");
        }
    }

    #[test]
    fn precomposed_and_combining_diacritics_are_removed() {
        assert_eq!(normalize("perché È così"), "perche e cosi");
        assert_eq!(
            normalize("perche\u{301} E\u{300} cosi\u{300}"),
            "perche e cosi"
        );
    }

    #[test]
    fn characters_that_change_length_are_folded() {
        assert_eq!(normalize("ﬁne"), "fine");
        assert_eq!(normalize("ＦＩＮＥ １２"), "fine 12");
        assert_eq!(normalize("İstanbul"), "istanbul");
        assert_eq!(normalize("½"), "1 2");
    }

    #[test]
    fn text_without_letters_or_digits_is_empty() {
        for text in ["", "  \t\n", "...", "«—»", "😀", "\u{301}"] {
            assert_eq!(normalize(text), "", "{text:?}");
        }
    }

    #[test]
    fn every_character_follows_the_documented_steps() {
        for char in '\0'..=char::MAX {
            let text = char.to_string();
            assert_eq!(normalize(&text), reference(&text), "{char:?}");
        }
    }

    proptest! {
        #[test]
        fn any_text_follows_the_documented_steps(text in any::<String>()) {
            prop_assert_eq!(normalize(&text), reference(&text));
        }

        #[test]
        fn letters_and_marks_follow_the_documented_steps(
            text in "[a-zA-Z0-9àÉİßſKﬁ½Σ가가 '’.\u{300}-\u{345}\u{20dd}]*",
        ) {
            prop_assert_eq!(normalize(&text), reference(&text));
        }

        #[test]
        fn is_idempotent(text in any::<String>()) {
            let once = normalize(&text);
            prop_assert_eq!(normalize(&once), once);
        }

        #[test]
        fn yields_only_words_separated_by_single_spaces(text in any::<String>()) {
            let normalized = normalize(&text);
            prop_assert!(
                normalized.is_empty()
                    || normalized.split(' ').all(|word| {
                        !word.is_empty()
                            && word.bytes().all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9'))
                    }),
                "{:?}", normalized
            );
        }

        #[test]
        fn ignores_case_and_punctuation_around_words(
            words in prop::collection::vec(("[a-zàèéìòù0-9]{1,6}", "[ .,;:!?…'’\"«»()-]{1,3}"), 0..8),
        ) {
            let plain: Vec<&str> = words.iter().map(|(word, _)| word.as_str()).collect();
            let decorated: String = words
                .iter()
                .map(|(word, punctuation)| word.to_uppercase() + punctuation)
                .collect();
            prop_assert_eq!(normalize(&decorated), normalize(&plain.join(" ")));
        }
    }
}
