//! The ask endpoint (spec #25): one plain-language question in, the data that answers it and
//! the reasoning model's wording out. The handler decodes the request and maps [`service`]
//! outcomes to HTTP (ADR-0013).

pub mod service;

use laravel::container::Inject;
use laravel::prelude::*;
use penny_pilot_adapters::model::Models;
use penny_pilot_api::AskReply;
use penny_pilot_core::Violation;

use crate::error::ApiError;

#[laravel::input]
pub struct AskInput {
    pub question: String,
}

/// A blank question would make the model invent a subject, so it is refused before any call.
impl AskInput {
    fn question(&self) -> Result<String, ApiError> {
        let question = self.question.trim();

        if question.is_empty() {
            return Err(ApiError::invalid(Violation::new(
                "question",
                "A question needs some words.",
            )));
        }

        Ok(question.to_owned())
    }
}

pub async fn store(models: Inject<Models>, request: Request) -> laravel::Result<Json<AskReply>> {
    let input: AskInput = request.parse()?;

    Ok(Json(service::answer(&models, &input.question()?).await?))
}
