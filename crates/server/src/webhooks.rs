//! Webhook endpoints (ADR-0010): each stored webhook is one per-user URL. The handlers decode the
//! request and map [`service`] outcomes to HTTP (ADR-0013).

pub mod service;

use laravel::http::{Created, NoContent};
use laravel::prelude::*;
use penny_pilot_core::webhooks::{NewWebhook, Webhook};

use crate::error::ApiError;

#[laravel::input]
pub struct WebhookInput {
    pub url: String,
}

impl WebhookInput {
    pub(crate) fn into_new(self) -> Result<NewWebhook, ApiError> {
        NewWebhook { url: self.url }
            .validate()
            .map_err(ApiError::invalid)
    }
}

pub async fn index() -> laravel::Result<Json<Vec<Webhook>>> {
    Ok(Json(service::list().await?))
}

pub async fn store(request: Request) -> laravel::Result<Created<Webhook>> {
    let input: WebhookInput = request.parse()?;

    Ok(Created(service::create(input.into_new()?).await?))
}

pub async fn destroy(Params(id): Params<i64>) -> laravel::Result<NoContent> {
    service::delete(id).await?;

    Ok(NoContent)
}
