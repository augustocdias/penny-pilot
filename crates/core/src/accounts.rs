//! Accounts (ADR-0001): a named place that holds money, with a type and exactly one currency.
//! Amounts are `i64` minor units and inherit the account's currency (ADR-0012), so no amount
//! is ever converted or summed across currencies.

use laravel_currency::{Currency, Money};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::Error;

/// The longest name the API accepts, in characters. SQLite stores the column as TEXT and
/// enforces no length, so this rule is the only cap.
pub const MAX_NAME_CHARS: usize = 255;

/// The last day a statement cycle may close or fall due.
pub const MAX_STATEMENT_DAY: u8 = 31;

/// A rule a requested account breaks, with the request field it belongs to, so the transport
/// can answer 422 with that field keyed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct Violation {
    pub field: &'static str,
    pub message: String,
}

impl Violation {
    pub fn new(field: &'static str, message: impl Into<String>) -> Self {
        Self {
            field,
            message: message.into(),
        }
    }
}

impl From<Violation> for Error {
    fn from(violation: Violation) -> Self {
        Self::Invalid(violation.message)
    }
}

/// The kinds of account v1 supports. A credit card is the only one with a statement cycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountType {
    Checking,
    CreditCard,
    Investment,
}

impl AccountType {
    /// The code the `account_type` column and the JSON body share, so a client reads back the
    /// type it sent.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Checking => "checking",
            Self::CreditCard => "credit_card",
            Self::Investment => "investment",
        }
    }

    /// Reads a stored or requested type. A code this version does not know is refused rather
    /// than guessed.
    pub fn parse(stored: &str) -> Result<Self, Violation> {
        match stored {
            "checking" => Ok(Self::Checking),
            "credit_card" => Ok(Self::CreditCard),
            "investment" => Ok(Self::Investment),
            other => Err(Violation::new(
                "type",
                format!("Unknown account type `{other}`."),
            )),
        }
    }
}

impl Serialize for AccountType {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for AccountType {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let code = String::deserialize(deserializer)?;

        Self::parse(&code).map_err(serde::de::Error::custom)
    }
}

/// A requested account, before it is stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewAccount {
    pub name: String,
    pub account_type: AccountType,
    pub currency: Currency,
    pub statement_closing_day: Option<u8>,
    pub statement_due_day: Option<u8>,
}

impl NewAccount {
    /// Trims the name and checks the statement days against the type, so every stored account
    /// satisfies the same rules. The read path runs it too, so a hand-edited row cannot be
    /// served as a valid account.
    pub fn validate(self) -> Result<Self, Violation> {
        let name = validated_name(&self.name)?;
        validate_statement_days(
            self.account_type,
            self.statement_closing_day,
            self.statement_due_day,
        )?;

        Ok(Self { name, ..self })
    }

    pub fn into_account(self, id: i64) -> Account {
        Account::new(
            id,
            self.name,
            self.account_type,
            self.currency,
            self.statement_closing_day,
            self.statement_due_day,
        )
    }
}

/// A stored account. Soft-deleted rows are filtered out before they reach the domain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Account {
    pub id: i64,
    pub name: String,
    #[serde(rename = "type")]
    pub account_type: AccountType,
    pub currency: Currency,
    pub statement_closing_day: Option<u8>,
    pub statement_due_day: Option<u8>,
}

impl Account {
    pub fn new(
        id: i64,
        name: impl Into<String>,
        account_type: AccountType,
        currency: Currency,
        statement_closing_day: Option<u8>,
        statement_due_day: Option<u8>,
    ) -> Self {
        Self {
            id,
            name: name.into(),
            account_type,
            currency,
            statement_closing_day,
            statement_due_day,
        }
    }

    /// An amount in the account's own currency. Money refuses to mix currencies, which keeps
    /// reporting per-currency.
    pub fn money(&self, minor: i64) -> Money {
        Money::of_minor(minor, self.currency)
            .expect("an i64 count of minor units is always a valid amount")
    }

    /// Re-checks a row that came from the database and returns it with the name spelling its
    /// rules require, so a hand-edited row cannot be served as a valid account.
    pub fn validate(self) -> Result<Self, Violation> {
        let validated = NewAccount {
            name: self.name,
            account_type: self.account_type,
            currency: self.currency,
            statement_closing_day: self.statement_closing_day,
            statement_due_day: self.statement_due_day,
        }
        .validate()?;

        Ok(Self {
            name: validated.name,
            ..self
        })
    }
}

/// Trims a requested name and refuses a blank or over-long one.
pub fn validated_name(requested: &str) -> Result<String, Violation> {
    let name = requested.trim();

    if name.is_empty() {
        return Err(Violation::new("name", "An account needs a name."));
    }

    if name.chars().count() > MAX_NAME_CHARS {
        return Err(Violation::new(
            "name",
            format!("An account name may be at most {MAX_NAME_CHARS} characters."),
        ));
    }

    Ok(name.to_owned())
}

