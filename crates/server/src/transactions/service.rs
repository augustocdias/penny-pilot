//! Transaction use-cases shared by the HTTP handlers and, later, the MCP tools (ADR-0013).

use laravel::validation::InvalidInput;
use penny_pilot_core::Error;
use penny_pilot_core::categories::Category;
use penny_pilot_core::ports::ModelProvider;
use penny_pilot_core::transactions::{NewTransaction, Transaction, TransactionType};
use penny_pilot_persistence::accounts::Accounts;
use penny_pilot_persistence::categories::Categories;
use penny_pilot_persistence::merchants::Merchants;
use penny_pilot_persistence::transactions::Transactions;

use crate::error::ApiError;
use crate::transactions::jobs;

pub async fn list() -> laravel::Result<Vec<Transaction>> {
    Transactions.list().await
}

/// The uncategorized transactions a person triages, with the pending ones left out (ADR-0007).
pub async fn review_queue() -> laravel::Result<Vec<Transaction>> {
    Transactions.review_queue().await
}

pub async fn find(id: i64) -> Result<Transaction, ApiError> {
    Transactions.find(id).await?.ok_or(ApiError::Missing)
}

pub async fn create(transaction: NewTransaction) -> Result<Transaction, ApiError> {
    check_references(&transaction).await?;
    check_source(&transaction, None).await?;

    let created = Transactions.create(&transaction).await?;
    teach_rule(&created, true).await;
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
    let reclassify = replaced.needs_categorization()
        && (!stored.needs_categorization()
            || stored.classification_inputs() != replaced.classification_inputs());
    let corrected = stored.category_id != replaced.category_id;

    if !Transactions.replace(id, &transaction).await? {
        return Err(ApiError::Missing);
    }

    teach_rule(&replaced, corrected).await;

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

/// A confirmation or a correction of a transaction's category teaches its merchant's rule, so
/// the merchant's next transaction needs no model call (ADR-0008). A row whose category a person
/// did not change leaves a newer rule alone; the latest answer wins. A transaction with no
/// merchant or no category of its own teaches nothing.
async fn teach_rule(transaction: &Transaction, changed: bool) {
    let (Some(merchant_id), Some(category_id)) = (transaction.merchant_id, transaction.category_id)
    else {
        return;
    };

    match Merchants.rule(merchant_id).await {
        Ok(Some(rule)) if rule.category_id == category_id => {}
        Ok(Some(_)) if !changed => {}
        Ok(_) => {
            if let Err(error) = Merchants.save_rule(merchant_id, category_id).await {
                tracing::error!(
                    merchant_id,
                    category_id,
                    %error,
                    "Could not teach the merchant rule"
                );
            }
        }
        Err(error) => {
            tracing::error!(merchant_id, %error, "Could not read the merchant rule");
        }
    }
}

/// One job per transaction that still needs a category (ADR-0007). Only the queue write happens
/// here, never a model call, so saving stays fast. A queue failure is logged instead of failing
/// a save that is already stored; the transaction then waits in the review queue.
async fn enqueue_categorization(transaction: &Transaction) {
    if !transaction.needs_categorization() {
        return;
    }

    // Marked before the dispatch, so a worker that runs the job at once never clears a mark this
    // request is still about to set.
    if let Err(error) = Transactions.mark_pending(transaction.id).await {
        tracing::error!(
            transaction_id = transaction.id,
            %error,
            "Could not mark the transaction as pending categorization"
        );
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

        if let Err(error) = settled(transaction.id).await {
            tracing::error!(
                transaction_id = transaction.id,
                %error,
                "Could not clear the pending mark of a transaction with no job"
            );
        }
    }
}

/// The transaction no longer waits for a model: its job reached an answer or failed for good, so
/// the review queue shows it when no category landed (ADR-0007).
pub async fn settled(transaction_id: i64) -> laravel::Result<()> {
    Transactions.clear_pending(transaction_id).await
}

/// What one auto-categorization run did (ADR-0007).
pub enum Categorization {
    /// No model is configured, so the job parks and the transaction stays pending.
    Pending,
    /// The run finished: the transaction carries a category now, or it stays uncategorized
    /// because the suggestion did not clear the threshold or named no live category.
    Done,
    /// The transaction changed while the model answered, so this run writes nothing and the job
    /// that replace enqueued owns the pending mark.
    Superseded,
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

    if !transaction.needs_categorization() {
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

    let categories = Categories.list().await?;
    let named: Vec<String> = categories
        .iter()
        .map(|category| category.name.clone())
        .collect();

    let suggestion = match classifier.classify(&text, &named).await {
        Ok(suggestion) => suggestion,
        Err(Error::ModelNotConfigured) => return Ok(Categorization::Pending),
        Err(error) => return Err(error.into()),
    };

    if suggestion.confidence < threshold {
        return Ok(Categorization::Done);
    }

    // A replace may have rewritten what this run classified while the model answered; that
    // replace enqueued its own job, so this run writes nothing (ADR-0007).
    let Some(fresh) = Transactions.find(transaction_id).await? else {
        return Ok(Categorization::Done);
    };

    if fresh.classification_inputs() != transaction.classification_inputs() {
        tracing::info!(
            transaction_id,
            "The transaction changed while the model answered; its new job decides"
        );

        return Ok(Categorization::Superseded);
    }

    if let Some(category_id) = category_named(&categories, &suggestion.category) {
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
fn category_named(categories: &[Category], name: &str) -> Option<i64> {
    let name = name.trim().to_lowercase();
    let mut matched = categories
        .iter()
        .filter(|category| category.name.to_lowercase() == name);

    match (matched.next(), matched.next()) {
        (Some(category), None) => Some(category.id),
        _ => None,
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
