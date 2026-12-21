//! Alert use-cases shared by the HTTP handlers, the `alerts:run` command and, later, the MCP tools
//! (ADR-0013). A condition is computed from the rows already stored and stored once per subject and
//! month; when the user configured a webhook, it is queued for one post per attempt (spec #25).

use chrono::{Days, Months, NaiveDate};
use laravel_currency::Currency;
use penny_pilot_adapters::webhook::WebhookSender;
use penny_pilot_core::Violation;
use penny_pilot_core::alerts::{self, Alert, Delivery, NewAlert, WebhookStatus};
use penny_pilot_core::budgets::Period;
use penny_pilot_core::scheduled;
use penny_pilot_core::transactions::{Transaction, TransactionType};
use penny_pilot_core::webhooks::Webhook;
use penny_pilot_persistence::accounts::Accounts;
use penny_pilot_persistence::alerts::Alerts;
use penny_pilot_persistence::categories::Categories;
use penny_pilot_persistence::config::RuntimeConfigs;
use penny_pilot_persistence::scheduled::ScheduledTransactions;
use penny_pilot_persistence::transactions::Transactions;
use penny_pilot_persistence::webhooks::Webhooks;

use crate::alerts::jobs;
use crate::error::ApiError;

/// Every stored alert, newest first.
pub async fn list() -> laravel::Result<Vec<Alert>> {
    Alerts.list().await
}

/// Reads or dismisses one alert. `None` leaves that state alone; `Some(false)` clears it.
pub async fn update(
    id: i64,
    read: Option<bool>,
    dismissed: Option<bool>,
) -> Result<Alert, ApiError> {
    let now = stamp();
    let alert = Alerts.find(id).await?.ok_or(ApiError::Missing)?;

    Alerts
        .set_state(
            id,
            read.map_or(alert.read_at, |read| read.then_some(now)),
            dismissed.map_or(alert.dismissed_at, |dismissed| dismissed.then_some(now)),
        )
        .await?
        .ok_or(ApiError::Missing)
}

/// The conditions one saved expense puts its categories in: past the month's target, approaching it,
/// or far above what the category spent in the three months before (story 27).
///
/// limit: a budget condition is read when an expense is saved, so a target set or lowered after the
/// spend alerts on the next expense of that month. Revisit when a run re-evaluates every month.
pub async fn after_expense(transaction: &Transaction) -> Result<(), ApiError> {
    if transaction.transaction_type != TransactionType::Expense {
        return Ok(());
    }

    let Some(account) = Accounts.find(transaction.account_id).await? else {
        return Ok(());
    };
    let currency = account.currency;
    let period = Period::of(transaction.occurred_at);

    let view = crate::budgets::service::view(period, currency).await?;
    let mut fired = alerts::budget_alerts(&Categories.list().await?, &view);
    fired.extend(unusual(transaction, currency, period).await?);

    create_all(fired).await?;

    Ok(())
}

/// Whether the expense is unusual beside its category's recent months. The average counts the three
/// months before the one it falls in, which is the window the app read for it.
async fn unusual(
    transaction: &Transaction,
    currency: Currency,
    period: Period,
) -> Result<Vec<NewAlert>, ApiError> {
    let accounts = Accounts.list().await?;
    let lines =
        crate::budgets::service::spend(std::slice::from_ref(transaction), &accounts, currency);
    if lines.is_empty() {
        return Ok(Vec::new());
    }

    let from = period
        .first_day()
        .checked_sub_months(Months::new(3))
        .ok_or_else(|| {
            ApiError::invalid(Violation::new(
                "occurred_at",
                "The three months before this spend are off the calendar.",
            ))
        })?;
    let history = Transactions.between_dates(from, period.first_day()).await?;
    // `spend` already answers one total per category and month, which is the average's unit.
    let trailing = crate::budgets::service::spend(&history, &accounts, currency);
    let config = RuntimeConfigs.get().await?;

    Ok(lines
        .iter()
        .filter_map(|line| alerts::unusual_spend(line, &trailing, currency, &config))
        .collect())
}

/// The conditions no request can trigger: a scheduled transaction due within the lead time (story
/// 27), plus the posts a lost dispatch left waiting. `today` is the day the run counts from, so a
/// test moves the clock instead of waiting.
pub async fn run(today: NaiveDate) -> Result<Vec<Alert>, ApiError> {
    let to = today
        .checked_add_days(Days::new(alerts::LEAD_DAYS as u64))
        .unwrap_or(NaiveDate::MAX);
    let occurrences = scheduled::upcoming(&ScheduledTransactions.list().await?, today, to)
        .map_err(ApiError::invalid)?;

    let created = create_all(alerts::upcoming_alerts(&occurrences, today)).await?;
    queue_unposted().await?;

    Ok(created)
}

/// Queues the post of every alert still waiting for its first attempt. The queue is durable, so this
/// only catches the alert whose dispatch with the request that fired it was lost; an alert whose job
/// is still queued is offered to its worker twice, and the second run answers `sent` and stops.
async fn queue_unposted() -> Result<(), ApiError> {
    for id in Alerts.unattempted().await? {
        if let Some(alert) = Alerts.find(id).await? {
            jobs::enqueue(&alert).await;
        }
    }

    Ok(())
}

/// Stores every condition that fired, skipping one that already fired for the same subject and
/// month, and queues its post when a webhook is configured.
async fn create_all(fired: Vec<NewAlert>) -> Result<Vec<Alert>, ApiError> {
    if fired.is_empty() {
        return Ok(Vec::new());
    }

    let delivery = if Webhooks.list().await?.is_empty() {
        Delivery::unconfigured()
    } else {
        Delivery::queued()
    };

    let mut created = Vec::new();
    for alert in fired {
        let Some(stored) = Alerts.create(&alert, &delivery, stamp()).await? else {
            continue;
        };

        if stored.webhook.status == WebhookStatus::Pending {
            jobs::enqueue(&stored).await;
        }

        created.push(stored);
    }

    Ok(created)
}

/// Posts one alert to every configured webhook, in the order they were stored. The first refusal
/// decides the outcome; the retry posts to all of them again.
pub async fn deliver(
    sender: &WebhookSender,
    alert: &Alert,
    webhooks: &[Webhook],
) -> Result<(), String> {
    let body = alert.webhook_body();
    for webhook in webhooks {
        sender.send(&webhook.url, &body).await?;
    }

    Ok(())
}

/// The UTC day a run counts from, read through the framework clock so a test can move it.
pub fn today() -> NaiveDate {
    let today = laravel::now().date().to_string();

    NaiveDate::parse_from_str(&today, "%Y-%m-%d").expect("the clock names a calendar day")
}

/// When the user read or dismissed the alert, in the Unix seconds every timestamp column stores.
fn stamp() -> i64 {
    laravel::now().timestamp().as_second()
}
