//! Category use-cases shared by the HTTP handlers and, later, the MCP tools (ADR-0013).
//! Each write runs in one transaction, so the tree it checks cannot change before it writes.

use laravel::validation::InvalidInput;
use penny_pilot_core::categories::{self, Category};
use penny_pilot_persistence::categories::Categories;

use crate::error::ApiError;

pub async fn list() -> laravel::Result<Vec<Category>> {
    Categories.list().await
}

pub async fn find(id: i64) -> laravel::Result<Option<Category>> {
    Categories.find(id).await
}

pub async fn create(name: &str, parent_id: Option<i64>) -> Result<Category, ApiError> {
    let name = categories::validated_name(name).map_err(invalid_name)?;

    let id = atomically(async |failure| {
        check_parent(failure, None, parent_id).await?;

        Categories.create(&name, parent_id).await
    })
    .await?;

    Ok(Category::new(id, name, parent_id))
}

/// Renames or re-parents a category. `parent_id` is `None` to keep the parent and
/// `Some(None)` to move the category to the top.
pub async fn update(
    id: i64,
    name: Option<&str>,
    parent_id: Option<Option<i64>>,
) -> Result<Category, ApiError> {
    let requested_name = name.map(categories::validated_name).transpose();

    let category = atomically(async |failure| {
        let current = live(id, failure).await?;

        let name = match requested_name {
            Ok(Some(name)) => name,
            Ok(None) => current.name,
            Err(error) => return Err(refuse(failure, invalid_name(error))),
        };
        let parent_id = parent_id.unwrap_or(current.parent_id);

        check_parent(failure, Some(id), parent_id).await?;

        Categories.update(id, &name, parent_id).await?;

        Ok(Category::new(id, name, parent_id))
    })
    .await?;

    Ok(category)
}

pub async fn delete(id: i64) -> Result<(), ApiError> {
    atomically(async |failure| {
        let current = live(id, failure).await?;

        let tree = Categories.list().await?;
        if let Err(error) = categories::ensure_no_children(&tree, current.id) {
            return Err(refuse(
                failure,
                ApiError::Invalid(InvalidInput::new().with("id", error.to_string())),
            ));
        }

        Categories.soft_delete(id).await?;

        Ok(())
    })
    .await
}

/// Runs `work` in one write transaction and returns the domain failure it carried out.
///
/// A transaction only rolls back on a [`laravel::Error`], so [`refuse`] stores the failure and
/// returns a sentinel whose status never reaches the client.
async fn atomically<T>(
    work: impl AsyncFnOnce(&mut Option<ApiError>) -> laravel::Result<T>,
) -> Result<T, ApiError> {
    let mut failure = None;
    let outcome = laravel::db::transaction(async |_| work(&mut failure).await).await;

    match failure {
        Some(error) => Err(error),
        None => outcome.map_err(ApiError::from),
    }
}

fn refuse(failure: &mut Option<ApiError>, error: ApiError) -> laravel::Error {
    *failure = Some(error);
    laravel::abort(422)
}

async fn live(id: i64, failure: &mut Option<ApiError>) -> laravel::Result<Category> {
    match Categories.find(id).await? {
        Some(category) => Ok(category),
        None => {
            *failure = Some(ApiError::Missing);
            Err(laravel::abort(404))
        }
    }
}

/// A top-level category cannot close a loop, so only a parent needs the live tree.
async fn check_parent(
    failure: &mut Option<ApiError>,
    id: Option<i64>,
    parent_id: Option<i64>,
) -> laravel::Result<()> {
    if parent_id.is_none() {
        return Ok(());
    }

    let live = Categories.list().await?;

    match categories::validate_parent(&live, id, parent_id) {
        Ok(()) => Ok(()),
        Err(error) => Err(refuse(
            failure,
            ApiError::Invalid(InvalidInput::new().with("parent_id", error.to_string())),
        )),
    }
}

fn invalid_name(error: penny_pilot_core::Error) -> ApiError {
    ApiError::Invalid(InvalidInput::new().with("name", error.to_string()))
}
