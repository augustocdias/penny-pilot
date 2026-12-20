//! Transactions (ADR-0002): a typed movement of money against one account. The type sets the
//! sign and the category classifies; an income or expense may split across categories through
//! lines that add up to its amount. Source fields are kept exactly as the source sent them.
//!
//! Amounts are positive minor units (ADR-0012): the type decides the direction, so a client
//! never sends a negative amount.

use chrono::NaiveDate;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::Violation;

/// What a transaction does to the account it names. A transfer is recorded as its two linked
/// legs, so a leg's direction comes from its side rather than from this type (ADR-0002).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransactionType {
    Income,
    Expense,
    Transfer,
}

impl TransactionType {
    /// The code the `transaction_type` column and the JSON body share, so a client reads back
    /// the type it sent.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Income => "income",
            Self::Expense => "expense",
            Self::Transfer => "transfer",
        }
    }

    /// Reads a stored or requested type. A code this version does not know is refused rather
    /// than guessed.
    pub fn parse(stored: &str) -> Result<Self, Violation> {
        match stored {
            "income" => Ok(Self::Income),
            "expense" => Ok(Self::Expense),
            "transfer" => Ok(Self::Transfer),
            other => Err(Violation::new(
                "type",
                format!("Unknown transaction type `{other}`."),
            )),
        }
    }

    /// The sign the type gives an amount. A transfer leg takes its sign from its side, not
    /// from the type.
    pub fn sign(self) -> Option<i8> {
        match self {
            Self::Income => Some(1),
            Self::Expense => Some(-1),
            Self::Transfer => None,
        }
    }
}

impl Serialize for TransactionType {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for TransactionType {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let code = String::deserialize(deserializer)?;

        Self::parse(&code).map_err(serde::de::Error::custom)
    }
}

/// The un-normalized fields a transaction's source provided, stored exactly as received so
/// merchant resolution reads the original text (GLOSSARY: source fields). A manual entry has
/// none.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceFields {
    pub source_transaction_id: Option<String>,
    pub name: Option<String>,
    pub description: Option<String>,
    pub memo: Option<String>,
    pub reference: Option<String>,
}

/// The field names of [`SourceFields`], so the transport can name the same paths when it keeps
/// them out of input normalization.
pub const SOURCE_FIELDS: [&str; 5] = [
    "source_transaction_id",
    "name",
    "description",
    "memo",
    "reference",
];

/// One allocation line of a split: the category it names and its share of the amount.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SplitLine {
    pub category_id: i64,
    pub amount_minor: i64,
}

/// A requested transaction, before it is stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewTransaction {
    pub transaction_type: TransactionType,
    pub amount_minor: i64,
    pub occurred_at: NaiveDate,
    pub account_id: i64,
    pub category_id: Option<i64>,
    pub note: Option<String>,
    /// The merchant the transaction is with. The merchant table lands with #34, so this id is
    /// stored before anything can check it.
    pub merchant_id: Option<i64>,
    pub splits: Vec<SplitLine>,
    pub source: Option<SourceFields>,
}

impl NewTransaction {
    /// Checks every rule that needs no database. A transfer is refused here: the transfer
    /// use-case records its two linked legs (#31), and one bare leg has no direction.
    pub fn validate(self) -> Result<Self, Violation> {
        if self.transaction_type == TransactionType::Transfer {
            return Err(Violation::new(
                "type",
                "A transfer is recorded as its two linked legs, not as one transaction.",
            ));
        }

        validate_amount(self.amount_minor)?;

        if !self.splits.is_empty() {
            if self.category_id.is_some() {
                return Err(Violation::new(
                    "splits",
                    "A split transaction has no category of its own; each split names one.",
                ));
            }

            validate_splits(self.amount_minor, &self.splits)?;
        }

        let note = self
            .note
            .map(|note| note.trim().to_owned())
            .filter(|note| !note.is_empty());

        Ok(Self { note, ..self })
    }

