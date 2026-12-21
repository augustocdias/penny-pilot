//! End-to-end alerts (spec #25, stories 27 to 29): the four conditions, the dedupe that keeps each
//! one to a single alert per period, the read and dismiss state, and the webhook post with the retry
//! policy `config.toml` sets.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use laravel::Application;
use laravel::db;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use penny_pilot_adapters::model::Models;
use penny_pilot_core::ports::SecretStore;
use penny_pilot_server::bootstrap::{AppConfig, configure_with};
use penny_pilot_test_support::{FakeModel, FakeSecretStore};

const CONFIG: &str = r#"
[app]
bind = "127.0.0.1:8787"
database_path = "DATABASE_PATH"

[model]
provider = "none"
"#;

fn boot() -> Application {
    boot_in(Models::default())
}

/// The same boot with a classifier, so a saved transaction can be categorized by the worker.
fn boot_with_a_model() -> Application {
    boot_in(Models::with_classifier(FakeModel::new("Food", 0.9)))
}

fn boot_in(models: Models) -> Application {
    // Leaked on purpose: the application and its SQLite file outlive this call.
    let dir = tempfile::tempdir().expect("a temp dir").keep();
    let database = dir.join("penny-pilot.sqlite");
    let config_path = dir.join("config.toml");
    let toml = CONFIG.replace("DATABASE_PATH", &database.display().to_string());
    std::fs::write(&config_path, toml).expect("the config file");

    let config = AppConfig::load(Some(&config_path)).expect("the configuration loads");
    let secrets: Arc<dyn SecretStore> = FakeSecretStore::with("unused_api_key", "unused");

    configure_with(config, models, secrets, &dir)
        .expect("the application builds")
        .for_testing(&dir)
        .refresh_database()
        .create()
}

/// A webhook receiver on a loopback port the operating system picks: it counts the posts it was
/// sent, keeps their JSON bodies, and answers every one with the status the test chose.
struct Receiver {
    url: String,
    posts: Arc<AtomicUsize>,
    bodies: Arc<Mutex<Vec<serde_json::Value>>>,
}

impl Receiver {
    fn start(status: u16) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
        let address = listener.local_addr().expect("the bound address");
        let posts = Arc::new(AtomicUsize::new(0));
        let bodies = Arc::new(Mutex::new(Vec::new()));

        let seen = Arc::clone(&posts);
        let kept = Arc::clone(&bodies);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let seen = Arc::clone(&seen);
                let kept = Arc::clone(&kept);
                std::thread::spawn(move || {
                    let body = received_body(&mut stream);
                    if let Some(body) = body {
                        kept.lock().expect("the bodies").push(body);
                    }
                    seen.fetch_add(1, Ordering::SeqCst);
                    let _ = stream.write_all(reply(status).as_bytes());
                });
            }
        });

        Self {
            url: format!("http://{address}/hook"),
            posts,
            bodies,
        }
    }

    fn posts(&self) -> usize {
        self.posts.load(Ordering::SeqCst)
    }

    fn bodies(&self) -> Vec<serde_json::Value> {
        self.bodies.lock().expect("the bodies").clone()
    }
}

/// The JSON body of one HTTP request, or `None` when it carried none.
fn received_body(stream: &mut TcpStream) -> Option<serde_json::Value> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 1024];
    while !buffer.windows(4).any(|window| window == b"\r\n\r\n") {
        let read = stream.read(&mut chunk).ok()?;
        if read == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..read]);
    }

    let headers = String::from_utf8_lossy(&buffer).to_lowercase();
    let length: usize = headers
        .lines()
        .find_map(|line| line.strip_prefix("content-length:"))
        .and_then(|value| value.trim().parse().ok())?;
    let start = buffer.windows(4).position(|window| window == b"\r\n\r\n")? + 4;
    while buffer.len() < start + length {
        let read = stream.read(&mut chunk).ok()?;
        if read == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..read]);
    }

    serde_json::from_slice(&buffer[start..]).ok()
}

