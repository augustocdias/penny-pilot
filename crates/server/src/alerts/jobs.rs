//! The alert delivery job (spec #25, story 28): one post per attempt to every configured webhook,
//! retried on the policy `config.toml` sets, and marked failed once the attempts run out. It runs on
//! a `queue:work` worker, never in the request that fired the alert.

use std::time::Duration;

use laravel::container::Inject;
use laravel::queue::Attempt;
use laravel::queue::job;
use penny_pilot_adapters::webhook::WebhookSender;
use penny_pilot_core::alerts::{Alert, WebhookStatus};
use penny_pilot_persistence::alerts::Alerts;
use penny_pilot_persistence::webhooks::Webhooks;

use crate::bootstrap::{AppConfig, WebhookSection};

/// One alert waiting for its webhook post. The payload is the id alone, so a worker reads the alert
/// again and an alert the user dismissed in the meantime is still delivered only once.
#[derive(Debug, laravel::queue::Queueable)]
pub struct DeliverAlert {
    pub alert_id: i64,
}

/// `retry_for` replaces `tries`, because the number of attempts is the user's policy, not a constant
/// the job can name.
///
/// limit: the window bounds a delivery at one day. The default policy waits 30s, 1m, 5m and 15m
/// between its five attempts and fits easily; a configured backoff reaching past a day fails the
/// job before the alert's own attempts run out. Revisit when the policy can carry its own deadline.
#[job(name = "alerts.deliver", retry_for = 1.days())]
impl DeliverAlert {
    async fn handle(
        self,
        config: Inject<AppConfig>,
        sender: Inject<WebhookSender>,
        attempt: &Attempt,
    ) -> laravel::Result<()> {
        let Some(alert) = Alerts.find(self.alert_id).await? else {
            return Ok(());
        };

        if alert.webhook.status != WebhookStatus::Pending {
            return Ok(());
        }

        let webhooks = Webhooks.list().await?;
        if webhooks.is_empty() {
            Alerts.set_status(alert.id, WebhookStatus::None).await?;
            return Ok(());
        }

        let outcome = super::service::deliver(&sender, &alert, &webhooks).await;
        let error = outcome.err();
        let Some(alert) = Alerts
            .record_attempt(self.alert_id, error.as_deref())
            .await?
        else {
            return Ok(());
        };

        let Some(error) = error else {
            Alerts.set_status(alert.id, WebhookStatus::Sent).await?;
            return Ok(());
        };

        if alert.webhook.attempts >= config.webhook.max_attempts.max(1) {
            Alerts.set_status(alert.id, WebhookStatus::Failed).await?;
            attempt.fail(laravel::abort_with(
                502,
                format!("the webhook refused alert {}: {error}", alert.id),
            ));
            return Ok(());
        }

        attempt.release(Duration::from_secs(wait_before(
            &config.webhook,
            alert.webhook.attempts,
        )));

        Ok(())
    }
}

/// Queues one post for a fresh alert. An alert is stored already, so a queue failure is logged
/// instead of failing the request that fired it; the alert then stays pending without a worker.
pub async fn enqueue(alert: &Alert) {
    let queued = DeliverAlert { alert_id: alert.id }.dispatch().await;

    if let Err(error) = queued {
        tracing::error!(
            alert_id = alert.id,
            %error,
            "Could not enqueue webhook delivery"
        );
    }
}

/// How long the policy waits before the attempt after `attempts` ones. A policy that lists fewer
/// waits than attempts keeps its last one, and one that lists none retries at once.
fn wait_before(policy: &WebhookSection, attempts: u32) -> u64 {
    let waits = &policy.backoff_seconds;
    if waits.is_empty() {
        return 0;
    }

    let index = (attempts as usize).saturating_sub(1).min(waits.len() - 1);

    waits[index]
}
