//! End-to-end budgets: a monthly target per category, a parent total derived from its children,
//! spend compared against the target, and a rollover toggle that changes only the view.

use std::sync::Arc;

use laravel::Application;
use laravel::testing::prelude::*;
use penny_pilot_adapters::model::Models;
use penny_pilot_core::ports::SecretStore;
use penny_pilot_server::bootstrap::{AppConfig, configure_with};
use penny_pilot_test_support::FakeSecretStore;

const CONFIG: &str = r#"
[app]
bind = "127.0.0.1:8787"
database_path = "DATABASE_PATH"

[model]
provider = "none"
"#;

fn boot() -> Application {
    // Leaked on purpose: the application and its SQLite file outlive this call.
    let dir = tempfile::tempdir().expect("a temp dir").keep();
    let database = dir.join("penny-pilot.sqlite");
    let config_path = dir.join("config.toml");
    let toml = CONFIG.replace("DATABASE_PATH", &database.display().to_string());
    std::fs::write(&config_path, toml).expect("the config file");

    let config = AppConfig::load(Some(&config_path)).expect("the configuration loads");
    let secrets: Arc<dyn SecretStore> = FakeSecretStore::with("unused_api_key", "unused");

    configure_with(config, Models::default(), secrets, &dir)
        .expect("the application builds")
        .for_testing(&dir)
        .refresh_database()
        .create()
}