fn reply(status: u16) -> String {
    format!("HTTP/1.1 {status} X\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
}

async fn account(app: &Application) -> i64 {
    app.post("/api/accounts")
        .json(json!({ "name": "Everyday", "type": "checking", "currency": "EUR" }))
        .await
        .assert_created()
        .json()["id"]
        .as_i64()
        .expect("the created account id")
}

async fn category(app: &Application, name: &str) -> i64 {
    app.get("/api/categories")
        .await
        .assert_ok()
        .json()
        .as_array()
        .expect("a list of categories")
        .iter()
        .find(|category| category["name"] == name)
        .unwrap_or_else(|| panic!("a category named {name}"))["id"]
        .as_i64()
        .expect("the category id")
}

async fn set_budget(app: &Application, category_id: i64, amount_minor: i64) {
    app.put("/api/budgets")
        .json(json!({
            "category_id": category_id,
            "period": "2026-12",
            "amount_minor": amount_minor,
            "currency": "EUR"
        }))
        .await
        .assert_ok();
}

async fn expense(
    app: &Application,
    account_id: i64,
    category_id: i64,
    amount_minor: i64,
    occurred_at: &str,
) {
    app.post("/api/transactions")
        .json(json!({
            "type": "expense",
            "amount_minor": amount_minor,
            "occurred_at": occurred_at,
            "account_id": account_id,
            "category_id": category_id
        }))
        .await
        .assert_created();
}

async fn alert_list(app: &Application) -> Vec<serde_json::Value> {
    app.get("/api/alerts")
        .await
        .assert_ok()
        .json()
        .as_array()
        .expect("a list of alerts")
        .clone()
}

#[laravel::test(app = boot)]
async fn an_expense_past_its_target_fires_one_over_budget_alert(app: Application) {
    let everyday = account(&app).await;
    let food = category(&app, "Food").await;
    set_budget(&app, food, 10_000).await;

    expense(&app, everyday, food, 12_000, "2026-12-05").await;

    let alerts = alert_list(&app).await;
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0]["kind"], "over_budget");
    assert_eq!(alerts[0]["category_id"], food);
    assert_eq!(alerts[0]["period"], "2026-12");
    assert_eq!(alerts[0]["currency"], "EUR");
    assert_eq!(alerts[0]["amount_minor"], 12_000);
    assert_eq!(alerts[0]["read_at"], serde_json::Value::Null);
    assert_eq!(alerts[0]["dismissed_at"], serde_json::Value::Null);
    assert_eq!(alerts[0]["webhook"]["status"], "none");

    // The same condition in the same month is the alert already fired, not a second one.
    expense(&app, everyday, food, 4_000, "2026-12-06").await;

    assert_eq!(alert_list(&app).await.len(), 1);
    app.assert_database_count("alert", 1).await;
}

#[laravel::test(app = boot)]
async fn four_fifths_of_a_target_fires_the_approaching_alert(app: Application) {
    let everyday = account(&app).await;
    let food = category(&app, "Food").await;
    set_budget(&app, food, 10_000).await;

    expense(&app, everyday, food, 7_900, "2026-12-05").await;
    assert!(alert_list(&app).await.is_empty());

    expense(&app, everyday, food, 100, "2026-12-06").await;

    let alerts = alert_list(&app).await;
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0]["kind"], "approaching_budget");
    assert_eq!(alerts[0]["amount_minor"], 8_000);
}

#[laravel::test(app = boot)]
async fn an_expense_past_three_times_the_recent_average_is_unusual(app: Application) {
    let everyday = account(&app).await;
    let food = category(&app, "Food").await;

    for month in ["2026-09", "2026-10", "2026-11"] {
        expense(&app, everyday, food, 2_000, &format!("{month}-10")).await;
    }

    // Three times the 2 000 average is 6 000, which the threshold is not.
    expense(&app, everyday, food, 6_000, "2026-12-05").await;
    assert!(alert_list(&app).await.is_empty());

    expense(&app, everyday, food, 6_100, "2026-12-06").await;

    let alerts = alert_list(&app).await;
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0]["kind"], "unusual_spend");
    assert_eq!(alerts[0]["amount_minor"], 6_100);
}

#[laravel::test(app = boot)]
async fn a_category_with_no_history_needs_a_configured_threshold(app: Application) {
    let everyday = account(&app).await;
    let food = category(&app, "Food").await;

    expense(&app, everyday, food, 900_000, "2026-12-05").await;
    assert!(alert_list(&app).await.is_empty());

    app.put("/api/config")
        .json(json!({
            "budget_rollover": false,
            "unusual_spend_multiplier": 3.0,
            "unusual_spend_threshold_minor": 20_000
        }))
        .await
        .assert_ok();

    expense(&app, everyday, food, 20_000, "2026-12-06").await;
    assert!(
        alert_list(&app).await.is_empty(),
        "the threshold is passed, not reached"
    );

    expense(&app, everyday, food, 25_000, "2026-12-07").await;

    let alerts = alert_list(&app).await;
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0]["kind"], "unusual_spend");
}

