//! Transfers (ADR-0002): one movement of money between two of the user's own accounts,
//! recorded as two linked legs — a debit in the source account and a credit in the
//! destination. A transfer has no category, so its legs never count as spending or budgets.
//!
//! One leg may be **pending** when only one side is known: the transfer then exists with a
//! single leg until the counterpart transaction arrives, matched by amount, date and account,
//! or named by hand. A transfer is complete only when both legs are present.
//!
//! Amounts are positive minor units per side (ADR-0012); the side gives the direction. A
//! cross-currency transfer records the amount that lands in the destination and the manual
//! rate it used, for that transfer only (ADR-0001).

use chrono::NaiveDate;
use laravel_currency::Currency;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::Violation;
use crate::transactions::{Transaction, TransactionType};

/// The side of a transfer a leg sits on: the source pays, the destination receives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Source,
    Destination,
}

impl Side {
    /// The code the JSON body and the `pending` field share.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Source => "source",
            Self::Destination => "destination",
        }
    }

    /// Reads a requested side. A code this version does not know is refused rather than
    /// guessed.
    pub fn parse(requested: &str) -> Result<Self, Violation> {
        match requested {
            "source" => Ok(Self::Source),
            "destination" => Ok(Self::Destination),
            other => Err(Violation::new(
                "pending",
                format!("Unknown transfer side `{other}`."),
            )),
        }
    }

    /// The type a counterpart on this side cannot carry: money leaves on the source side and
    /// arrives on the destination, so a transaction typed the other way is a different entry.
    pub fn contradicting_type(self) -> TransactionType {
        match self {
            Self::Source => TransactionType::Income,
            Self::Destination => TransactionType::Expense,
        }
    }

    /// Whether a transaction typed `transaction_type` moves money the wrong way for this side.
    pub fn contradicts(self, transaction_type: TransactionType) -> bool {
        self.contradicting_type() == transaction_type
    }
}

impl Serialize for Side {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Side {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let code = String::deserialize(deserializer)?;

        Self::parse(&code).map_err(serde::de::Error::custom)
    }
}

/// What lands in one account: the account that holds the leg and the amount that moves there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Leg {
    pub account_id: i64,
    pub amount_minor: i64,
}

/// A requested transfer, before it is stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewTransfer {
    pub occurred_at: NaiveDate,
    pub source_account_id: i64,
    pub dest_account_id: i64,
    pub source_amount_minor: i64,
    /// What lands in the destination account. It is required when the two accounts hold
    /// different currencies, and otherwise defaults to the source amount.
    pub dest_amount_minor: Option<i64>,
    /// The manual rate a cross-currency transfer used, kept as typed.
    pub rate: Option<String>,
    pub fee_minor: Option<i64>,
    /// The side that has no leg yet; `None` records both legs now.
    pub pending: Option<Side>,
}

impl NewTransfer {
    /// Checks every rule that needs no database, given the two accounts' currencies. Both
    /// accounts always exist by the time this runs, so a bad currency pair is a request error
    /// and never a failed write.
    pub fn validate(
        self,
        source_currency: &Currency,
        dest_currency: &Currency,
    ) -> Result<Self, Violation> {
        if self.source_account_id == self.dest_account_id {
            return Err(Violation::new(
                "dest_account_id",
                "A transfer moves money between two different accounts.",
            ));
        }

        validate_side_amount("source_amount_minor", self.source_amount_minor)?;

        let rate = self
            .rate
            .as_deref()
            .map(validated_rate)
            .transpose()
            .map_err(|error| Violation::new("rate", error))?;

        // A zero fee is no fee, so a client that always sends the field is not refused.
        let fee_minor = self.fee_minor.filter(|fee_minor| *fee_minor != 0);

        if source_currency == dest_currency {
            if rate.is_some() {
                return Err(Violation::new(
                    "rate",
                    "A transfer between accounts of one currency records no rate.",
                ));
            }

            if self
                .dest_amount_minor
                .is_some_and(|amount| amount != self.source_amount_minor)
            {
                return Err(Violation::new(
                    "dest_amount_minor",
                    "A transfer within one currency moves the same amount on both sides.",
                ));
            }

            if fee_minor.is_some() {
                return Err(Violation::new(
                    "fee_minor",
                    "Only a cross-currency transfer records a fee.",
                ));
            }

            return Ok(Self {
                dest_amount_minor: Some(self.source_amount_minor),
                fee_minor,
                ..self
            });
        }

        let dest_amount_minor = self.dest_amount_minor.ok_or_else(|| {
            Violation::new(
                "dest_amount_minor",
                "A cross-currency transfer names the amount that lands in the destination account.",
            )
        })?;
        validate_side_amount("dest_amount_minor", dest_amount_minor)?;

        let rate = rate.ok_or_else(|| {
            Violation::new(
                "rate",
                "A cross-currency transfer records the manual rate it used.",
            )
        })?;

        if let Some(fee_minor) = fee_minor {
            validate_side_amount("fee_minor", fee_minor)?;
        }

        Ok(Self {
            dest_amount_minor: Some(dest_amount_minor),
            rate: Some(rate),
            fee_minor,
            ..self
        })
    }

