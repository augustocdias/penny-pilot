//! Runtime configuration endpoints (ADR-0010): the per-user tunables stored in SQLite, which a
//! change applies to the next request. App/behavior settings stay in `config.toml`.

pub mod service;

use laravel::prelude::*;
use penny_pilot_core::config::RuntimeConfig;

use crate::error::ApiError;

/// The request body of a replace. Every tunable arrives, so a replace never leaves a field of the
/// stored row behind.
#[laravel::input]
pub struct RuntimeConfigInput {
    pub budget_rollover: bool,
    pub unusual_spend_multiplier: f32,
    pub unusual_spend_threshold_minor: Option<i64>,
}

impl RuntimeConfigInput {
    pub(crate) fn into_config(self) -> Result<RuntimeConfig, ApiError> {
        RuntimeConfig {
            budget_rollover: self.budget_rollover,
            unusual_spend_multiplier: self.unusual_spend_multiplier,
            unusual_spend_threshold_minor: self.unusual_spend_threshold_minor,
        }
        .validate()
        .map_err(ApiError::invalid)
    }
}

pub async fn show() -> laravel::Result<Json<RuntimeConfig>> {
    Ok(Json(service::get().await?))
}

pub async fn update(request: Request) -> laravel::Result<Json<RuntimeConfig>> {
    let input: RuntimeConfigInput = request.parse()?;

    Ok(Json(service::replace(input.into_config()?).await?))
}