#[laravel::test(app = boot)]
async fn an_alert_is_read_cleared_and_dismissed(app: Application) {
    let everyday = account(&app).await;
    let food = category(&app, "Food").await;
    set_budget(&app, food, 10_000).await;
    expense(&app, everyday, food, 8_000, "2026-12-05").await;

    let id = alert_list(&app).await[0]["id"]
        .as_i64()
        .expect("an alert id");

    let read = app
        .patch(format!("/api/alerts/{id}"))
        .json(json!({ "read": true }))
        .await
        .assert_ok()
        .json()
        .clone();
    assert!(
        read["read_at"].as_i64().is_some(),
        "reading stamps the alert"
    );
    assert_eq!(read["dismissed_at"], serde_json::Value::Null);

    let dismissed = app
        .patch(format!("/api/alerts/{id}"))
        .json(json!({ "dismissed": true }))
        .await
        .assert_ok()
        .json()
        .clone();
    assert!(dismissed["dismissed_at"].as_i64().is_some());
    assert!(dismissed["read_at"].as_i64().is_some());

    let listed = alert_list(&app).await;
    assert!(listed[0]["read_at"].as_i64().is_some());
    assert!(listed[0]["dismissed_at"].as_i64().is_some());

    let unread = app
        .patch(format!("/api/alerts/{id}"))
        .json(json!({ "read": false }))
        .await
        .assert_ok()
        .json()
        .clone();
    assert_eq!(unread["read_at"], serde_json::Value::Null);

    app.patch("/api/alerts/999999")
        .json(json!({ "read": true }))
        .await
        .assert_not_found();
}

#[laravel::test(app = boot)]
async fn the_daily_run_announces_the_rules_due_within_three_days(app: Application) {
    let food = category(&app, "Food").await;
    app.travel_to(
        "2026-12-21T09:00:00Z"
            .parse::<laravel::time::Timestamp>()
            .expect("a date"),
    );

    for (next_date, amount_minor) in [
        ("2026-12-21", 12_000),
        ("2026-12-24", 8_000),
        ("2026-12-25", 30_000),
    ] {
        app.post("/api/scheduled-transactions")
            .json(json!({
                "amount_minor": amount_minor,
                "currency": "EUR",
                "category_id": food,
                "cadence": "monthly",
                "interval": 1,
                "next_date": next_date
            }))
            .await
            .assert_created();
    }

    app.command("alerts:run").await.assert_successful();

    let alerts = alert_list(&app).await;
    assert_eq!(alerts.len(), 2, "the rule due on the fourth day is not yet");
    let amounts: Vec<i64> = alerts
        .iter()
        .map(|alert| alert["amount_minor"].as_i64().expect("an amount"))
        .collect();
    assert_eq!(amounts, [8_000, 12_000]);
    assert_eq!(
        alerts
            .iter()
            .filter(|alert| alert["kind"] == "upcoming_scheduled")
            .count(),
        2
    );

    // A second run is the same alert, not another one.
    app.command("alerts:run").await.assert_successful();
    assert_eq!(alert_list(&app).await.len(), 2);
    app.assert_database_count("alert", 2).await;
}

#[laravel::test(app = boot_with_a_model)]
async fn an_expense_the_worker_categorizes_fires_its_budget_alert(app: Application) {
    let everyday = account(&app).await;
    let food = category(&app, "Food").await;
    set_budget(&app, food, 10_000).await;

    // Saved without a category, so nothing counts against the target yet.
    app.post("/api/transactions")
        .json(json!({
            "type": "expense",
            "amount_minor": 12_000,
            "occurred_at": "2026-12-05",
            "account_id": everyday,
            "note": "STARBUCKS #04728"
        }))
        .await
        .assert_created();
    assert!(alert_list(&app).await.is_empty());

    app.command("queue:work --stop-when-empty")
        .await
        .assert_successful();

    let alerts = alert_list(&app).await;
    assert_eq!(alerts.len(), 1, "the category the worker assigned counts");
    assert_eq!(alerts[0]["kind"], "over_budget");
    assert_eq!(alerts[0]["category_id"], food);
}

