//! Category endpoints: list, create, rename or re-parent, and soft-delete (spec #25).

use laravel::http::{Created, NoContent};
use laravel::prelude::*;
use laravel::validation::{Sometimes, invalid};
use penny_pilot_core::categories::{self, Category};
use penny_pilot_persistence::categories::Categories;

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
    Ok(Json(Categories.list().await?))
}

pub async fn store(request: Request) -> laravel::Result<Created<Category>> {
    let input: NewCategory = request.parse()?;

    let name = match categories::name(&input.name) {
        Ok(name) => name,
        Err(error) => invalid!(name => error.to_string()),
    };

    let live = Categories.list().await?;
    if let Err(error) = categories::validate_parent(&live, None, input.parent_id) {
        invalid!(parent_id => error.to_string());
    }

    let id = Categories.create(&name, input.parent_id).await?;

    Ok(Created(Category::new(id, name, input.parent_id)))
}

pub async fn update(Params(id): Params<i64>, request: Request) -> laravel::Result<Json<Category>> {
    let input: EditCategory = request.parse()?;
    let current = Categories.find(id).await?.or_abort(404)?;

    let name = match input.name {
        Some(requested) => match categories::name(&requested) {
            Ok(name) => name,
            Err(error) => invalid!(name => error.to_string()),
        },
        None => current.name,
    };

    // A left-out `parent_id` keeps the parent; an explicit `null` moves the category to the top.
    let parent_id = match input.parent_id.present() {
        Some(parent_id) => *parent_id,
        None => current.parent_id,
    };

    let live = Categories.list().await?;
    if let Err(error) = categories::validate_parent(&live, Some(id), parent_id) {
        invalid!(parent_id => error.to_string());
    }

    Categories.update(id, &name, parent_id).await?;

    Ok(Json(Category::new(id, name, parent_id)))
}

pub async fn destroy(Params(id): Params<i64>) -> laravel::Result<NoContent> {
    let current = Categories.find(id).await?.or_abort(404)?;

    let live = Categories.list().await?;
    if let Err(error) = categories::ensure_no_children(&live, current.id) {
        invalid!(id => error.to_string());
    }

    Categories.soft_delete(id).await?;

    Ok(NoContent)
}