async fn account(app: &Application, currency: &str) -> i64 {
    app.post("/api/accounts")
        .json(json!({ "name": "Everyday", "type": "checking", "currency": currency }))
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

async fn child(app: &Application, name: &str, parent_id: i64) -> i64 {
    app.post("/api/categories")
        .json(json!({ "name": name, "parent_id": parent_id }))
        .await
        .assert_created()
        .json()["id"]
        .as_i64()
        .expect("the created category id")
}

async fn set(app: &Application, category_id: i64, period: &str, amount_minor: i64) {
    app.put("/api/budgets")
        .json(json!({
            "category_id": category_id,
            "period": period,
            "amount_minor": amount_minor,
            "currency": "EUR"
        }))
        .await
        .assert_ok()
        .assert_json(json!({
            "category_id": category_id,
            "period": period,
            "amount_minor": amount_minor,
            "currency": "EUR"
        }));
}

async fn view(app: &Application, query: &str) -> serde_json::Value {
    let response = app.get(format!("/api/budgets?{query}")).await;
    response.assert_ok();

    response.json()
}

fn line(view: &serde_json::Value, category_id: i64) -> serde_json::Value {
    view["lines"]
        .as_array()
        .expect("budget lines")
        .iter()
        .find(|line| line["category_id"] == category_id)
        .unwrap_or_else(|| panic!("a budget line for category {category_id}"))
        .clone()
}

async fn set_rollover(app: &Application, rollover: bool) {
    app.put("/api/config")
        .json(json!({
            "budget_rollover": rollover,
            "unusual_spend_multiplier": 3.0,
            "unusual_spend_threshold_minor": null
        }))
        .await
        .assert_ok();
}

async fn expense(
    app: &Application,
    account_id: i64,
    amount_minor: i64,
    occurred_at: &str,
    category_id: i64,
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

#[laravel::test(app = boot)]
async fn a_budget_is_set_per_category_and_month(app: Application) {
    let food = category(&app, "Food").await;

    set(&app, food, "2026-12", 50_000).await;

    let december = view(&app, "period=2026-12&currency=EUR").await;
    assert_eq!(december["period"], "2026-12");
    assert_eq!(december["currency"], "EUR");
    assert_eq!(december["rollover"], false);
    assert_eq!(line(&december, food)["budget_minor"], 50_000);

    let november = view(&app, "period=2026-11&currency=EUR").await;
    assert_eq!(
        line(&november, food)["budget_minor"],
        serde_json::Value::Null
    );
}

#[laravel::test(app = boot)]
async fn a_month_is_set_once_per_category(app: Application) {
    let food = category(&app, "Food").await;

    set(&app, food, "2026-12", 50_000).await;
    set(&app, food, "2026-12", 60_000).await;

    let december = view(&app, "period=2026-12&currency=EUR").await;
    assert_eq!(line(&december, food)["budget_minor"], 60_000);
    app.assert_database_count("budget", 1).await;
}

#[laravel::test(app = boot)]
async fn a_parent_total_is_the_sum_of_its_children(app: Application) {
    let food = category(&app, "Food").await;
    let groceries = child(&app, "Groceries", food).await;
    let restaurants = child(&app, "Restaurants", food).await;

    set(&app, groceries, "2026-12", 15_000).await;
    set(&app, restaurants, "2026-12", 5_000).await;

    let december = view(&app, "period=2026-12&currency=EUR").await;

    assert_eq!(line(&december, food)["budget_minor"], 20_000);
    assert_eq!(line(&december, groceries)["budget_minor"], 15_000);
    assert_eq!(line(&december, restaurants)["parent_id"], food);
}

#[laravel::test(app = boot)]
async fn a_parent_takes_its_budget_from_its_children(app: Application) {
    let food = category(&app, "Food").await;
    let _groceries = child(&app, "Groceries", food).await;

    app.put("/api/budgets")
        .json(json!({
            "category_id": food,
            "period": "2026-12",
            "amount_minor": 1_000,
            "currency": "EUR"
        }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["category_id"]);

    // A category with no children keeps a target of its own.
    let transport = category(&app, "Transport").await;
    set(&app, transport, "2026-12", 4_000).await;
}

#[laravel::test(app = boot)]
async fn spend_is_compared_against_the_budget(app: Application) {
    let food = category(&app, "Food").await;
    let groceries = child(&app, "Groceries", food).await;
    let account = account(&app, "EUR").await;

    set(&app, groceries, "2026-12", 10_000).await;
    expense(&app, account, 3_000, "2026-12-05", groceries).await;

    app.post("/api/transactions")
        .json(json!({
            "type": "expense",
            "amount_minor": 2_000,
            "occurred_at": "2026-12-20",
            "account_id": account,
            "splits": [
                { "category_id": groceries, "amount_minor": 500 },
                { "category_id": food, "amount_minor": 1_500 }
            ]
        }))
        .await
        .assert_created();

    // Income in the same category is not spending.
    app.post("/api/transactions")
        .json(json!({
            "type": "income",
            "amount_minor": 90_000,
            "occurred_at": "2026-12-21",
            "account_id": account,
            "category_id": groceries
        }))
        .await
        .assert_created();

    let december = view(&app, "period=2026-12&currency=EUR").await;

    assert_eq!(line(&december, groceries)["spent_minor"], 3_500);
    assert_eq!(line(&december, groceries)["remaining_minor"], 6_500);
    assert_eq!(line(&december, food)["spent_minor"], 5_000);
    assert_eq!(line(&december, food)["remaining_minor"], 5_000);
}

#[laravel::test(app = boot)]
async fn spend_counts_only_the_days_of_the_month_it_names(app: Application) {
    let food = category(&app, "Food").await;
    let account = account(&app, "EUR").await;

    expense(&app, account, 1_000, "2026-12-01", food).await;
    expense(&app, account, 2_000, "2026-12-31", food).await;
    expense(&app, account, 4_000, "2027-01-01", food).await;

    let december = view(&app, "period=2026-12&currency=EUR").await;
    assert_eq!(line(&december, food)["spent_minor"], 3_000);

    let january = view(&app, "period=2027-01&currency=EUR").await;
    assert_eq!(line(&january, food)["spent_minor"], 4_000);
}

#[laravel::test(app = boot)]
async fn a_transaction_in_another_currency_is_not_compared(app: Application) {
    let food = category(&app, "Food").await;
    let euros = account(&app, "EUR").await;
    let dollars = account(&app, "USD").await;

    set(&app, food, "2026-12", 10_000).await;
    expense(&app, dollars, 3_000, "2026-12-05", food).await;
    expense(&app, euros, 1_000, "2026-12-05", food).await;

    let in_euros = view(&app, "period=2026-12&currency=EUR").await;
    assert_eq!(line(&in_euros, food)["spent_minor"], 1_000);
    assert_eq!(line(&in_euros, food)["remaining_minor"], 9_000);

    let in_dollars = view(&app, "period=2026-12&currency=USD").await;
    assert_eq!(line(&in_dollars, food)["spent_minor"], 3_000);
    assert_eq!(
        line(&in_dollars, food)["budget_minor"],
        serde_json::Value::Null
    );
}

#[laravel::test(app = boot)]
async fn the_stored_rollover_toggle_carries_surplus_and_never_overspend(app: Application) {
    let food = category(&app, "Food").await;
    let groceries = child(&app, "Groceries", food).await;
    let restaurants = child(&app, "Restaurants", food).await;
    let account = account(&app, "EUR").await;

    for month in ["2026-01", "2026-02"] {
        set(&app, groceries, month, 10_000).await;
        set(&app, restaurants, month, 5_000).await;
    }
    expense(&app, account, 4_000, "2026-01-10", groceries).await;
    expense(&app, account, 9_000, "2026-01-11", restaurants).await;

    let hidden = view(&app, "period=2026-02&currency=EUR").await;
    assert_eq!(hidden["rollover"], false);
    assert_eq!(line(&hidden, groceries)["carry_minor"], 0);
    assert_eq!(line(&hidden, groceries)["remaining_minor"], 10_000);

    // The toggle is stored, and every view reads it, so flipping it needs no restart.
    set_rollover(&app, true).await;
    let shown = view(&app, "period=2026-02&currency=EUR").await;
    assert_eq!(shown["rollover"], true);
    assert_eq!(line(&shown, groceries)["carry_minor"], 6_000);
    assert_eq!(line(&shown, restaurants)["carry_minor"], 0);
    // Restaurants went 4000 past January, so the parent pools 2000 rather than 6000.
    assert_eq!(line(&shown, food)["carry_minor"], 2_000);
    assert_eq!(line(&shown, groceries)["remaining_minor"], 16_000);
    assert_eq!(line(&shown, restaurants)["remaining_minor"], 5_000);
    assert_eq!(line(&shown, food)["remaining_minor"], 17_000);

    // The toggle only changes what is displayed.
    set_rollover(&app, false).await;
    let again = view(&app, "period=2026-02&currency=EUR").await;
    assert_eq!(again, hidden);
    app.assert_database_count("budget", 4).await;
}

#[laravel::test(app = boot)]
async fn a_month_before_the_first_target_still_counts_its_spend(app: Application) {
    let food = category(&app, "Food").await;
    let account = account(&app, "EUR").await;

    set(&app, food, "2027-01", 10_000).await;
    expense(&app, account, 3_000, "2026-12-05", food).await;

    let december = view(&app, "period=2026-12&currency=EUR").await;
    assert_eq!(line(&december, food)["spent_minor"], 3_000);
    assert_eq!(
        line(&december, food)["budget_minor"],
        serde_json::Value::Null
    );
}

#[laravel::test(app = boot)]
async fn a_target_in_another_currency_is_refused(app: Application) {
    let food = category(&app, "Food").await;
    set(&app, food, "2026-12", 10_000).await;

    app.put("/api/budgets")
        .json(json!({
            "category_id": food,
            "period": "2026-12",
            "amount_minor": 10_000,
            "currency": "USD"
        }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["currency"]);

    let december = view(&app, "period=2026-12&currency=EUR").await;
    assert_eq!(line(&december, food)["budget_minor"], 10_000);
}

#[laravel::test(app = boot)]
async fn a_budget_is_removed(app: Application) {
    let food = category(&app, "Food").await;
    set(&app, food, "2026-12", 5_000).await;

    app.delete(format!("/api/budgets?category_id={food}&period=2026-12"))
        .await
        .assert_no_content();

    let december = view(&app, "period=2026-12&currency=EUR").await;
    assert_eq!(
        line(&december, food)["budget_minor"],
        serde_json::Value::Null
    );

    app.delete(format!("/api/budgets?category_id={food}&period=2026-12"))
        .await
        .assert_not_found();
}

#[laravel::test(app = boot)]
async fn a_request_that_breaks_a_rule_is_refused(app: Application) {
    let food = category(&app, "Food").await;

    app.put("/api/budgets")
        .json(json!({
            "category_id": 999_999,
            "period": "2026-12",
            "amount_minor": 1_000,
            "currency": "EUR"
        }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["category_id"]);

    app.put("/api/budgets")
        .json(json!({
            "category_id": food,
            "period": "2026-13",
            "amount_minor": 1_000,
            "currency": "EUR"
        }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["period"]);

    app.put("/api/budgets")
        .json(json!({
            "category_id": food,
            "period": "2026-12",
            "amount_minor": 1_000,
            "currency": "XYZ"
        }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["currency"]);

    app.put("/api/budgets")
        .json(json!({
            "category_id": food,
            "period": "2026-12",
            "amount_minor": -1,
            "currency": "EUR"
        }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["amount_minor"]);

    app.get("/api/budgets?currency=EUR")
        .await
        .assert_unprocessable()
        .assert_invalid(&["period"]);
}
