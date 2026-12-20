//! Merchants (ADR-0008): a stored counterparty with a canonical name, resolved from raw
//! transaction text by learned regex patterns. Matching is deliberately light — the text is
//! case-folded and its whitespace collapsed, nothing else — so brand digits and accents
//! survive. A pattern that fires for several merchants is ambiguous and defers instead of
//! guessing.

use serde::Serialize;

use crate::Violation;

/// The longest canonical name the API accepts, in characters. SQLite stores the column as TEXT
/// and enforces no length, so this rule is the only cap.
pub const MAX_NAME_CHARS: usize = 255;

/// A counterparty: the stored id and the canonical name a client shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Merchant {
    pub id: i64,
    pub name: String,
}

impl Merchant {
    pub fn new(id: i64, name: impl Into<String>) -> Self {
        Self {
            id,
            name: name.into(),
        }
    }
}

/// A learned regex that resolves source text to one merchant. Several patterns may point at
/// the same merchant; a noisy variant is just another pattern.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Pattern {
    pub id: i64,
    pub merchant_id: i64,
    pub pattern: String,
}

impl Pattern {
    pub fn new(id: i64, merchant_id: i64, pattern: impl Into<String>) -> Self {
        Self {
            id,
            merchant_id,
            pattern: pattern.into(),
        }
    }
}

/// The deterministic merchant → category mapping: one rule per merchant, keyed on the merchant
/// id and refreshed by the most recent confirmation or correction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Rule {
    pub merchant_id: i64,
    pub category_id: i64,
}

/// What resolving a text found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum Resolution {
    /// One merchant's patterns fired.
    Resolved { merchant: Merchant },
    /// Patterns of several merchants fired, so the caller defers to a human or the model.
    Ambiguous { merchants: Vec<Merchant> },
    /// No pattern fired.
    Unmatched,
}

