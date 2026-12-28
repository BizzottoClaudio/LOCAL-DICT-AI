//! Text normalization for keyword matching.

#![expect(
    unused_variables,
    reason = "stub: remove when implementing the normalizer"
)]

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
    todo!("normalizer")
}
