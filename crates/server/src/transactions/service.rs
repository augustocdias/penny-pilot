//! Transaction use-cases shared by the HTTP handlers and, later, the MCP tools (ADR-0013).

use laravel::validation::InvalidInput;
use penny_pilot_core::transactions::{NewTransaction, Transaction, TransactionType};
use penny_pilot_persistence::accounts::Accounts;
use penny_pilot_persistence::categories::Categories;
use penny_pilot_persistence::merchants::Merchants;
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
    check_source(&transaction, None).await?;

    Ok(Transactions.create(&transaction).await?)
}

/// Replaces a transaction and its split lines; the body carries every field, so an omitted
/// source is removed with the row it belonged to. A refused replace leaves the stored entry
/// alone, and an unknown id answers 404.
pub async fn replace(id: i64, transaction: NewTransaction) -> Result<Transaction, ApiError> {
    let Some(stored) = Transactions.find(id).await? else {
        return Err(ApiError::Missing);
    };

    // A leg belongs to its transfer, so rewriting it as an income or expense would leave the
    // transfer pointing at a spending entry (ADR-0002).
    if stored.transaction_type == TransactionType::Transfer {
        return Err(ApiError::Invalid(InvalidInput::new().with(
            "type",
            "A transfer leg belongs to its transfer and is not replaced on its own.",
        )));
    }

    check_references(&transaction).await?;
    check_source(&transaction, Some(id)).await?;

    if !Transactions.replace(id, &transaction).await? {
        return Err(ApiError::Missing);
    }

    Ok(transaction.into_transaction(id))
}

/// A transaction points at a live account, at a live merchant, and at a live category for itself
/// or for each split line. A missing row is a request error rather than a 500, and the field it
/// belongs to is named so the client can fix it.
async fn check_references(transaction: &NewTransaction) -> Result<(), ApiError> {
    if Accounts.find(transaction.account_id).await?.is_none() {
        return Err(missing("account_id", transaction.account_id, "account"));
    }

    if let Some(merchant_id) = transaction.merchant_id
        && Merchants.find(merchant_id).await?.is_none()
    {
        return Err(missing("merchant_id", merchant_id, "merchant"));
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

/// A source transaction id identifies one row (spec #25), so a second transaction claiming it
/// is a request error. The unique index still backstops a race.
async fn check_source(transaction: &NewTransaction, except: Option<i64>) -> Result<(), ApiError> {
    let Some(source_transaction_id) = transaction
        .source
        .as_ref()
        .and_then(|source| source.source_transaction_id.as_deref())
    else {
        return Ok(());
    };

    if !Transactions
        .source_taken(source_transaction_id, except)
        .await?
    {
        return Ok(());
    }

    Err(ApiError::Invalid(InvalidInput::new().with(
        "source.source_transaction_id",
        format!("Another transaction already has source transaction id `{source_transaction_id}`."),
    )))
}

fn missing(field: &'static str, id: i64, entity: &str) -> ApiError {
    ApiError::Invalid(InvalidInput::new().with(field, format!("No {entity} has id {id}.")))
}