/// A credit card carries both statement days; every other type carries neither.
pub fn validate_statement_days(
    account_type: AccountType,
    closing_day: Option<u8>,
    due_day: Option<u8>,
) -> Result<(), Violation> {
    if account_type != AccountType::CreditCard {
        if closing_day.is_some() || due_day.is_some() {
            return Err(Violation::new(
                "statement_closing_day",
                "Only a credit-card account has statement days.",
            ));
        }

        return Ok(());
    }

    let closing_day = closing_day.ok_or_else(|| {
        Violation::new(
            "statement_closing_day",
            "A credit-card account needs a statement closing day.",
        )
    })?;
    let due_day = due_day.ok_or_else(|| {
        Violation::new(
            "statement_due_day",
            "A credit-card account needs a statement due day.",
        )
    })?;

    for (field, day) in [
        ("statement_closing_day", closing_day),
        ("statement_due_day", due_day),
    ] {
        if !(1..=MAX_STATEMENT_DAY).contains(&day) {
            return Err(Violation::new(
                field,
                format!("A statement day is between 1 and {MAX_STATEMENT_DAY}, not {day}."),
            ));
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn currency(code: &str) -> Currency {
        Currency::of(code).expect("a known currency")
    }

    fn credit_card(closing: Option<u8>, due: Option<u8>) -> NewAccount {
        NewAccount {
            name: "Visa".to_owned(),
            account_type: AccountType::CreditCard,
            currency: currency("EUR"),
            statement_closing_day: closing,
            statement_due_day: due,
        }
    }

    fn checking() -> NewAccount {
        NewAccount {
            name: "Everyday".to_owned(),
            account_type: AccountType::Checking,
            currency: currency("EUR"),
            statement_closing_day: None,
            statement_due_day: None,
        }
    }

    #[test]
    fn a_name_is_trimmed_and_a_blank_name_is_refused() {
        assert_eq!(validated_name("  Everyday ").expect("a name"), "Everyday");
        assert!(validated_name("   ").is_err());
    }

    #[test]
    fn a_name_is_capped_at_the_255_characters_the_column_holds() {
        // Two-byte characters, so a byte cap would refuse the longest legal name.
        let longest = "é".repeat(MAX_NAME_CHARS);
        assert!(validated_name(&longest).is_ok());
        assert!(validated_name(&format!("{longest}e")).is_err());
    }

    #[test]
    fn a_credit_card_keeps_its_statement_days() {
        let account = credit_card(Some(5), Some(20))
            .validate()
            .expect("a credit card");

        assert_eq!(account.statement_closing_day, Some(5));
        assert_eq!(account.statement_due_day, Some(20));
    }

    #[test]
    fn a_credit_card_needs_both_statement_days() {
        assert!(credit_card(None, Some(20)).validate().is_err());
        assert!(credit_card(Some(5), None).validate().is_err());
    }

    #[test]
    fn a_statement_day_is_between_1_and_31() {
        assert!(credit_card(Some(1), Some(31)).validate().is_ok());
        assert!(credit_card(Some(0), Some(20)).validate().is_err());
        assert!(credit_card(Some(5), Some(32)).validate().is_err());
    }

    #[test]
    fn only_a_credit_card_has_statement_days() {
        let account = NewAccount {
            statement_closing_day: Some(5),
            ..checking()
        };

        assert!(account.validate().is_err());
        assert!(checking().validate().is_ok());
    }

    #[test]
    fn a_broken_rule_names_the_request_field() {
        assert_eq!(
            credit_card(None, Some(20)).validate().unwrap_err().field,
            "statement_closing_day"
        );
        assert_eq!(
            credit_card(Some(5), None).validate().unwrap_err().field,
            "statement_due_day"
        );
        assert_eq!(
            credit_card(Some(0), Some(20)).validate().unwrap_err().field,
            "statement_closing_day"
        );
        assert_eq!(validated_name("   ").unwrap_err().field, "name");
        assert_eq!(AccountType::parse("savings").unwrap_err().field, "type");
    }

    #[test]
    fn a_stored_type_reads_back_what_it_wrote() {
        for account_type in [
            AccountType::Checking,
            AccountType::CreditCard,
            AccountType::Investment,
        ] {
            assert_eq!(
                AccountType::parse(account_type.as_str()).expect("a known type"),
                account_type
            );
        }

        assert!(AccountType::parse("savings").is_err());
    }

    #[test]
    fn a_stored_row_is_served_with_its_name_trimmed() {
        let account = Account::new(
            1,
            "  Visa ",
            AccountType::CreditCard,
            currency("EUR"),
            Some(5),
            Some(20),
        );

        assert_eq!(account.validate().expect("a valid row").name, "Visa");
    }

    #[test]
    fn money_uses_the_accounts_currency() {
        let account = Account::new(
            1,
            "Everyday",
            AccountType::Checking,
            currency("EUR"),
            None,
            None,
        );

        let money = account.money(4999);
        assert_eq!(money.amount, 4999);
        assert_eq!(money.currency.code(), "EUR");
    }

    #[test]
    fn amounts_from_two_currencies_never_add() {
        let euro = Account::new(
            1,
            "Everyday",
            AccountType::Checking,
            currency("EUR"),
            None,
            None,
        );
        let yen = Account::new(
            2,
            "Tokyo",
            AccountType::Investment,
            currency("JPY"),
            None,
            None,
        );

        assert!(euro.money(1000).add(yen.money(1000)).is_err());
    }

    #[test]
    fn a_stored_row_that_breaks_a_rule_is_refused() {
        let account = Account::new(
            1,
            "Visa",
            AccountType::CreditCard,
            currency("EUR"),
            Some(5),
            None,
        );

        assert!(account.validate().is_err());
    }
}
