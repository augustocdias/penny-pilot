//! Account use-cases shared by the HTTP handlers and, later, the MCP tools (ADR-0013).

use penny_pilot_core::accounts::{Account, NewAccount};
use penny_pilot_persistence::accounts::Accounts;

use crate::error::ApiError;

pub async fn list() -> laravel::Result<Vec<Account>> {
    Accounts.list().await
}

pub async fn find(id: i64) -> Result<Account, ApiError> {
    Accounts.find(id).await?.ok_or(ApiError::Missing)
}

pub async fn create(account: NewAccount) -> laravel::Result<Account> {
    Accounts.create(&account).await
}

/// Replaces an account's fields. The currency may change, which re-denominates amounts already
/// stored against it; revisit when the transaction table lands.
pub async fn replace(id: i64, account: NewAccount) -> Result<Account, ApiError> {
    if !Accounts.update(id, &account).await? {
        return Err(ApiError::Missing);
    }

    Ok(account.into_account(id))
}

pub async fn delete(id: i64) -> Result<(), ApiError> {
    if !Accounts.soft_delete(id).await? {
        return Err(ApiError::Missing);
    }

    Ok(())
}
