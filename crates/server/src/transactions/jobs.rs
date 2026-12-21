//! The durable auto-categorization job (ADR-0007): a transaction saved without a category is
//! categorized by a `queue:work` worker, never by the request that saved it. While no model is
//! configured the job parks, and it looks again later.

use std::collections::HashSet;

use laravel::container::Inject;
use laravel::db::{self, col, values};
use laravel::queue::Attempt;
use laravel::queue::Job;
use laravel::queue::job;
use laravel::time::ToSpan;
use penny_pilot_adapters::model::Models;

use crate::bootstrap::AppConfig;

/// One transaction awaiting auto-categorization. The payload is the id alone, so the worker
/// reads the row again and a category a person set in the meantime is never overwritten.
#[derive(Debug, laravel::queue::Queueable)]
pub struct CategorizeTransaction {
    pub transaction_id: i64,
}

/// `retry_for` replaces `tries`, because a parked job is released and a release counts as an
/// attempt: a bounded try count would fail the job while it waits for a model.
///
/// limit: a parked job polls every 15 minutes; a start wakes every parked job at once
/// ([`wake_parked`]), because a model is configured by writing `config.toml` and restarting
/// (ADR-0010). Revisit when a model can be switched on without a restart.
#[job(
    name = "transactions.categorize",
    retry_for = 30.days(),
    backoff = [30.seconds(), 2.minutes(), 10.minutes()]
)]
impl CategorizeTransaction {
    async fn handle(
        self,
        models: Inject<Models>,
        config: Inject<AppConfig>,
        attempt: &Attempt,
    ) -> laravel::Result<()> {
        let threshold = config.model.confidence_threshold;

        let outcome =
            super::service::auto_categorize(self.transaction_id, models.classifier(), threshold)
                .await?;

        match outcome {
            super::service::Categorization::Pending => {
                tracing::info!(
                    transaction_id = self.transaction_id,
                    "No model is configured, so the transaction stays pending categorization"
                );
                attempt.release(15.minutes());
            }
            super::service::Categorization::Done => {
                super::service::settled(self.transaction_id).await?;
            }
            super::service::Categorization::Superseded => {}
        }

        Ok(())
    }

    /// A job that fails for good leaves its transaction to the review queue instead of pending
    /// forever (ADR-0007).
    async fn failed(self, error: &laravel::Error) -> laravel::Result<()> {
        tracing::error!(
            transaction_id = self.transaction_id,
            %error,
            "Auto-categorization failed for good"
        );

        super::service::settled(self.transaction_id).await
    }
}

/// Makes every parked categorization job available now. A start is what applies a model
/// configuration (ADR-0010), so a parked job must not wait out its 15 minute poll after one
/// (ADR-0007). A start with no model costs one run per parked job, which parks again at once.
///
/// `available_at` is bound through `laravel::now()`, which stores the instant in the same
/// ISO-8601 text the queue writes, so the comparison and the write agree to the nanosecond.
pub async fn wake_parked() -> laravel::Result<()> {
    let now = laravel::now().timestamp();
    let changed = db::table("jobs")
        .filter(col("reserved_at").is_null())
        .filter(col("available_at").gt(now))
        .filter(col("payload").like(format!("%\"job\":\"{}\"%", CategorizeTransaction::NAME)))
        .update(values! { available_at: now })
        .await?;

    if changed > 0 {
        tracing::info!(jobs = changed, "Made parked categorization jobs available");
    }

    Ok(())
}

/// Clears a pending mark whose job is gone: a crash between the mark and the dispatch leaves one
/// behind, and nothing else would ever show that transaction in the review queue (ADR-0007).
pub async fn reconcile_pending() -> laravel::Result<()> {
    let queued: Vec<String> = db::table("jobs").select(["payload"]).get().await?;
    let queued: HashSet<i64> = queued
        .iter()
        .filter_map(|payload| categorization_job(payload))
        .collect();
    let pending: Vec<i64> = db::table("transaction")
        .select(["id"])
        .filter(col("categorization_pending").eq(true))
        .get()
        .await?;

    for id in pending.into_iter().filter(|id| !queued.contains(id)) {
        super::service::settled(id).await?;
    }

    Ok(())
}

/// The transaction a stored payload names, when that job is this application's categorization
/// one; every other job in the queue answers nothing.
fn categorization_job(payload: &str) -> Option<i64> {
    let payload: serde_json::Value = serde_json::from_str(payload).ok()?;

    if payload["job"].as_str()? != CategorizeTransaction::NAME {
        return None;
    }

    payload["data"]["transaction_id"].as_i64()
}
