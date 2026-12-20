//! The weekly insight use-case, shared by the HTTP handler and, later, the MCP tool (ADR-0013).
//! It reads what is stored and returns the picture; nothing is written.

use chrono::{Days, NaiveDate};
use laravel_currency::Currency;
use penny_pilot_core::budgets::Period;
use penny_pilot_core::insights::{self, Insight};
use penny_pilot_persistence::accounts::Accounts;
use penny_pilot_persistence::budgets::Budgets;
use penny_pilot_persistence::categories::Categories;
use penny_pilot_persistence::transactions::Transactions;

use crate::error::ApiError;
use crate::spend::expenses;

/// The week ending on `as_of`, the categories it went to, the targets the month went past and the
/// month so far beside the same days of the month before, for one currency.
pub async fn weekly(currency: Currency, as_of: NaiveDate) -> Result<Insight, ApiError> {
    let categories = Categories.list().await?;
    let budgets = Budgets.list(currency.code()).await?;
    let accounts = Accounts.list().await?;

    // The trailing week reaches back into the month before, and the month it is compared with
    // starts there too, so the read starts at that month's first day.
    let from = Period::of(as_of).previous().first_day();
    let until = as_of
        .checked_add_days(Days::new(1))
        .unwrap_or(NaiveDate::MAX);
    let transactions = Transactions.between_dates(from, until).await?;
    let spend = expenses(&transactions, &accounts, currency);

    insights::weekly(&categories, &budgets, &spend, as_of, currency).map_err(ApiError::invalid)
}
