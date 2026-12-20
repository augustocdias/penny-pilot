//! Scheduled transaction use-cases shared by the HTTP handlers and, later, the MCP tools
//! (ADR-0013). A rule is only read for its projection; no use-case posts a transaction.

use chrono::NaiveDate;
use laravel_currency::Currency;
use penny_pilot_core::Violation;
use penny_pilot_core::scheduled::{self, NewRule, Rule, Upcoming};
use penny_pilot_persistence::categories::Categories;
use penny_pilot_persistence::scheduled::ScheduledTransactions;

use crate::error::ApiError;

pub async fn list() -> laravel::Result<Vec<Rule>> {
    ScheduledTransactions.list().await
}

pub async fn find(id: i64) -> Result<Rule, ApiError> {
    ScheduledTransactions
        .find(id)
        .await?
        .ok_or(ApiError::Missing)
}

/// Stores a rule that names a live category. Nothing else is checked: a rule commits spend for a
/// budget, and no account is involved until the real transaction is entered.
pub async fn create(rule: NewRule) -> Result<Rule, ApiError> {
    if Categories.find(rule.category_id).await?.is_none() {
        return Err(ApiError::invalid(Violation::new(
            "category_id",
            format!("No category has id {}.", rule.category_id),
        )));
    }

    Ok(ScheduledTransactions.create(&rule).await?)
}

pub async fn remove(id: i64) -> Result<(), ApiError> {
    if ScheduledTransactions.delete(id).await? {
        return Ok(());
    }

    Err(ApiError::Missing)
}

/// Every date the rules project from `from` through `to`, both included, in one currency when
/// the caller names it.
pub async fn upcoming(
    from: NaiveDate,
    to: NaiveDate,
    currency: Option<Currency>,
) -> Result<Upcoming, ApiError> {
    let rules = ScheduledTransactions.list().await?;
    let occurrences = scheduled::upcoming(&rules, from, to).map_err(ApiError::invalid)?;
    let occurrences = occurrences
        .into_iter()
        .filter(|occurrence| currency.is_none_or(|currency| occurrence.currency == currency))
        .collect();

    Ok(Upcoming {
        from,
        to,
        currency,
        occurrences,
    })
}
