//! Webhook use-cases shared by the HTTP handlers and, later, the MCP tools (ADR-0013).

use penny_pilot_core::webhooks::{NewWebhook, Webhook};
use penny_pilot_persistence::webhooks::Webhooks;

use crate::error::ApiError;

pub async fn list() -> laravel::Result<Vec<Webhook>> {
    Webhooks.list().await
}

pub async fn create(webhook: NewWebhook) -> laravel::Result<Webhook> {
    Webhooks.create(&webhook).await
}

pub async fn delete(id: i64) -> Result<(), ApiError> {
    if !Webhooks.delete(id).await? {
        return Err(ApiError::Missing);
    }

    Ok(())
}
