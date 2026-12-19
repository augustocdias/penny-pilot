//! Transaction use-cases shared by the HTTP handlers and, later, the MCP tools (ADR-0013).

use laravel::validation::InvalidInput;
use penny_pilot_core::transactions::{NewTransaction, Transaction};
use penny_pilot_persistence::accounts::Accounts;
use penny_pilot_persistence::categories::Categories;
use penny_pilot_persistence::transactions::Transactions;

use crate::error::ApiError;

pub async fn list() -> laravel::Result<Vec<Transaction>> {
    Transactions.list().await
}

pub async fn find(id: i64) -> Result<Transaction, ApiError> {
    Transactions.find(id).await?.ok_or(ApiError::Missing)
}

pub async fn create(transaction: NewTransaction) -> Result<Transaction, ApiError> {
    check_references(&transaction).await?;

    Ok(Transactions.create(&transaction).await?)
}

/// Replaces a transaction and its split lines. A refused replace leaves the stored entry
/// alone, and an unknown id answers 404.
pub async fn replace(id: i64, transaction: NewTransaction) -> Result<Transaction, ApiError> {
    if Transactions.find(id).await?.is_none() {
        return Err(ApiError::Missing);
    }

    check_references(&transaction).await?;

    if !Transactions.replace(id, &transaction).await? {
        return Err(ApiError::Missing);
    }

    Ok(transaction.into_transaction(id))
}

/// A transaction points at a live account, and at a live category for itself or for each split
/// line. A missing row is a request error rather than a 500, and the field it belongs to is
/// named so the client can fix it.
async fn check_references(transaction: &NewTransaction) -> Result<(), ApiError> {
    if Accounts.find(transaction.account_id).await?.is_none() {
        return Err(missing("account_id", transaction.account_id, "account"));
    }

    if let Some(category_id) = transaction.category_id {
        live_category("category_id", category_id).await?;
    }

    for split in &transaction.splits {
        live_category("splits", split.category_id).await?;
    }

    Ok(())
}

async fn live_category(field: &'static str, id: i64) -> Result<(), ApiError> {
    if Categories.find(id).await?.is_none() {
        return Err(missing(field, id, "category"));
    }

    Ok(())
}

fn missing(field: &'static str, id: i64, entity: &str) -> ApiError {
    ApiError::Invalid(InvalidInput::new().with(field, format!("No {entity} has id {id}.")))
}
