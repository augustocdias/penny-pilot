//! Scheduled transaction endpoints: the recurring rules that project upcoming spend against a
//! budget, and the upcoming list itself (spec #25). Nothing here posts a transaction; the
//! handlers decode the request and map [`service`] outcomes to HTTP (ADR-0013).

pub mod service;

use chrono::NaiveDate;
use laravel::http::{Created, NoContent};
use laravel::prelude::*;
use laravel_currency::Currency;
use penny_pilot_core::Violation;
use penny_pilot_core::scheduled::{Cadence, NewRule, Rule, Upcoming, parse_date, parse_weekday};

use crate::error::{ApiError, read_currency};

/// The request body of a create. It mirrors a rule in the types the framework can decode, and
/// `core` parses the cadence, the weekday and the date.
#[laravel::input]
pub struct RuleInput {
    pub amount_minor: i64,
    pub currency: String,
    pub category_id: i64,
    pub cadence: String,
    pub interval: i64,
    pub day_of_week: Option<String>,
    pub day_of_month: Option<u32>,
    pub next_date: String,
}

impl RuleInput {
    fn into_new(self) -> Result<NewRule, ApiError> {
        NewRule {
            amount_minor: self.amount_minor,
            currency: read_currency(&self.currency)?,
            category_id: self.category_id,
            cadence: Cadence::parse(&self.cadence).map_err(ApiError::invalid)?,
            interval: self.interval,
            day_of_week: self
                .day_of_week
                .as_deref()
                .map(parse_weekday)
                .transpose()
                .map_err(ApiError::invalid)?,
            day_of_month: self.day_of_month,
            next_date: parse_date("next_date", &self.next_date).map_err(ApiError::invalid)?,
        }
        .validate()
        .map_err(ApiError::invalid)
    }
}

/// The range an upcoming list covers, and the one currency it may be limited to.
#[laravel::query]
pub struct UpcomingQuery {
    pub from: Option<String>,
    pub to: Option<String>,
    pub currency: Option<String>,
}

impl UpcomingQuery {
    fn range(&self) -> Result<(NaiveDate, NaiveDate), ApiError> {
        let from = read_date("from", self.from.as_deref())?;
        let to = read_date("to", self.to.as_deref())?;

        Ok((from, to))
    }

    fn currency(&self) -> Result<Option<Currency>, ApiError> {
        self.currency.as_deref().map(read_currency).transpose()
    }
}

pub async fn index() -> laravel::Result<Json<Vec<Rule>>> {
    Ok(Json(service::list().await?))
}

pub async fn show(Params(id): Params<i64>) -> laravel::Result<Json<Rule>> {
    Ok(Json(service::find(id).await?))
}

pub async fn store(request: Request) -> laravel::Result<Created<Rule>> {
    let input: RuleInput = request.parse()?;

    Ok(Created(service::create(input.into_new()?).await?))
}

pub async fn update(Params(id): Params<i64>, request: Request) -> laravel::Result<Json<Rule>> {
    let input: RuleInput = request.parse()?;

    Ok(Json(service::replace(id, input.into_new()?).await?))
}

pub async fn destroy(Params(id): Params<i64>) -> laravel::Result<NoContent> {
    service::remove(id).await?;

    Ok(NoContent)
}

pub async fn upcoming(Query(query): Query<UpcomingQuery>) -> laravel::Result<Json<Upcoming>> {
    let (from, to) = query.range()?;

    Ok(Json(service::upcoming(from, to, query.currency()?).await?))
}

fn read_date(field: &'static str, date: Option<&str>) -> Result<NaiveDate, ApiError> {
    let date = date.ok_or_else(|| {
        ApiError::invalid(Violation::new(
            field,
            format!("An upcoming list names its `{field}` date."),
        ))
    })?;

    parse_date(field, date).map_err(ApiError::invalid)
}
