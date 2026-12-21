//! Alert endpoints (spec #25): the conditions that fired, and the read and dismiss state the user
//! gives them. The handlers decode the request and map [`service`] outcomes to HTTP (ADR-0013).

pub mod jobs;
pub mod run;
pub mod service;

use laravel::prelude::*;
use penny_pilot_core::alerts::Alert;

#[laravel::input]
pub struct AlertInput {
    /// `true` marks it read and `false` marks it unread again; omitted leaves it as it is.
    pub read: Option<bool>,
    /// The same for dismissing: `true` dismisses it, `false` brings it back.
    pub dismissed: Option<bool>,
}

pub async fn index() -> laravel::Result<Json<Vec<Alert>>> {
    Ok(Json(service::list().await?))
}

pub async fn update(Params(id): Params<i64>, request: Request) -> laravel::Result<Json<Alert>> {
    let input: AlertInput = request.parse()?;

    Ok(Json(
        service::update(id, input.read, input.dismissed).await?,
    ))
}
