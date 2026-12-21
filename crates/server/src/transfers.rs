//! Transfer endpoints: list, show, create and fill (spec #25, ADR-0002). A transfer moves money
//! between two of the user's own accounts as two linked legs; a side whose counterpart has not
//! arrived stays pending until it is filled. The handlers only decode the request and map
//! [`service`] outcomes to HTTP (ADR-0013).

pub mod service;

use laravel::http::Created;
use laravel::prelude::*;
use laravel::validation::InvalidInput;
use penny_pilot_core::Violation;
use penny_pilot_core::transactions::parse_occurred_at;
use penny_pilot_core::transfers::{NewTransfer, Side, Transfer};

use crate::error::ApiError;

/// The request body of a create. The two accounts always exist by the time the domain sees the
/// currencies, so this only decodes.
#[laravel::input]
pub struct TransferInput {
    pub occurred_at: String,
    pub source_account_id: i64,
    pub dest_account_id: i64,
    pub source_amount_minor: i64,
    pub dest_amount_minor: Option<i64>,
    pub rate: Option<String>,
    pub fee_minor: Option<i64>,
    /// The side whose counterpart has not arrived yet; omitted records both legs now.
    pub pending: Option<String>,
}

impl TransferInput {
    pub(crate) fn into_new(self) -> Result<NewTransfer, ApiError> {
        Ok(NewTransfer {
            occurred_at: parse_occurred_at(&self.occurred_at).map_err(invalid)?,
            source_account_id: self.source_account_id,
            dest_account_id: self.dest_account_id,
            source_amount_minor: self.source_amount_minor,
            dest_amount_minor: self.dest_amount_minor,
            rate: self.rate,
            fee_minor: self.fee_minor,
            pending: self
                .pending
                .as_deref()
                .map(Side::parse)
                .transpose()
                .map_err(invalid)?,
        })
    }
}

/// The request body of a fill: the transaction to link, or nothing to let the match choose.
#[laravel::input]
pub struct FillInput {
    pub transaction_id: Option<i64>,
}

pub async fn index() -> laravel::Result<Json<Vec<Transfer>>> {
    Ok(Json(service::list().await?))
}

pub async fn show(Params(id): Params<i64>) -> laravel::Result<Json<Transfer>> {
    Ok(Json(service::find(id).await?))
}

pub async fn store(request: Request) -> laravel::Result<Created<Transfer>> {
    let input: TransferInput = request.parse()?;

    Ok(Created(service::create(input.into_new()?).await?))
}

pub async fn fill(Params(id): Params<i64>, request: Request) -> laravel::Result<Json<Transfer>> {
    let input: FillInput = request.parse()?;

    Ok(Json(service::fill(id, input.transaction_id).await?))
}

fn invalid(violation: Violation) -> ApiError {
    ApiError::Invalid(InvalidInput::new().with(violation.field, violation.message))
}