    pub fn into_transaction(self, id: i64) -> Transaction {
        Transaction {
            id,
            transaction_type: self.transaction_type,
            amount_minor: self.amount_minor,
            occurred_at: self.occurred_at,
            account_id: self.account_id,
            category_id: self.category_id,
            note: self.note,
            merchant_id: self.merchant_id,
            splits: self.splits,
            source: self.source,
        }
    }
}

/// An amount is a positive count of minor units; the type gives the sign (ADR-0002).
pub fn validate_amount(amount_minor: i64) -> Result<(), Violation> {
    if amount_minor <= 0 {
        return Err(Violation::new(
            "amount_minor",
            "A transaction amount is positive minor units; the type gives its sign.",
        ));
    }

    Ok(())
}

/// Checks split lines: each holds a positive amount, and together they add up to the
/// transaction amount (GLOSSARY: split).
pub fn validate_splits(amount_minor: i64, splits: &[SplitLine]) -> Result<(), Violation> {
    let mut total = 0i64;
    for split in splits {
        if split.amount_minor <= 0 {
            return Err(Violation::new(
                "splits",
                "Every split amount is positive minor units.",
            ));
        }

        total = total.checked_add(split.amount_minor).ok_or_else(|| {
            Violation::new("splits", "The split amounts are too large to add up.")
        })?;
    }

    if total != amount_minor {
        return Err(Violation::new(
            "splits",
            format!("The splits add up to {total}, not to the transaction amount {amount_minor}."),
        ));
    }

    Ok(())
}

/// Reads the `YYYY-MM-DD` date the API takes. The calendar lives beside the domain type, so
/// every caller reads a date the same way.
pub fn parse_occurred_at(text: &str) -> Result<NaiveDate, Violation> {
    NaiveDate::parse_from_str(text, "%Y-%m-%d")
        .map_err(|_| Violation::new("occurred_at", "A transaction date is `YYYY-MM-DD`."))
}

/// A stored transaction. Soft-deleted rows are filtered out before they reach the domain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Transaction {
    pub id: i64,
    #[serde(rename = "type")]
    pub transaction_type: TransactionType,
    pub amount_minor: i64,
    pub occurred_at: NaiveDate,
    pub account_id: i64,
    pub category_id: Option<i64>,
    pub note: Option<String>,
    pub merchant_id: Option<i64>,
    pub splits: Vec<SplitLine>,
    pub source: Option<SourceFields>,
}

impl Transaction {
    /// The amount with the sign its type gives it, so spending and income need no second
    /// field. A category never decides the sign (ADR-0002).
    pub fn signed_minor(&self) -> Option<i64> {
        self.transaction_type
            .sign()
            .map(|sign| i64::from(sign) * self.amount_minor)
    }
}