#[laravel::test(app = boot)]
async fn the_daily_run_queues_a_post_whose_dispatch_was_lost(app: Application) {
    let receiver = Receiver::start(200);
    let everyday = account(&app).await;
    let food = category(&app, "Food").await;
    set_budget(&app, food, 10_000).await;

    app.post("/api/webhooks")
        .json(json!({ "url": receiver.url }))
        .await
        .assert_created();

    expense(&app, everyday, food, 12_000, "2026-12-05").await;

    // What a failed enqueue leaves behind: the alert, and no job to post it.
    db::query!("DELETE FROM jobs")
        .statement()
        .await
        .expect("the queued post is dropped");
    assert_eq!(alert_list(&app).await[0]["webhook"]["status"], "pending");

    app.command("alerts:run").await.assert_successful();
    app.command("queue:work --stop-when-empty")
        .await
        .assert_successful();

    assert_eq!(receiver.posts(), 1);
    let alerts = alert_list(&app).await;
    assert_eq!(alerts[0]["webhook"]["status"], "sent");
    assert_eq!(alerts[0]["webhook"]["attempts"], 1);
}

#[laravel::test(app = boot)]
async fn the_webhook_receives_the_alert_once_the_worker_runs(app: Application) {
    let receiver = Receiver::start(200);
    let everyday = account(&app).await;
    let food = category(&app, "Food").await;
    set_budget(&app, food, 10_000).await;

    app.post("/api/webhooks")
        .json(json!({ "url": receiver.url }))
        .await
        .assert_created();

    expense(&app, everyday, food, 12_000, "2026-12-05").await;

    // In-app first: the post waits for a queue worker.
    let alerts = alert_list(&app).await;
    assert_eq!(alerts[0]["webhook"]["status"], "pending");
    assert_eq!(receiver.posts(), 0);

    app.command("queue:work --stop-when-empty")
        .await
        .assert_successful();

    let alerts = alert_list(&app).await;
    assert_eq!(alerts[0]["webhook"]["status"], "sent");
    assert_eq!(alerts[0]["webhook"]["attempts"], 1);
    assert_eq!(receiver.posts(), 1);

    // The body names the event and when it fired (GLOSSARY *Webhook*), and keeps the delivery state
    // the app holds for itself out of it.
    let body = receiver.bodies().remove(0);
    assert_eq!(body["event"], "over_budget");
    assert_eq!(body["alert_id"], alerts[0]["id"]);
    assert_eq!(body["category_id"], food);
    assert_eq!(body["currency"], "EUR");
    assert_eq!(body["amount_minor"], 12_000);
    assert_eq!(body["fired_at"], alerts[0]["fired_at"]);
    assert!(body.get("webhook").is_none());
}

#[laravel::test(app = boot)]
async fn a_refused_post_is_retried_on_the_policy_and_then_marks_the_alert_failed(app: Application) {
    let receiver = Receiver::start(500);
    let everyday = account(&app).await;
    let food = category(&app, "Food").await;
    set_budget(&app, food, 10_000).await;

    app.post("/api/webhooks")
        .json(json!({ "url": receiver.url }))
        .await
        .assert_created();

    expense(&app, everyday, food, 12_000, "2026-12-05").await;

    // The default policy: five attempts, waiting 30s, 1m, 5m and 15m between them. Each wait is
    // pinned from both ends, so a shorter or a constant backoff fails the test.
    let mut attempts = 0;
    for waited in [0, 30, 60, 300, 900] {
        if waited > 0 {
            app.travel(Duration::from_secs(waited - 1));
            app.command("queue:work --stop-when-empty")
                .await
                .assert_successful();
            assert_eq!(
                receiver.posts(),
                attempts,
                "the job waits the policy's {waited}s before its next attempt"
            );

            app.travel(1.second());
        }

        app.command("queue:work --stop-when-empty")
            .await
            .assert_successful();

        attempts += 1;
        let alerts = alert_list(&app).await;
        assert_eq!(alerts[0]["webhook"]["attempts"], attempts);
        assert_eq!(receiver.posts(), attempts);
    }

    let alerts = alert_list(&app).await;
    assert_eq!(alerts[0]["webhook"]["status"], "failed");
    assert!(
        alerts[0]["webhook"]["error"]
            .as_str()
            .is_some_and(|error| error.contains("500")),
        "the failure keeps why the receiver refused it"
    );
    app.assert_database_empty("jobs").await;
    app.assert_database_count("failed_jobs", 1).await;

    // Nothing left to retry: the failed alert stays as it is.
    app.travel(1.hours());
    app.command("queue:work --stop-when-empty")
        .await
        .assert_successful();
    assert_eq!(receiver.posts(), 5);
    assert_eq!(alert_list(&app).await[0]["webhook"]["attempts"], 5);
}
