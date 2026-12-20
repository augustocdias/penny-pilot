//! Budget endpoints: the monthly targets of one period, set per category and removed by key
//! (spec #25). The handlers decode the request and map [`service`] outcomes to HTTP (ADR-0013).

pub mod service;

use laravel::http::NoContent;
use laravel::prelude::*;
use laravel_currency::Currency;
use penny_pilot_core::Violation;
use penny_pilot_core::budgets::{Budget, BudgetView, NewBudget, Period};

use crate::error::ApiError;

#[laravel::input]
pub struct BudgetInput {
    pub category_id: i64,
    pub period: String,
    pub amount_minor: i64,
    pub currency: String,
}

impl BudgetInput {
    fn into_new(self) -> Result<NewBudget, ApiError> {
        NewBudget {
            category_id: self.category_id,
            period: Period::parse(&self.period).map_err(ApiError::invalid)?,
            amount_minor: self.amount_minor,
            currency: read_currency(&self.currency)?,
        }
        .validate()
        .map_err(ApiError::invalid)
    }
}

/// The month a view shows, and the currency its amounts are in. Both are required: a view of
/// every month or every currency would compare amounts that never add up (ADR-0012). Whether the
/// surplus of earlier months carries is the stored toggle, read per request (ADR-0010).
#[laravel::query]
pub struct ViewQuery {
    pub period: Option<String>,
    pub currency: Option<String>,
}

/// The category and month a stored target is keyed by.
#[laravel::query]
pub struct KeyQuery {
    pub category_id: Option<i64>,
    pub period: Option<String>,
}

impl ViewQuery {
    fn period(&self) -> Result<Period, ApiError> {
        read_period(self.period.as_deref())
    }

    fn currency(&self) -> Result<Currency, ApiError> {
        let currency = self.currency.as_deref().ok_or_else(|| {
            ApiError::invalid(Violation::new(
                "currency",
                "A budget view names a currency.",
            ))
        })?;

        read_currency(currency)
    }
}

impl KeyQuery {
    fn period(&self) -> Result<Period, ApiError> {
        read_period(self.period.as_deref())
    }

    fn category_id(&self) -> Result<i64, ApiError> {
        self.category_id.ok_or_else(|| {
            ApiError::invalid(Violation::new(
                "category_id",
                "A budget removal names a category.",
            ))
        })
    }
}

pub async fn index(Query(query): Query<ViewQuery>) -> laravel::Result<Json<BudgetView>> {
    let period = query.period()?;
    let currency = query.currency()?;

    Ok(Json(service::view(period, currency).await?))
}

pub async fn store(request: Request) -> laravel::Result<Json<Budget>> {
    let input: BudgetInput = request.parse()?;

    Ok(Json(service::save(input.into_new()?).await?))
}

pub async fn destroy(Query(query): Query<KeyQuery>) -> laravel::Result<NoContent> {
    service::remove(query.period()?, query.category_id()?).await?;

    Ok(NoContent)
}

fn read_period(period: Option<&str>) -> Result<Period, ApiError> {
    let period = period.ok_or_else(|| {
        ApiError::invalid(Violation::new("period", "A budget request names a period."))
    })?;

    Period::parse(period).map_err(ApiError::invalid)
}

pub(crate) fn read_currency(code: &str) -> Result<Currency, ApiError> {
    Currency::of(code)
        .map_err(|error| ApiError::invalid(Violation::new("currency", error.to_string())))
}
