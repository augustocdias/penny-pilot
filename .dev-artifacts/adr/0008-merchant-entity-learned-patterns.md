# Merchants are entities resolved by learned patterns, not derived strings

Raw transaction text is resolved to a **Merchant** — a stored entity (id + canonical name) — through learned **merchant patterns** (regexes in a separate table keyed to a merchant id), not through aggressive string normalization. Normalization is deliberately light (case-fold + collapse whitespace; accents, punctuation and digits left alone). When no pattern matches, the model researches the web inside the async categorization job and, only when confident, creates the merchant plus a pattern; otherwise the transaction stays in the review queue. The word "alias" is retired: a noisy variant is just another pattern, and the canonical name lives on the Merchant.

## Considered Options

- **Derived string** — Merchant is just the normalized raw string; rules key on it. Rejected: no stable identity to rename, or to hang several patterns off; a merchant like "7-Eleven" couldn't exist independently of how it was spelled.
- **Aggressive normalization** — strip digits/punctuation and treat the result as the merchant. Rejected: mangles brand-significant digits (7-Eleven, CVS 24) and cannot distinguish store-reference digits from brand digits.
- **Entity + learned patterns (chosen)** — Merchant is an entity; patterns resolve raw text to it; a human or the model teaches the patterns.

## Consequences

- Past transactions keep their resolved merchant even when a pattern is later repointed: only new transactions follow an edited pattern (re-resolution is manual).
- An ambiguous match — several patterns fire — defers to a human or the model rather than guessing.
- The merchant→category rule (from #5) is a separate lookup keyed on the merchant id: a pattern resolves the merchant, and the rule supplies the category.
