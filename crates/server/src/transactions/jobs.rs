//! The durable auto-categorization job (ADR-0007): a transaction saved without a category is
//! categorized by a `queue:work` worker, never by the request that saved it. While no model is
//! configured the job parks, and it looks again later.

use laravel::container::Inject;
use laravel::queue::Attempt;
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
/// limit: no configuration save wakes parked jobs yet, so a parked job polls every 15 minutes
/// and is kept for at most 30 days; past that it fails and the transaction stays uncategorized
/// for the review queue. Revisit when a config save can wake parked jobs instead of polling.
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

        if let super::service::Categorization::Pending = outcome {
            tracing::info!(
                transaction_id = self.transaction_id,
                "No model is configured, so the transaction stays pending categorization"
            );
            attempt.release(15.minutes());
        }

        Ok(())
    }
}
