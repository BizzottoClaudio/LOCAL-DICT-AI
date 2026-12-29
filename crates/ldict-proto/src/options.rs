//! What is accepted as an option of a session, wherever it comes from: the
//! command line, a request, the configuration.
//!
//! The errors never quote the terms of the vocabulary: they end up in the log.

/// Most terms that a vocabulary can have. Whisper has room for about as many:
/// 223 tokens.
pub const MAX_VOCABULARY_TERMS: usize = 100;

/// Longest term, in characters.
pub const MAX_TERM_CHARS: usize = 50;

/// Why an option is refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OptionError {
    /// Not an ISO 639 code. Whether a model knows it is another matter.
    #[error("not a language code such as \"it\": {0:?}")]
    NotALanguage(String),
    /// More than [`MAX_VOCABULARY_TERMS`].
    #[error("the vocabulary has {0} terms, the maximum is {MAX_VOCABULARY_TERMS}")]
    TooManyTerms(usize),
    /// A single term is not valid.
    #[error("term {number} of the vocabulary {error}")]
    Term {
        /// Its position, from 1.
        number: usize,
        /// What is wrong.
        error: TermError,
    },
}

/// Why a term is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TermError {
    /// Nothing but spaces.
    #[error("is empty")]
    Empty,
    /// More than [`MAX_TERM_CHARS`].
    #[error("is longer than {MAX_TERM_CHARS} characters")]
    TooLong,
    /// Brackets are how the control tokens of the models are written.
    #[error("contains a control character, or one of < > [ ]")]
    Reserved,
}

/// Checks the form of a language code.
///
/// # Errors
///
/// [`OptionError::NotALanguage`].
pub fn check_language(code: &str) -> Result<(), OptionError> {
    if (2..=3).contains(&code.len()) && code.bytes().all(|byte| byte.is_ascii_lowercase()) {
        return Ok(());
    }
    Err(OptionError::NotALanguage(code.into()))
}

/// Checks a whole vocabulary.
///
/// # Errors
///
/// [`OptionError::TooManyTerms`] or [`OptionError::Term`].
pub fn check_vocabulary(terms: &[String]) -> Result<(), OptionError> {
    if terms.len() > MAX_VOCABULARY_TERMS {
        return Err(OptionError::TooManyTerms(terms.len()));
    }
    for (index, term) in terms.iter().enumerate() {
        check_term(term).map_err(|error| OptionError::Term {
            number: index + 1,
            error,
        })?;
    }
    Ok(())
}

/// Checks one term.
///
/// # Errors
///
/// See [`TermError`].
pub fn check_term(term: &str) -> Result<(), TermError> {
    if term.trim().is_empty() {
        return Err(TermError::Empty);
    }
    if term.chars().count() > MAX_TERM_CHARS {
        return Err(TermError::TooLong);
    }
    if term.contains(|c: char| c.is_control() || "<>[]".contains(c)) {
        return Err(TermError::Reserved);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_is_a_short_lowercase_code() {
        for code in ["it", "yue"] {
            check_language(code).unwrap();
        }
        for code in ["", "i", "IT", "it-IT", "ital", "è"] {
            check_language(code).unwrap_err();
        }
    }

    #[test]
    fn limits_of_the_vocabulary() {
        let terms = |count| vec!["Kubernetes".to_owned(); count];
        assert_eq!(check_vocabulary(&terms(0)), Ok(()));
        assert_eq!(check_vocabulary(&terms(100)), Ok(()));
        assert_eq!(
            check_vocabulary(&terms(101)),
            Err(OptionError::TooManyTerms(101))
        );

        assert_eq!(check_term("pull request"), Ok(()));
        assert_eq!(check_term(&"è".repeat(50)), Ok(()));
        assert_eq!(check_term(&"è".repeat(51)), Err(TermError::TooLong));
        assert_eq!(check_term(" "), Err(TermError::Empty));
        for term in ["<|endoftext|>", "[BLANK]", "a\nb", "a\0"] {
            assert_eq!(check_term(term), Err(TermError::Reserved));
        }
    }

    #[test]
    fn errors_tell_the_position_and_not_the_term() {
        let terms = ["bene".to_owned(), "<segretissimo>".to_owned()];
        assert_eq!(
            check_vocabulary(&terms).unwrap_err().to_string(),
            "term 2 of the vocabulary contains a control character, or one of < > [ ]"
        );
    }
}
