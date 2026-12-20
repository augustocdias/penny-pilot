//! Insight endpoints: the weekly picture of what was spent, computed from the rows already stored
//! and never saved or pushed (spec #25). The handler decodes the request and maps [`service`]
//! outcomes to HTTP (ADR-0013).

pub mod service;

use chrono::NaiveDate;
use laravel::prelude::*;
use laravel_currency::Currency;
use penny_pilot_core::Violation;
use penny_pilot_core::insights::Insight;

use crate::budgets::read_currency;
use crate::error::ApiError;

/// The currency the amounts are in and the day the week ends on. The currency is required: a week
/// across currencies would add amounts that never add up (ADR-0012). The day defaults to today.
#[laravel::query]
pub struct InsightQuery {
    pub currency: Option<String>,
    pub as_of: Option<String>,
}

impl InsightQuery {
    fn currency(&self) -> Result<Currency, ApiError> {
        let currency = self.currency.as_deref().ok_or_else(|| {
            ApiError::invalid(Violation::new("currency", "An insight names a currency."))
        })?;

        read_currency(currency)
    }

    fn as_of(&self) -> Result<NaiveDate, ApiError> {
        let Some(as_of) = self.as_of.as_deref() else {
            return Ok(chrono::Utc::now().date_naive());
        };

        NaiveDate::parse_from_str(as_of, "%Y-%m-%d").map_err(|_| {
            ApiError::invalid(Violation::new("as_of", "An insight's day is `YYYY-MM-DD`."))
        })
    }
}

pub async fn weekly(Query(query): Query<InsightQuery>) -> laravel::Result<Json<Insight>> {
    Ok(Json(
        service::weekly(query.currency()?, query.as_of()?).await?,
    ))
}