/// Spend totals and budgets count income and expense only: a transfer moves money between the
/// user's own accounts, so its legs add nothing (ADR-0002).
pub fn spend_minor(transactions: &[Transaction]) -> i64 {
    transactions
        .iter()
        .filter_map(Transaction::signed_minor)
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, 19).expect("a date")
    }

    fn expense(category_id: Option<i64>) -> NewTransaction {
        NewTransaction {
            transaction_type: TransactionType::Expense,
            amount_minor: 5000,
            occurred_at: date(),
            account_id: 1,
            category_id,
            note: None,
            merchant_id: None,
            splits: Vec::new(),
            source: None,
        }
    }

    fn split(category_id: i64, amount_minor: i64) -> SplitLine {
        SplitLine {
            category_id,
            amount_minor,
        }
    }

    #[test]
    fn the_sign_comes_from_the_type_not_the_category() {
        let categorized = expense(Some(1))
            .validate()
            .expect("a valid expense")
            .into_transaction(1);
        let uncategorized = expense(None)
            .validate()
            .expect("a valid expense")
            .into_transaction(2);
        let income = NewTransaction {
            transaction_type: TransactionType::Income,
            ..expense(Some(1))
        }
        .validate()
        .expect("a valid income")
        .into_transaction(3);

        assert_eq!(categorized.signed_minor(), Some(-5000));
        assert_eq!(uncategorized.signed_minor(), Some(-5000));
        assert_eq!(income.signed_minor(), Some(5000));
    }

    #[test]
    fn an_amount_is_positive_because_the_type_gives_the_sign() {
        for amount_minor in [0, -1, -5000] {
            let transaction = NewTransaction {
                amount_minor,
                ..expense(None)
            };

            assert_eq!(transaction.validate().unwrap_err().field, "amount_minor");
        }
    }

    #[test]
    fn a_transfer_is_not_one_transaction() {
        let transfer = NewTransaction {
            transaction_type: TransactionType::Transfer,
            ..expense(None)
        };

        assert_eq!(transfer.validate().unwrap_err().field, "type");
    }

    #[test]
    fn splits_must_add_up_to_the_transaction_amount() {
        let balanced = NewTransaction {
            splits: vec![split(1, 3000), split(2, 2000)],
            ..expense(None)
        };
        assert!(balanced.validate().is_ok());

        let short = NewTransaction {
            splits: vec![split(1, 3000), split(2, 1000)],
            ..expense(None)
        };
        assert_eq!(short.validate().unwrap_err().field, "splits");

        let long = NewTransaction {
            splits: vec![split(1, 3000), split(2, 3000)],
            ..expense(None)
        };
        assert_eq!(long.validate().unwrap_err().field, "splits");
    }

    #[test]
    fn a_split_transaction_names_no_category_of_its_own() {
        let both = NewTransaction {
            category_id: Some(1),
            splits: vec![split(2, 5000)],
            ..expense(None)
        };

        assert_eq!(both.validate().unwrap_err().field, "splits");
    }

    #[test]
    fn a_split_amount_is_positive() {
        let zero = NewTransaction {
            splits: vec![split(1, 5000), split(2, 0)],
            ..expense(None)
        };

        assert_eq!(zero.validate().unwrap_err().field, "splits");
    }

    #[test]
    fn a_stored_type_reads_back_what_it_wrote_and_an_unknown_one_is_refused() {
        for transaction_type in [
            TransactionType::Income,
            TransactionType::Expense,
            TransactionType::Transfer,
        ] {
            assert_eq!(
                TransactionType::parse(transaction_type.as_str()).expect("a known type"),
                transaction_type
            );
        }

        assert_eq!(TransactionType::parse("gift").unwrap_err().field, "type");
        assert_eq!(TransactionType::Transfer.sign(), None);
    }

    #[test]
    fn a_blank_note_is_stored_as_none_and_another_is_trimmed() {
        let blank = NewTransaction {
            note: Some("   ".to_owned()),
            ..expense(None)
        }
        .validate()
        .expect("a valid expense");
        let padded = NewTransaction {
            note: Some("  Lunch ".to_owned()),
            ..expense(None)
        }
        .validate()
        .expect("a valid expense");

        assert_eq!(blank.note, None);
        assert_eq!(padded.note.as_deref(), Some("Lunch"));
    }

    #[test]
    fn a_date_is_the_api_calendar_day() {
        assert_eq!(parse_occurred_at("2026-12-19"), Ok(date()));
        assert_eq!(
            parse_occurred_at("2026-02-30").unwrap_err().field,
            "occurred_at"
        );
        assert_eq!(
            parse_occurred_at("19/12/2026").unwrap_err().field,
            "occurred_at"
        );
    }

    #[test]
    fn transfer_legs_add_nothing_to_spend() {
        let spending = expense(Some(1))
            .validate()
            .expect("a valid expense")
            .into_transaction(1);
        let earning = NewTransaction {
            transaction_type: TransactionType::Income,
            amount_minor: 250_000,
            ..expense(Some(1))
        }
        .validate()
        .expect("a valid income")
        .into_transaction(2);
        let leg = |id: i64, account_id: i64| Transaction {
            id,
            account_id,
            transaction_type: TransactionType::Transfer,
            ..spending.clone()
        };

        let entries = vec![spending.clone(), earning, leg(3, 1), leg(4, 2)];

        assert_eq!(spend_minor(&entries), 245_000);
    }
}
