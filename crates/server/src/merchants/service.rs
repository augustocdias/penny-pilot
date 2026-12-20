//! Merchant use-cases shared by the HTTP handlers and, later, the MCP tools (ADR-0013).

use laravel::validation::InvalidInput;
use penny_pilot_core::merchants::{self, Merchant, Pattern, Resolution, Rule};
use penny_pilot_core::Violation;
use penny_pilot_persistence::categories::Categories;
use penny_pilot_persistence::merchants::Merchants;

use crate::error::ApiError;

pub async fn list() -> laravel::Result<Vec<Merchant>> {
    Merchants.list().await
}

pub async fn find(id: i64) -> Result<Merchant, ApiError> {
    Merchants.find(id).await?.ok_or(ApiError::Missing)
}

pub async fn create(name: &str) -> Result<Merchant, ApiError> {
    let name = merchants::validated_name(name).map_err(invalid)?;

    let id = Merchants.create(&name).await?;

    Ok(Merchant::new(id, name))
}

pub async fn patterns(merchant_id: i64) -> Result<Vec<Pattern>, ApiError> {
    live(merchant_id).await?;

    Ok(Merchants.patterns(merchant_id).await?)
}

pub async fn add_pattern(merchant_id: i64, pattern: &str) -> Result<Pattern, ApiError> {
    live(merchant_id).await?;
    let pattern = merchants::validated_pattern(pattern).map_err(invalid)?;

    let id = Merchants.create_pattern(merchant_id, &pattern).await?;

    Ok(Pattern::new(id, merchant_id, pattern))
}

/// Rewrites one pattern in place. Transactions keep the merchant they already resolved to, so
/// only text resolved after this write follows the new regex (ADR-0008).
pub async fn edit_pattern(
    merchant_id: i64,
    id: i64,
    pattern: &str,
) -> Result<Pattern, ApiError> {
    live(merchant_id).await?;
    let pattern = merchants::validated_pattern(pattern).map_err(invalid)?;

    if !Merchants.update_pattern(merchant_id, id, &pattern).await? {
        return Err(ApiError::Missing);
    }

    Ok(Pattern::new(id, merchant_id, pattern))
}

/// Resolves source text against every learned pattern. An ambiguity or a miss is an answer,
/// not an error: the caller defers to a human or the model instead of guessing.
pub async fn resolve(text: &str) -> laravel::Result<Resolution> {
    let known = Merchants.list().await?;
    let learned = Merchants.all_patterns().await?;

    Ok(merchants::resolve(&known, &learned, text))
}

pub async fn rule(merchant_id: i64) -> Result<Rule, ApiError> {
    live(merchant_id).await?;

    Merchants.rule(merchant_id).await?.ok_or(ApiError::Missing)
}

pub async fn save_rule(merchant_id: i64, category_id: i64) -> Result<Rule, ApiError> {
    live(merchant_id).await?;

    if Categories.find(category_id).await?.is_none() {
        return Err(ApiError::Invalid(InvalidInput::new().with(
            "category_id",
            format!("No category has id {category_id}."),
        )));
    }

    Merchants.save_rule(merchant_id, category_id).await?;

    Ok(Rule {
        merchant_id,
        category_id,
    })
}

async fn live(id: i64) -> Result<Merchant, ApiError> {
    Merchants.find(id).await?.ok_or(ApiError::Missing)
}

fn invalid(violation: Violation) -> ApiError {
    ApiError::Invalid(InvalidInput::new().with(violation.field, violation.message))
}
