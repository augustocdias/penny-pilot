//! Category endpoints: list, show, create, rename or re-parent, and soft-delete (spec #25).
//! The handlers only parse the request and map [`service`] outcomes to HTTP (ADR-0013).

pub mod service;

use laravel::http::{Created, NoContent};
use laravel::prelude::*;
use laravel::validation::{InvalidInput, Sometimes};
use penny_pilot_core::categories::Category;

use crate::error::ApiError;

#[laravel::input]
pub struct NewCategory {
    pub name: String,
    pub parent_id: Option<i64>,
}

#[laravel::input]
pub struct EditCategory {
    /// `Sometimes` keeps an omitted name apart from an explicit `null`, which cannot name a
    /// category.
    pub name: Sometimes<Option<String>>,
    pub parent_id: Sometimes<Option<i64>>,
}

pub async fn index() -> laravel::Result<Json<Vec<Category>>> {
    Ok(Json(service::list().await?))
}

pub async fn show(Params(id): Params<i64>) -> laravel::Result<Json<Category>> {
    Ok(Json(service::find(id).await?.ok_or(ApiError::Missing)?))
}

pub async fn store(request: Request) -> laravel::Result<Created<Category>> {
    let input: NewCategory = request.parse()?;

    Ok(Created(
        service::create(&input.name, input.parent_id).await?,
    ))
}

pub async fn update(Params(id): Params<i64>, request: Request) -> laravel::Result<Json<Category>> {
    let input: EditCategory = request.parse()?;

    let name = match input.name.present() {
        Some(Some(name)) => Some(name.as_str()),
        Some(None) => {
            return Err(ApiError::Invalid(
                InvalidInput::new().with("name", "A category needs a name."),
            )
            .into());
        }
        None => None,
    };

    Ok(Json(
        service::update(id, name, input.parent_id.present().copied()).await?,
    ))
}

pub async fn destroy(Params(id): Params<i64>) -> laravel::Result<NoContent> {
    service::delete(id).await?;

    Ok(NoContent)
}