    /// The amount that moves on one side. A validated request knows both sides.
    pub fn amount(&self, side: Side) -> i64 {
        match side {
            Side::Source => self.source_amount_minor,
            Side::Destination => self.dest_amount_minor.unwrap_or(self.source_amount_minor),
        }
    }

    pub fn account(&self, side: Side) -> i64 {
        match side {
            Side::Source => self.source_account_id,
            Side::Destination => self.dest_account_id,
        }
    }

    /// The leg one side records, with its account and the amount that moves there.
    pub fn leg(&self, side: Side) -> Leg {
        Leg {
            account_id: self.account(side),
            amount_minor: self.amount(side),
        }
    }

    /// The sides this request records a leg for now: both, unless one is pending. The pending
    /// side waits for its counterpart transaction.
    pub fn recorded_sides(&self) -> Vec<Side> {
        [Side::Source, Side::Destination]
            .into_iter()
            .filter(|side| Some(*side) != self.pending)
            .collect()
    }
}

/// A stored transfer with whatever legs it has. A null leg link holds the pending side, so a
/// transfer is complete only when both legs are present (ADR-0002). The two amounts are the
/// plan the transfer was created with, so a pending leg still knows what to match.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Transfer {
    pub id: i64,
    pub occurred_at: NaiveDate,
    pub source_account_id: i64,
    pub dest_account_id: i64,
    pub source_amount_minor: i64,
    pub dest_amount_minor: i64,
    pub source_leg: Option<Transaction>,
    pub dest_leg: Option<Transaction>,
    pub rate: Option<String>,
    pub fee_minor: Option<i64>,
}

impl Transfer {
    /// Both sides are recorded. A transfer that still waits for its counterpart is not
    /// complete, and refuses a second fill.
    pub fn is_complete(&self) -> bool {
        self.source_leg.is_some() && self.dest_leg.is_some()
    }

    /// The side still waiting for its counterpart. A stored transfer always has one leg, so
    /// `None` means both are present.
    pub fn pending(&self) -> Option<Side> {
        match (self.source_leg.is_some(), self.dest_leg.is_some()) {
            (true, false) => Some(Side::Destination),
            (false, true) => Some(Side::Source),
            _ => None,
        }
    }

    pub fn amount(&self, side: Side) -> i64 {
        match side {
            Side::Source => self.source_amount_minor,
            Side::Destination => self.dest_amount_minor,
        }
    }

    pub fn account(&self, side: Side) -> i64 {
        match side {
            Side::Source => self.source_account_id,
            Side::Destination => self.dest_account_id,
        }
    }
}

/// One side's amount is a positive count of minor units; the side gives the direction.
fn validate_side_amount(field: &'static str, amount_minor: i64) -> Result<(), Violation> {
    if amount_minor <= 0 {
        return Err(Violation::new(
            field,
            "A transfer amount is positive minor units; the side gives its direction.",
        ));
    }

    Ok(())
}

/// A manual rate is a positive decimal kept exactly as typed, so the number the user recorded
/// is the number they read back. Anything else — a float spelling, a zero or a word — is
/// refused rather than guessed.
fn validated_rate(rate: &str) -> Result<String, String> {
    let rate = rate.trim();
    let mut parts = rate.split('.');
    let whole = parts.next().unwrap_or_default();
    let fraction = parts.next();

    let decimal = parts.next().is_none()
        && is_digits(whole)
        && fraction.is_none_or(is_digits)
        && rate
            .parse::<f64>()
            .is_ok_and(|value| value.is_finite() && value > 0.0);

    if !decimal {
        return Err(format!(
            "A transfer rate is a positive decimal, not `{rate}`."
        ));
    }

    Ok(rate.to_owned())
}

