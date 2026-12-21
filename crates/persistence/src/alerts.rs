//! The alert repository: stored rows as `core::alerts::Alert` (ADR-0013). One condition fires once
//! per subject and month, which the unique `dedupe_key` enforces rather than the writer.

use laravel::db::{self, col};
use laravel_currency::Currency;
use penny_pilot_core::Violation;
use penny_pilot_core::alerts::{Alert, Delivery, Kind, NewAlert, WebhookStatus};
use penny_pilot_core::budgets::Period;

pub struct Alerts;

impl Alerts {
    /// Every stored alert, newest first.
    pub async fn list(&self) -> laravel::Result<Vec<Alert>> {
        let rows = db::table("alert")
            .select(COLUMNS)
            .order_by(col("id").desc())
            .get::<Stored>()
            .await?;

        rows.into_iter().map(stored).collect()
    }

    pub async fn find(&self, id: i64) -> laravel::Result<Option<Alert>> {
        let row = db::table("alert")
            .select(COLUMNS)
            .filter(col("id").eq(id))
            .first::<Stored>()
            .await?;

        row.map(stored).transpose()
    }

    /// Stores the alert, or answers `None` when that condition already fired for the same subject
    /// and month, so a caller can tell a new alert from a repeated one.
    pub async fn create(
        &self,
        alert: &NewAlert,
        delivery: &Delivery,
    ) -> laravel::Result<Option<Alert>> {
        let kind = alert.kind.as_str();
        let key = alert.key();
        let currency = alert.currency.code();
        let category_id = alert.category_id;
        let period = alert.period.as_key();
        let amount_minor = alert.amount_minor;
        let status = delivery.status.as_str();
        let attempts = delivery.attempts;

        let inserted = db::query!(
            "INSERT OR IGNORE INTO alert (kind, dedupe_key, currency, category_id, period, amount_minor, webhook_status, webhook_attempts, created_at, updated_at) \
             VALUES ({kind}, {key}, {currency}, {category_id}, {period}, {amount_minor}, {status}, {attempts}, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)"
        )
        .statement()
        .await?
        .rows_affected();

        if inserted == 0 {
            return Ok(None);
        }

        let row = db::table("alert")
            .select(COLUMNS)
            .filter(col("dedupe_key").eq(key.as_str()))
            .first::<Stored>()
            .await?;

        row.map(stored).transpose()
    }

    /// When the user read the alert, or `None` to mark it unread again.
    pub async fn set_read(&self, id: i64, at: Option<i64>) -> laravel::Result<Option<Alert>> {
        let updated = db::query!(
            "UPDATE alert SET read_at = {at}, updated_at = CURRENT_TIMESTAMP WHERE id = {id}"
        )
        .statement()
        .await?
        .rows_affected();

        if updated == 0 {
            return Ok(None);
        }

        self.find(id).await
    }

    /// When the user dismissed the alert, or `None` to bring it back.
    pub async fn set_dismissed(&self, id: i64, at: Option<i64>) -> laravel::Result<Option<Alert>> {
        let updated = db::query!(
            "UPDATE alert SET dismissed_at = {at}, updated_at = CURRENT_TIMESTAMP WHERE id = {id}"
        )
        .statement()
        .await?
        .rows_affected();

        if updated == 0 {
            return Ok(None);
        }

        self.find(id).await
    }

    /// Counts one post attempt and keeps why the last one failed, so the alert carries its own
    /// delivery history. Whether that attempt was the last depends on the policy the caller reads,
    /// so the outcome is recorded separately.
    pub async fn record_attempt(
        &self,
        id: i64,
        error: Option<&str>,
    ) -> laravel::Result<Option<Alert>> {
        let updated = db::query!(
            "UPDATE alert SET webhook_attempts = webhook_attempts + 1, webhook_status = 'pending', \
             webhook_error = {error}, updated_at = CURRENT_TIMESTAMP WHERE id = {id}"
        )
        .statement()
        .await?
        .rows_affected();

        if updated == 0 {
            return Ok(None);
        }

        self.find(id).await
    }

    /// Where the post for the alert ended up: sent, or failed once the attempts ran out.
    pub async fn set_status(
        &self,
        id: i64,
        status: WebhookStatus,
    ) -> laravel::Result<Option<Alert>> {
        let status = status.as_str();
        let updated = db::query!(
            "UPDATE alert SET webhook_status = {status}, updated_at = CURRENT_TIMESTAMP WHERE id = {id}"
        )
        .statement()
        .await?
        .rows_affected();

        if updated == 0 {
            return Ok(None);
        }

        self.find(id).await
    }
}

const COLUMNS: [&str; 11] = [
    "id",
    "kind",
    "currency",
    "category_id",
    "period",
    "amount_minor",
    "read_at",
    "dismissed_at",
    "webhook_status",
    "webhook_attempts",
    "webhook_error",
];

type Stored = (
    i64,
    String,
    String,
    Option<i64>,
    String,
    i64,
    Option<i64>,
    Option<i64>,
    String,
    i64,
    Option<String>,
);

/// A row as a domain alert. A stored code this version cannot read is refused instead of served, so
/// a hand-edited database cannot answer with a condition the app does not know.
fn stored(row: Stored) -> laravel::Result<Alert> {
    let (
        id,
        kind,
        currency,
        category_id,
        period,
        amount_minor,
        read_at,
        dismissed_at,
        status,
        attempts,
        error,
    ) = row;

    Ok(Alert {
        id,
        kind: Kind::parse(&kind)?,
        currency: Currency::of(&currency)
            .map_err(|error| Violation::new("currency", error.to_string()))?,
        category_id,
        period: Period::parse(&period)?,
        amount_minor,
        read_at,
        dismissed_at,
        webhook: Delivery {
            status: WebhookStatus::parse(&status)?,
            attempts: u32::try_from(attempts).unwrap_or(u32::MAX),
            error,
        },
    })
}
