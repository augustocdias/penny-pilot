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
    live_category(rule.category_id).await?;

    Ok(ScheduledTransactions.create(&rule).await?)
}

/// Replaces a rule, so its amount, rhythm or next date can follow the real payments. Advancing
/// `next_date` is what stops an occurrence being projected once it was logged.
pub async fn replace(id: i64, rule: NewRule) -> Result<Rule, ApiError> {
    if ScheduledTransactions.find(id).await?.is_none() {
        return Err(ApiError::Missing);
    }

    live_category(rule.category_id).await?;

    if !ScheduledTransactions.replace(id, &rule).await? {
        return Err(ApiError::Missing);
    }

    Ok(rule.into_rule(id))
}

pub async fn remove(id: i64) -> Result<(), ApiError> {
    if ScheduledTransactions.find(id).await?.is_none() {
        return Err(ApiError::Missing);
    }

    ScheduledTransactions.soft_delete(id).await?;

    Ok(())
}

/// Every date the rules project from `from` through `to`, both included, in one currency when
/// the caller names it.
pub async fn upcoming(
    from: NaiveDate,
    to: NaiveDate,
    currency: Option<Currency>,
) -> Result<Upcoming, ApiError> {
    let rules = in_currency(ScheduledTransactions.list().await?, currency);
    let occurrences = scheduled::upcoming(&rules, from, to).map_err(ApiError::invalid)?;

    Ok(Upcoming {
        from,
        to,
        currency,
        occurrences,
    })
}

/// The rules of one currency, or every rule when none is named. Filtering before the projection
/// keeps another currency's dates out of the list, and out of what it costs to build.
pub fn in_currency(rules: Vec<Rule>, currency: Option<Currency>) -> Vec<Rule> {
    rules
        .into_iter()
        .filter(|rule| currency.is_none_or(|currency| rule.currency == currency))
        .collect()
}

async fn live_category(id: i64) -> Result<(), ApiError> {
    if Categories.find(id).await?.is_none() {
        return Err(ApiError::invalid(Violation::new(
            "category_id",
            format!("No category has id {id}."),
        )));
    }

    Ok(())
}