/// One side of a decimal: at least one ASCII digit and nothing else.
fn is_digits(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|character| character.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transactions::TransactionType;

    fn date() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, 19).expect("a date")
    }

    fn currency(code: &str) -> Currency {
        Currency::of(code).expect("a known currency")
    }

    fn euro() -> Currency {
        currency("EUR")
    }

    fn same_currency() -> NewTransfer {
        NewTransfer {
            occurred_at: date(),
            source_account_id: 1,
            dest_account_id: 2,
            source_amount_minor: 10_000,
            dest_amount_minor: None,
            rate: None,
            fee_minor: None,
            pending: None,
        }
    }

    fn cross_currency() -> NewTransfer {
        NewTransfer {
            dest_amount_minor: Some(9_200),
            rate: Some("0.92".to_owned()),
            ..same_currency()
        }
    }

    fn leg(side: Side) -> Transaction {
        Transaction {
            id: match side {
                Side::Source => 11,
                Side::Destination => 12,
            },
            transaction_type: TransactionType::Transfer,
            amount_minor: 10_000,
            occurred_at: date(),
            account_id: 1,
            category_id: None,
            note: None,
            merchant_id: None,
            splits: Vec::new(),
            source: None,
        }
    }

    fn stored(source_leg: Option<Transaction>, dest_leg: Option<Transaction>) -> Transfer {
        Transfer {
            id: 7,
            occurred_at: date(),
            source_account_id: 1,
            dest_account_id: 2,
            source_amount_minor: 10_000,
            dest_amount_minor: 10_000,
            source_leg,
            dest_leg,
            rate: None,
            fee_minor: None,
        }
    }

    #[test]
    fn a_transfer_within_one_currency_moves_the_same_amount_on_both_sides() {
        let transfer = same_currency()
            .validate(&euro(), &euro())
            .expect("a same-currency transfer");

        assert_eq!(transfer.amount(Side::Source), 10_000);
        assert_eq!(transfer.amount(Side::Destination), 10_000);
        assert_eq!(
            transfer.leg(Side::Destination),
            Leg {
                account_id: 2,
                amount_minor: 10_000,
            }
        );

        let restated = NewTransfer {
            dest_amount_minor: Some(10_000),
            ..same_currency()
        };
        assert!(restated.validate(&euro(), &euro()).is_ok());

        let unequal = NewTransfer {
            dest_amount_minor: Some(9_999),
            ..same_currency()
        };
        assert_eq!(
            unequal.validate(&euro(), &euro()).unwrap_err().field,
            "dest_amount_minor"
        );
    }

    #[test]
    fn a_transfer_moves_money_between_two_different_accounts() {
        let itself = NewTransfer {
            dest_account_id: 1,
            ..same_currency()
        };

        assert_eq!(
            itself.validate(&euro(), &euro()).unwrap_err().field,
            "dest_account_id"
        );
    }

    #[test]
    fn an_amount_is_positive_on_each_side() {
        for amount_minor in [0, -1, -10_000] {
            let request = NewTransfer {
                source_amount_minor: amount_minor,
                ..same_currency()
            };

            assert_eq!(
                request.validate(&euro(), &euro()).unwrap_err().field,
                "source_amount_minor"
            );
        }

        let dest = NewTransfer {
            dest_amount_minor: Some(0),
            ..cross_currency()
        };
        assert_eq!(
            dest.validate(&euro(), &currency("USD")).unwrap_err().field,
            "dest_amount_minor"
        );
    }

    #[test]
    fn a_cross_currency_transfer_records_the_amount_that_lands_and_the_rate() {
        let transfer = cross_currency()
            .validate(&euro(), &currency("USD"))
            .expect("a cross-currency transfer");

        assert_eq!(transfer.amount(Side::Source), 10_000);
        assert_eq!(transfer.amount(Side::Destination), 9_200);
        assert_eq!(transfer.rate.as_deref(), Some("0.92"));

        let no_rate = NewTransfer {
            rate: None,
            ..cross_currency()
        };
        assert_eq!(
            no_rate
                .validate(&euro(), &currency("USD"))
                .unwrap_err()
                .field,
            "rate"
        );

        let no_dest_amount = NewTransfer {
            dest_amount_minor: None,
            ..cross_currency()
        };
        assert_eq!(
            no_dest_amount
                .validate(&euro(), &currency("USD"))
                .unwrap_err()
                .field,
            "dest_amount_minor"
        );
    }

    #[test]
    fn a_cross_currency_transfer_may_record_a_fee() {
        let refunded = NewTransfer {
            fee_minor: Some(150),
            ..cross_currency()
        }
        .validate(&euro(), &currency("USD"))
        .expect("a cross-currency transfer with a fee");
        assert_eq!(refunded.fee_minor, Some(150));

        let zero = NewTransfer {
            fee_minor: Some(0),
            ..cross_currency()
        }
        .validate(&euro(), &currency("USD"))
        .expect("a zero fee is no fee");
        assert_eq!(zero.fee_minor, None);

        let within_one_currency = NewTransfer {
            fee_minor: Some(0),
            ..same_currency()
        }
        .validate(&euro(), &euro())
        .expect("a zero fee is no fee here either");
        assert_eq!(within_one_currency.fee_minor, None);
    }

    #[test]
    fn a_transfer_within_one_currency_records_no_rate_and_no_fee() {
        let rate = NewTransfer {
            rate: Some("1".to_owned()),
            ..same_currency()
        };
        assert_eq!(rate.validate(&euro(), &euro()).unwrap_err().field, "rate");

        let fee = NewTransfer {
            fee_minor: Some(100),
            ..same_currency()
        };
        assert_eq!(
            fee.validate(&euro(), &euro()).unwrap_err().field,
            "fee_minor"
        );
    }

    #[test]
    fn a_rate_is_a_positive_decimal_kept_as_typed() {
        let kept = NewTransfer {
            rate: Some("  0.9187  ".to_owned()),
            ..cross_currency()
        }
        .validate(&euro(), &currency("USD"))
        .expect("a rate with surrounding spaces");

        assert_eq!(kept.rate.as_deref(), Some("0.9187"));

        for refused in ["0", "0.0", "1.", ".92", "-1", "abc", "", "1e3"] {
            let request = NewTransfer {
                rate: Some(refused.to_owned()),
                ..cross_currency()
            };

            assert_eq!(
                request
                    .validate(&euro(), &currency("USD"))
                    .unwrap_err()
                    .field,
                "rate",
                "the rate `{refused}` is not a positive decimal"
            );
        }
    }

    #[test]
    fn a_pending_transfer_records_only_the_side_that_is_known() {
        let source_only = NewTransfer {
            pending: Some(Side::Destination),
            ..same_currency()
        };
        let dest_only = NewTransfer {
            pending: Some(Side::Source),
            ..same_currency()
        };

        assert_eq!(source_only.recorded_sides(), vec![Side::Source]);
        assert_eq!(dest_only.recorded_sides(), vec![Side::Destination]);
        assert_eq!(
            same_currency().recorded_sides(),
            vec![Side::Source, Side::Destination]
        );
    }

    #[test]
    fn a_transfer_is_complete_only_when_both_legs_are_present() {
        let pending = stored(Some(leg(Side::Source)), None);

        assert!(!pending.is_complete());
        assert_eq!(pending.pending(), Some(Side::Destination));
        assert!(stored(Some(leg(Side::Source)), Some(leg(Side::Destination))).is_complete());
        assert_eq!(
            stored(None, Some(leg(Side::Destination))).pending(),
            Some(Side::Source)
        );
    }

    #[test]
    fn a_stored_side_reads_back_what_it_wrote_and_an_unknown_one_is_refused() {
        for side in [Side::Source, Side::Destination] {
            assert_eq!(Side::parse(side.as_str()).expect("a known side"), side);
        }

        assert_eq!(Side::parse("middle").unwrap_err().field, "pending");
    }

    #[test]
    fn a_counterpart_typed_against_its_side_moves_money_the_wrong_way() {
        assert!(Side::Destination.contradicts(TransactionType::Expense));
        assert!(Side::Source.contradicts(TransactionType::Income));

        assert!(!Side::Destination.contradicts(TransactionType::Income));
        assert!(!Side::Source.contradicts(TransactionType::Expense));
    }
}
