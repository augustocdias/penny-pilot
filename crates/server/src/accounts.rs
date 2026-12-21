//! Account endpoints: list, show, create, replace and soft-delete (spec #25). Every account
//! holds one currency, and no amount is converted across accounts (ADR-0001, ADR-0012).
//! The handlers only decode the request and map [`service`] outcomes to HTTP (ADR-0013).

pub mod service;

use laravel::http::{Created, NoContent};
use laravel::prelude::*;
use laravel::validation::InvalidInput;
use laravel_currency::Currency;
use penny_pilot_core::accounts::{Account, AccountType, NewAccount, Violation};

use crate::error::ApiError;

/// The request body of a create or replace. It mirrors the account in the types the framework
/// can decode, so the type and the currency arrive as text and `core` parses them.
#[laravel::input]
pub struct AccountInput {
    pub name: String,
    #[serde(rename = "type")]
    pub account_type: String,
    pub currency: String,
    pub statement_closing_day: Option<u8>,
    pub statement_due_day: Option<u8>,
}

impl AccountInput {
    pub(crate) fn into_new(self) -> Result<NewAccount, ApiError> {
        NewAccount {
            name: self.name,
            account_type: AccountType::parse(&self.account_type).map_err(invalid)?,
            currency: Currency::of(&self.currency)
                .map_err(|error| Violation::new("currency", error.to_string()))
                .map_err(invalid)?,
            statement_closing_day: self.statement_closing_day,
            statement_due_day: self.statement_due_day,
        }
        .validate()
        .map_err(invalid)
    }
}

pub async fn index() -> laravel::Result<Json<Vec<Account>>> {
    Ok(Json(service::list().await?))
}

pub async fn show(Params(id): Params<i64>) -> laravel::Result<Json<Account>> {
    Ok(Json(service::find(id).await?))
}

pub async fn store(request: Request) -> laravel::Result<Created<Account>> {
    let input: AccountInput = request.parse()?;

    Ok(Created(service::create(input.into_new()?).await?))
}

pub async fn update(Params(id): Params<i64>, request: Request) -> laravel::Result<Json<Account>> {
    let input: AccountInput = request.parse()?;

    Ok(Json(service::replace(id, input.into_new()?).await?))
}

pub async fn destroy(Params(id): Params<i64>) -> laravel::Result<NoContent> {
    service::delete(id).await?;

    Ok(NoContent)
}

fn invalid(violation: Violation) -> ApiError {
    ApiError::Invalid(InvalidInput::new().with(violation.field, violation.message))
}
