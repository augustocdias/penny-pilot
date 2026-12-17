//! Category use-cases shared by the HTTP handlers and, later, the MCP tools (ADR-0013).

use penny_pilot_core::categories::{self, Category};
use penny_pilot_persistence::categories::Categories;

/// A use-case failure. The transport maps it to its own response.
#[derive(Debug)]
pub enum Error {
    /// A field breaks a domain rule; the transport answers 422.
    Invalid(&'static str, String),
    /// No live category has this id; the transport answers 404.
    Missing,
    /// The database could not be reached or the write failed.
    Database(laravel::Error),
}

impl From<laravel::Error> for Error {
    fn from(error: laravel::Error) -> Self {
        Self::Database(error)
    }
}

pub async fn list() -> laravel::Result<Vec<Category>> {
    Categories.list().await
}

pub async fn find(id: i64) -> laravel::Result<Option<Category>> {
    Categories.find(id).await
}

pub async fn create(name: &str, parent_id: Option<i64>) -> Result<Category, Error> {
    let name = categories::name(name).map_err(invalid_name)?;

    // Only a parent needs the live tree; a top-level category cannot close a loop.
    if parent_id.is_some() {
        let live = Categories.list().await?;
        categories::validate_parent(&live, None, parent_id).map_err(invalid_parent)?;
    }

    let id = Categories.create(&name, parent_id).await?;

    Ok(Category::new(id, name, parent_id))
}

/// Renames or re-parents a category. `parent_id` is `None` to keep the parent and
/// `Some(None)` to move the category to the top.
pub async fn update(
    id: i64,
    name: Option<&str>,
    parent_id: Option<Option<i64>>,
) -> Result<Category, Error> {
    let current = Categories.find(id).await?.ok_or(Error::Missing)?;

    let name = match name {
        Some(requested) => categories::name(requested).map_err(invalid_name)?,
        None => current.name,
    };

    let parent_id = parent_id.unwrap_or(current.parent_id);

    if parent_id.is_some() {
        let live = Categories.list().await?;
        categories::validate_parent(&live, Some(id), parent_id).map_err(invalid_parent)?;
    }

    Categories.update(id, &name, parent_id).await?;

    Ok(Category::new(id, name, parent_id))
}

pub async fn delete(id: i64) -> Result<(), Error> {
    let current = Categories.find(id).await?.ok_or(Error::Missing)?;

    let live = Categories.list().await?;
    categories::ensure_no_children(&live, current.id)
        .map_err(|error| Error::Invalid("id", error.to_string()))?;

    Categories.soft_delete(id).await?;

    Ok(())
}

fn invalid_name(error: penny_pilot_core::Error) -> Error {
    Error::Invalid("name", error.to_string())
}

fn invalid_parent(error: penny_pilot_core::Error) -> Error {
    Error::Invalid("parent_id", error.to_string())
}