/// Case-folds and collapses whitespace; accents, punctuation and digits stay as they came, so
/// `STARBUCKS #04728` keeps its store number (ADR-0008).
pub fn normalize(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Trims a requested name and refuses a blank or over-long one.
pub fn validated_name(requested: &str) -> Result<String, Violation> {
    let name = requested.trim();

    if name.is_empty() {
        return Err(Violation::new("name", "A merchant needs a name."));
    }

    if name.chars().count() > MAX_NAME_CHARS {
        return Err(Violation::new(
            "name",
            format!("A merchant name may be at most {MAX_NAME_CHARS} characters."),
        ));
    }

    Ok(name.to_owned())
}

/// Trims a requested pattern and refuses a blank one or one `regex` cannot compile, so every
/// stored pattern compiles when a transaction is resolved against it.
pub fn validated_pattern(requested: &str) -> Result<String, Violation> {
    let pattern = requested.trim();

    if pattern.is_empty() {
        return Err(Violation::new("pattern", "A pattern needs a regex."));
    }

    compile(pattern)?;

    Ok(pattern.to_owned())
}

/// Resolves `text` against the live patterns. Several patterns of one merchant are one answer;
/// patterns of different merchants are an ambiguity the caller must not guess through.
pub fn resolve(merchants: &[Merchant], patterns: &[Pattern], text: &str) -> Resolution {
    let text = normalize(text);
    let mut fired: Vec<Merchant> = Vec::new();

    for pattern in patterns {
        // A row a person edited by hand can hold a regex this engine rejects; the write path
        // refuses those, and a resolution skips one instead of failing the request.
        let Ok(regex) = compile(&pattern.pattern) else {
            continue;
        };

        if !regex.is_match(&text) {
            continue;
        }

        let Some(merchant) = merchants
            .iter()
            .find(|merchant| merchant.id == pattern.merchant_id)
        else {
            continue;
        };

        if !fired.contains(merchant) {
            fired.push(merchant.clone());
        }
    }

    // Sorted by id, so the answer does not depend on the order the patterns were stored.
    fired.sort_by_key(|merchant| merchant.id);

    match fired.as_slice() {
        [] => Resolution::Unmatched,
        [merchant] => Resolution::Resolved {
            merchant: merchant.clone(),
        },
        _ => Resolution::Ambiguous { merchants: fired },
    }
}

/// The case fold belongs to the pattern, not the text, so a pattern typed in capitals still
/// matches the folded text.
fn compile(pattern: &str) -> Result<regex::Regex, Violation> {
    regex::RegexBuilder::new(pattern)
        .case_insensitive(true)
        .build()
        .map_err(|error| Violation::new("pattern", format!("`{pattern}`: {error}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn starbucks() -> Merchant {
        Merchant::new(1, "Starbucks")
    }

    fn amazon() -> Merchant {
        Merchant::new(2, "Amazon")
    }

    #[test]
    fn the_text_is_case_folded_and_its_whitespace_collapsed() {
        assert_eq!(normalize("  STARBUCKS   #04728 "), "starbucks #04728");
        assert_eq!(normalize("Café\tÜnïcode\n"), "café ünïcode");
    }

    #[test]
    fn normalization_leaves_digits_punctuation_and_accents_alone() {
        assert_eq!(normalize("7-ELEVEN"), "7-eleven");
        assert_eq!(normalize("Pingo Doce, Lda."), "pingo doce, lda.");
    }

    #[test]
    fn a_name_is_trimmed_and_a_blank_or_over_long_one_is_refused() {
        assert_eq!(
            validated_name("  Starbucks ").expect("a name"),
            "Starbucks"
        );

        let blank = validated_name("   ").expect_err("a blank name");
        assert_eq!(blank.field, "name");

        let longest = "é".repeat(MAX_NAME_CHARS);
        assert!(validated_name(&longest).is_ok());

        let over_long = validated_name(&format!("{longest}e")).expect_err("a long name");
        assert_eq!(over_long.field, "name");
    }

    #[test]
    fn a_pattern_is_trimmed_and_a_blank_or_uncompilable_one_is_refused() {
        assert_eq!(
            validated_pattern("  STARBUCKS #\\d+ ").expect("a pattern"),
            "STARBUCKS #\\d+"
        );

        let blank = validated_pattern("   ").expect_err("a blank pattern");
        assert_eq!(blank.field, "pattern");

        let broken = validated_pattern("STARBUCKS (").expect_err("a broken regex");
        assert_eq!(broken.field, "pattern");
    }

    #[test]
    fn one_matching_pattern_resolves_the_merchant() {
        let patterns = [Pattern::new(1, 1, "STARBUCKS #\\d+")];

        assert_eq!(
            resolve(&[starbucks(), amazon()], &patterns, "STARBUCKS #04728 LISBOA"),
            Resolution::Resolved {
                merchant: starbucks()
            }
        );
    }

    #[test]
    fn a_pattern_matches_regardless_of_the_case_it_was_typed_in() {
        let patterns = [Pattern::new(1, 1, "star.?bucks")];

        assert_eq!(
            resolve(&[starbucks()], &patterns, "STARBUCKS"),
            Resolution::Resolved {
                merchant: starbucks()
            }
        );
    }

    #[test]
    fn several_patterns_of_one_merchant_are_not_ambiguous() {
        let patterns = [
            Pattern::new(1, 1, "STARBUCKS"),
            Pattern::new(2, 1, "SBUX"),
        ];

        assert_eq!(
            resolve(&[starbucks()], &patterns, "SBUX STARBUCKS #04728"),
            Resolution::Resolved {
                merchant: starbucks()
            }
        );
    }

    #[test]
    fn patterns_of_two_merchants_defer_as_ambiguous() {
        let patterns = [
            Pattern::new(2, 2, "AMZN"),
            Pattern::new(1, 1, "AMAZON"),
        ];

        assert_eq!(
            resolve(&[starbucks(), amazon()], &patterns, "AMZN Mktp AMAZON EU"),
            Resolution::Ambiguous {
                merchants: vec![starbucks(), amazon()]
            }
        );
    }

    #[test]
    fn no_matching_pattern_is_unmatched() {
        let patterns = [Pattern::new(1, 1, "STARBUCKS")];

        assert_eq!(
            resolve(&[starbucks()], &patterns, "CONTINENTE LISBOA"),
            Resolution::Unmatched
        );
    }

    #[test]
    fn a_pattern_whose_merchant_is_not_live_does_not_count() {
        let patterns = [Pattern::new(1, 1, "STARBUCKS")];

        assert_eq!(resolve(&[], &patterns, "STARBUCKS"), Resolution::Unmatched);
    }

    #[test]
    fn a_stored_pattern_this_version_cannot_compile_is_skipped() {
        let patterns = [Pattern::new(1, 1, "STARBUCKS (")];

        assert_eq!(
            resolve(&[starbucks()], &patterns, "STARBUCKS #04728"),
            Resolution::Unmatched
        );
    }
}
