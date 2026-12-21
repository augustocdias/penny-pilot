//! Transaction endpoints: list, show, create and replace (spec #25, ADR-0002). A transaction
//! is typed, its amount is positive because the type gives the sign, and an income or expense
//! may carry split lines that add up to the amount. The handlers only decode the request and
//! map [`service`] outcomes to HTTP (ADR-0013).

pub mod jobs;
pub mod service;

use laravel::http::Created;
use laravel::prelude::*;
use laravel::validation::InvalidInput;
use penny_pilot_core::Violation;
use penny_pilot_core::transactions::{
    NewTransaction, SourceFields, SplitLine, Transaction, TransactionType, parse_occurred_at,
};

use crate::error::ApiError;

/// The request body of a create or replace. It mirrors a transaction in the types the
/// framework can decode, and `core` parses the type and the date.
#[laravel::input]
pub struct TransactionInput {
    #[serde(rename = "type")]
    pub transaction_type: String,
    pub amount_minor: i64,
    pub occurred_at: String,
    pub account_id: i64,
    pub category_id: Option<i64>,
    pub note: Option<String>,
    pub merchant_id: Option<i64>,
    pub splits: Option<Vec<SplitInput>>,
    pub source: Option<SourceInput>,
}

#[laravel::input]
pub struct SplitInput {
    pub category_id: i64,
    pub amount_minor: i64,
}

#[laravel::input]
pub struct SourceInput {
    pub source_transaction_id: Option<String>,
    pub name: Option<String>,
    pub description: Option<String>,
    pub memo: Option<String>,
    pub reference: Option<String>,
}

impl TransactionInput {
    pub(crate) fn into_new(self) -> Result<NewTransaction, ApiError> {
        NewTransaction {
            transaction_type: TransactionType::parse(&self.transaction_type).map_err(invalid)?,
            amount_minor: self.amount_minor,
            occurred_at: parse_occurred_at(&self.occurred_at).map_err(invalid)?,
            account_id: self.account_id,
            category_id: self.category_id,
            note: self.note,
            merchant_id: self.merchant_id,
            splits: self
                .splits
                .unwrap_or_default()
                .into_iter()
                .map(|split| SplitLine {
                    category_id: split.category_id,
                    amount_minor: split.amount_minor,
                })
                .collect(),
            source: self.source.map(|source| SourceFields {
                source_transaction_id: source.source_transaction_id,
                name: source.name,
                description: source.description,
                memo: source.memo,
                reference: source.reference,
            }),
        }
        .validate()
        .map_err(invalid)
    }
}

pub async fn index() -> laravel::Result<Json<Vec<Transaction>>> {
    Ok(Json(service::list().await?))
}

/// The uncategorized transactions a person triages (ADR-0007); the ones a job still waits on
/// stay out of it.
pub async fn review_queue() -> laravel::Result<Json<Vec<Transaction>>> {
    Ok(Json(service::review_queue().await?))
}

pub async fn show(Params(id): Params<i64>) -> laravel::Result<Json<Transaction>> {
    Ok(Json(service::find(id).await?))
}

pub async fn store(request: Request) -> laravel::Result<Created<Transaction>> {
    let input: TransactionInput = request.parse()?;

    Ok(Created(service::create(input.into_new()?).await?))
}

pub async fn update(
    Params(id): Params<i64>,
    request: Request,
) -> laravel::Result<Json<Transaction>> {
    let input: TransactionInput = request.parse()?;

    Ok(Json(service::replace(id, input.into_new()?).await?))
}

fn invalid(violation: Violation) -> ApiError {
    ApiError::Invalid(InvalidInput::new().with(violation.field, violation.message))
}
