//! Category endpoints: list, show, create, rename or re-parent, and soft-delete (spec #25).
//! The handlers only parse the request and map [`service`] outcomes to HTTP (ADR-0013).

pub mod service;

use laravel::http::{Created, NoContent};
use laravel::prelude::*;
use laravel::validation::{InvalidInput, Sometimes};
use penny_pilot_core::categories::Category;

#[laravel::input]
pub struct NewCategory {
    pub name: String,
    pub parent_id: Option<i64>,
}

#[laravel::input]
pub struct EditCategory {
    pub name: Option<String>,
    pub parent_id: Sometimes<Option<i64>>,
}

pub async fn index() -> laravel::Result<Json<Vec<Category>>> {
    Ok(Json(service::list().await?))
}

pub async fn show(Params(id): Params<i64>) -> laravel::Result<Json<Category>> {
    Ok(Json(service::find(id).await?.or_abort(404)?))
}

pub async fn store(request: Request) -> laravel::Result<Created<Category>> {
    let input: NewCategory = request.parse()?;

    Ok(Created(respond(
        service::create(&input.name, input.parent_id).await,
    )?))
}

pub async fn update(Params(id): Params<i64>, request: Request) -> laravel::Result<Json<Category>> {
    let input: EditCategory = request.parse()?;

    Ok(Json(respond(
        service::update(
            id,
            input.name.as_deref(),
            input.parent_id.present().copied(),
        )
        .await,
    )?))
}

pub async fn destroy(Params(id): Params<i64>) -> laravel::Result<NoContent> {
    respond(service::delete(id).await)?;

    Ok(NoContent)
}

/// Maps a use-case failure to the response's error: 422 with its field, 404, or 500.
fn respond<T>(outcome: Result<T, service::Error>) -> laravel::Result<T> {
    match outcome {
        Ok(value) => Ok(value),
        Err(service::Error::Invalid(field, message)) => {
            Err(InvalidInput::new().with(field, message).into())
        }
        Err(service::Error::Missing) => Err(laravel::abort(404)),
        Err(service::Error::Database(error)) => Err(error),
    }
}
