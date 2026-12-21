//! Approval queue endpoints (ADR-0011): what a `confirm`-level agent operation waits in, and
//! where a human approves or denies it. The handlers only map [`service`] outcomes to HTTP.

pub mod service;

use laravel::prelude::*;
use penny_pilot_core::approvals::Decision;
use serde_json::Value;

pub async fn index() -> laravel::Result<Json<Vec<Value>>> {
    Ok(Json(service::list().await?))
}

pub async fn approve(Params(id): Params<i64>) -> laravel::Result<Json<Value>> {
    Ok(Json(service::decide(id, Decision::Approved).await?))
}

pub async fn deny(Params(id): Params<i64>) -> laravel::Result<Json<Value>> {
    Ok(Json(service::decide(id, Decision::Denied).await?))
}
