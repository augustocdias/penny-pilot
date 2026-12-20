//! The weekly insight use-case, shared by the HTTP handler and, later, the MCP tool (ADR-0013).
//! It reads what is stored and returns the picture; nothing is written.

use chrono::{Days, NaiveDate};
use laravel_currency::Currency;
use penny_pilot_core::budgets::Period;
use penny_pilot_core::insights::{self, Insight};
use penny_pilot_core::spend::expenses;
use penny_pilot_persistence::accounts::Accounts;
use penny_pilot_persistence::budgets::Budgets;
use penny_pilot_persistence::categories::Categories;
use penny_pilot_persistence::transactions::Transactions;

use crate::error::ApiError;

/// The week ending on `as_of`, the categories it went to, the targets the month went past and the
/// month so far beside the same days of the month before, for one currency. Without a day the week
/// ends today, the UTC day the transactions are dated with.
pub async fn weekly(
    currency: Currency,
    as_of: Option<NaiveDate>,
    rollover: bool,
) -> Result<Insight, ApiError> {
    let as_of = as_of.unwrap_or_else(|| chrono::Utc::now().date_naive());
    let categories = Categories.list().await?;
    let budgets = Budgets.list(currency.code()).await?;
    let accounts = Accounts.list().await?;

    // A rollover view reads every month back to the first target stored, as the budget view does,
    // and the trailing week plus the month it is compared with still reach into the month before.
    let month_before = Period::of(as_of).previous().first_day();
    let from = match budgets.iter().map(|budget| budget.period).min() {
        Some(first) if rollover => first.first_day().min(month_before),
        _ => month_before,
    };
    let until = as_of
        .checked_add_days(Days::new(1))
        .unwrap_or(NaiveDate::MAX);
    let transactions = Transactions.between_dates(from, until).await?;
    let spend = expenses(&transactions, &accounts, currency);

    insights::weekly(&categories, &budgets, &spend, as_of, currency, rollover)
        .map_err(ApiError::invalid)
}
