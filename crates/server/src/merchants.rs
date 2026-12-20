//! Merchant endpoints: the canonical entity, its learned patterns, text resolution and the
//! merchant → category rule (ADR-0008). The handlers only decode the request and map
//! [`service`] outcomes to HTTP (ADR-0013).

pub mod service;

use laravel::http::Created;
use laravel::prelude::*;
use penny_pilot_core::merchants::{Merchant, Pattern, Resolution, Rule};

#[laravel::input]
pub struct NewMerchant {
    pub name: String,
}

#[laravel::input]
pub struct PatternInput {
    pub pattern: String,
}

#[laravel::input]
pub struct ResolveInput {
    pub text: String,
}

#[laravel::input]
pub struct RuleInput {
    pub category_id: i64,
}

pub async fn index() -> laravel::Result<Json<Vec<Merchant>>> {
    Ok(Json(service::list().await?))
}

pub async fn show(Params(id): Params<i64>) -> laravel::Result<Json<Merchant>> {
    Ok(Json(service::find(id).await?))
}

pub async fn store(request: Request) -> laravel::Result<Created<Merchant>> {
    let input: NewMerchant = request.parse()?;

    Ok(Created(service::create(&input.name).await?))
}

pub async fn patterns(Params(id): Params<i64>) -> laravel::Result<Json<Vec<Pattern>>> {
    Ok(Json(service::patterns(id).await?))
}

pub async fn store_pattern(
    Params(id): Params<i64>,
    request: Request,
) -> laravel::Result<Created<Pattern>> {
    let input: PatternInput = request.parse()?;

    Ok(Created(service::add_pattern(id, &input.pattern).await?))
}

pub async fn update_pattern(
    Params((id, pattern)): Params<(i64, i64)>,
    request: Request,
) -> laravel::Result<Json<Pattern>> {
    let input: PatternInput = request.parse()?;

    Ok(Json(
        service::edit_pattern(id, pattern, &input.pattern).await?,
    ))
}

/// Resolves text to a merchant, or answers that it deferred because nothing or several
/// merchants matched.
pub async fn resolve(request: Request) -> laravel::Result<Json<Resolution>> {
    let input: ResolveInput = request.parse()?;

    Ok(Json(service::resolve(&input.text).await?))
}

pub async fn rule(Params(id): Params<i64>) -> laravel::Result<Json<Rule>> {
    Ok(Json(service::rule(id).await?))
}

pub async fn save_rule(
    Params(id): Params<i64>,
    request: Request,
) -> laravel::Result<Json<Rule>> {
    let input: RuleInput = request.parse()?;

    Ok(Json(service::save_rule(id, input.category_id).await?))
}
