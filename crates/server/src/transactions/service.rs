//! Transaction use-cases shared by the HTTP handlers and, later, the MCP tools (ADR-0013).

use laravel::validation::InvalidInput;
use penny_pilot_core::Error;
use penny_pilot_core::ports::ModelProvider;
use penny_pilot_core::transactions::{NewTransaction, SourceFields, Transaction, TransactionType};
use penny_pilot_persistence::accounts::Accounts;
use penny_pilot_persistence::categories::Categories;
use penny_pilot_persistence::merchants::Merchants;
use penny_pilot_persistence::transactions::Transactions;

use crate::error::ApiError;
use crate::transactions::jobs;

pub async fn list() -> laravel::Result<Vec<Transaction>> {
    Transactions.list().await
}

pub async fn find(id: i64) -> Result<Transaction, ApiError> {
    Transactions.find(id).await?.ok_or(ApiError::Missing)
}

pub async fn create(transaction: NewTransaction) -> Result<Transaction, ApiError> {
    check_references(&transaction).await?;
    check_source(&transaction, None).await?;

    let created = Transactions.create(&transaction).await?;
    enqueue_categorization(&created).await;
    notify_alerts(&created).await;

    Ok(created)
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

    let replaced = transaction.clone().into_transaction(id);
    // A replace runs the job again when the transaction still needs a category and either did
    // not need one before or carries text no run has seen yet (ADR-0007).
    let reclassify = needs_categorization(&replaced)
        && (!needs_categorization(&stored)
            || classification_inputs(&stored) != classification_inputs(&replaced));

    if !Transactions.replace(id, &transaction).await? {
        return Err(ApiError::Missing);
    }

    if reclassify {
        enqueue_categorization(&replaced).await;
    }

    notify_alerts(&replaced).await;

    Ok(replaced)
}

/// Reading the alerts must not fail a save that is already stored, so a failure here is logged. The
/// rules dedupe, so a replace firing the same condition again adds no second alert.
async fn notify_alerts(transaction: &Transaction) {
    if let Err(error) = crate::alerts::service::after_expense(transaction).await {
        tracing::error!(
            transaction_id = transaction.id,
            ?error,
            "Could not evaluate alerts"
        );
    }
}

/// A category assigned after the save is what makes the expense count against a budget, so the alert
/// rules read the transaction again once it has one.
async fn notify_alerts_after_categorization(transaction_id: i64) {
    match Transactions.find(transaction_id).await {
        Ok(Some(transaction)) => notify_alerts(&transaction).await,
        Ok(None) => {}
        Err(error) => tracing::error!(
            transaction_id,
            %error,
            "Could not read the categorized transaction to evaluate alerts"
        ),
    }
}

/// One job per transaction that still needs a category (ADR-0007). Only the queue write happens
/// here, never a model call, so saving stays fast. A queue failure is logged instead of failing
/// a save that is already stored; the transaction then waits in the review queue.
async fn enqueue_categorization(transaction: &Transaction) {
    if !needs_categorization(transaction) {
        return;
    }

    let dispatched = jobs::CategorizeTransaction {
        transaction_id: transaction.id,
    }
    .dispatch()
    .await;

    if let Err(error) = dispatched {
        tracing::error!(
            transaction_id = transaction.id,
            %error,
            "Could not enqueue auto-categorization"
        );
    }
}

/// Whether a transaction waits for a category: an income or expense without one and without
/// split lines, which name their own categories (ADR-0002).
fn needs_categorization(transaction: &Transaction) -> bool {
    transaction.transaction_type != TransactionType::Transfer
        && transaction.category_id.is_none()
        && transaction.splits.is_empty()
}

/// What a rule or a model reads about a transaction, so a replace that changes none of it does
/// not ask for a second run.
fn classification_inputs(
    transaction: &Transaction,
) -> (Option<i64>, Option<&SourceFields>, Option<&str>) {
    (
        transaction.merchant_id,
        transaction.source.as_ref(),
        transaction.note.as_deref(),
    )
}

/// What one auto-categorization run did (ADR-0007).
pub enum Categorization {
    /// No model is configured, so the job parks and the transaction stays pending.
    Pending,
    /// The run finished: the transaction carries a category now, or it stays uncategorized
    /// because the suggestion did not clear the threshold or named no live category.
    Done,
}

/// Categorizes one transaction from its merchant's rule or, failing that, the classifier's
/// suggestion gated by the configured confidence threshold (ADR-0006, ADR-0007, ADR-0008). A
/// category is what makes an expense count against a budget, so the alert rules read the
/// transaction again once it has one.
pub async fn auto_categorize(
    transaction_id: i64,
    classifier: &dyn ModelProvider,
    threshold: f32,
) -> laravel::Result<Categorization> {
    let Some(transaction) = Transactions.find(transaction_id).await? else {
        return Ok(Categorization::Done);
    };

    if !needs_categorization(&transaction) {
        return Ok(Categorization::Done);
    }

    if let Some(category_id) = taught_rule(&transaction).await? {
        Transactions
            .set_category(transaction_id, category_id)
            .await?;
        notify_alerts_after_categorization(transaction_id).await;

        return Ok(Categorization::Done);
    }

    let Some(text) = merchant_text(&transaction).await? else {
        return Ok(Categorization::Done);
    };

    let suggestion = match classifier.classify(&text).await {
        Ok(suggestion) => suggestion,
        Err(Error::ModelNotConfigured) => return Ok(Categorization::Pending),
        Err(error) => return Err(error.into()),
    };

    if suggestion.confidence < threshold {
        return Ok(Categorization::Done);
    }

    if let Some(category_id) = category_named(&suggestion.category).await? {
        Transactions
            .set_category(transaction_id, category_id)
            .await?;
        notify_alerts_after_categorization(transaction_id).await;
    }

    Ok(Categorization::Done)
}

/// The category a taught merchant rule gives this transaction. A rule is deterministic, so it
/// runs before the model and needs no confidence (ADR-0006, ADR-0008); a rule naming a category
/// that is gone is no rule.
async fn taught_rule(transaction: &Transaction) -> laravel::Result<Option<i64>> {
    let Some(merchant_id) = transaction.merchant_id else {
        return Ok(None);
    };

    let Some(rule) = Merchants.rule(merchant_id).await? else {
        return Ok(None);
    };

    Ok(Categories
        .find(rule.category_id)
        .await?
        .map(|category| category.id))
}

/// The text the model classifies: the merchant's canonical name, else the first raw field the
/// source sent, else the note (ADR-0008).
async fn merchant_text(transaction: &Transaction) -> laravel::Result<Option<String>> {
    if let Some(merchant_id) = transaction.merchant_id
        && let Some(merchant) = Merchants.find(merchant_id).await?
    {
        return Ok(Some(merchant.name));
    }

    let source = transaction.source.clone().unwrap_or_default();

    Ok([
        source.name,
        source.description,
        source.memo,
        source.reference,
        transaction.note.clone(),
    ]
    .into_iter()
    .flatten()
    .map(|text| text.trim().to_owned())
    .find(|text| !text.is_empty()))
}

/// The one live category a suggestion names, matched without regard to case or padding. A name
/// that is unknown or shared by several categories answers nothing, so nothing is guessed.
async fn category_named(name: &str) -> laravel::Result<Option<i64>> {
    let name = name.trim().to_lowercase();
    let mut matched = Categories
        .list()
        .await?
        .into_iter()
        .filter(|category| category.name.to_lowercase() == name);

    match (matched.next(), matched.next()) {
        (Some(category), None) => Ok(Some(category.id)),
        _ => Ok(None),
    }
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
