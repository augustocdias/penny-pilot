//! End-to-end questions (spec #25): the reasoning model writes the query, the app counts the
//! spend it names, and every answer stays in the currency its accounts hold.

use std::sync::Arc;

use laravel::Application;
use laravel::testing::prelude::*;
use penny_pilot_adapters::model::Models;
use penny_pilot_core::ask::{Kind, Query};
use penny_pilot_core::budgets::Period;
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

/// The seed ships Food first, so a query written before the app exists can name it.
const FOOD: i64 = 1;
/// Transport is the second seed category.
const TRANSPORT: i64 = 2;

fn period(key: &str) -> Period {
    Period::parse(key).expect("a period")
}

fn query(kind: Kind, from: &str, to: &str) -> Query {
    Query {
        kind,
        from: period(from),
        to: period(to),
        category_id: None,
    }
}

fn boot(model: FakeModel) -> Application {
    boot_with(Models::with_reasoning(model))
}

fn asking(kind: Kind, from: &str, to: &str) -> Application {
    boot(
        FakeModel::new("Food", 0.9)
            .interpreting(query(kind, from, to))
            .answering("Answered from what the app counted."),
    )
}

fn boot_spend() -> Application {
    asking(Kind::Spend, "2026-01", "2026-03")
}

fn boot_food() -> Application {
    boot(
        FakeModel::new("Food", 0.9)
            .interpreting(Query {
                category_id: Some(FOOD),
                ..query(Kind::Spend, "2026-01", "2026-06")
            })
            .answering("You spent 35.00 EUR on Food."),
    )
}

fn boot_categories() -> Application {
    asking(Kind::ByCategory, "2026-01", "2026-01")
}

fn boot_month() -> Application {
    asking(Kind::MonthOverMonth, "2026-05", "2026-05")
}

fn boot_forecast() -> Application {
    asking(Kind::Forecast, "2026-01", "2026-03")
}

fn boot_echoing() -> Application {
    boot(
        FakeModel::new("Food", 0.9)
            .interpreting(query(Kind::Spend, "2026-01", "2026-03"))
            .echoing(),
    )
}

fn boot_thirteen_months() -> Application {
    asking(Kind::Spend, "2026-01", "2027-01")
}

fn boot_without_a_model() -> Application {
    boot_with(Models::default())
}

fn boot_with(models: Models) -> Application {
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

async fn account(app: &Application, name: &str, currency: &str) -> i64 {
    app.post("/api/accounts")
        .json(json!({ "name": name, "type": "checking", "currency": currency }))
        .await
        .assert_created()
        .json()["id"]
        .as_i64()
        .expect("the created account id")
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

async fn split(
    app: &Application,
    account_id: i64,
    amount_minor: i64,
    occurred_at: &str,
    lines: &[(i64, i64)],
) {
    let splits: Vec<serde_json::Value> = lines
        .iter()
        .map(|&(category_id, amount_minor)| {
            json!({ "category_id": category_id, "amount_minor": amount_minor })
        })
        .collect();

    app.post("/api/transactions")
        .json(json!({
            "type": "expense",
            "amount_minor": amount_minor,
            "occurred_at": occurred_at,
            "account_id": account_id,
            "splits": splits
        }))
        .await
        .assert_created();
}

async fn income(app: &Application, account_id: i64, amount_minor: i64, occurred_at: &str) {
    app.post("/api/transactions")
        .json(json!({
            "type": "income",
            "amount_minor": amount_minor,
            "occurred_at": occurred_at,
            "account_id": account_id
        }))
        .await
        .assert_created();
}

async fn ask(app: &Application, question: &str) -> serde_json::Value {
    let response = app
        .post("/api/ask")
        .json(json!({ "question": question }))
        .await;
    response.assert_ok();

    response.json()
}

#[laravel::test(app = boot_spend)]
async fn an_aggregate_question_answers_per_currency(app: Application) {
    let eur = account(&app, "Everyday", "EUR").await;
    let usd = account(&app, "Travel", "USD").await;
    let _gbp = account(&app, "Holidays", "GBP").await;
    let groceries = child(&app, "Groceries", FOOD).await;

    expense(&app, eur, 3_000, "2026-02-10", FOOD).await;
    split(
        &app,
        eur,
        800,
        "2026-02-11",
        &[(groceries, 300), (TRANSPORT, 500)],
    )
    .await;
    income(&app, eur, 9_000, "2026-02-12").await;
    expense(&app, usd, 5_000, "2026-02-13", FOOD).await;

    let reply = ask(&app, "how much did I spend this quarter?").await;

    assert_eq!(
        reply["query"],
        json!({ "kind": "spend", "from": "2026-01", "to": "2026-03", "category_id": null })
    );
    assert_eq!(
        reply["data"]["totals"],
        json!([
            { "currency": "EUR", "amount_minor": 3_800 },
            { "currency": "GBP", "amount_minor": 0 },
            { "currency": "USD", "amount_minor": 5_000 }
        ])
    );
    assert_eq!(reply["answer"], "Answered from what the app counted.");
}

#[laravel::test(app = boot_spend)]
async fn a_deleted_account_keeps_the_spend_it_recorded(app: Application) {
    let eur = account(&app, "Everyday", "EUR").await;
    expense(&app, eur, 3_000, "2026-02-10", FOOD).await;

    app.delete(format!("/api/accounts/{eur}"))
        .await
        .assert_no_content();

    let reply = ask(&app, "how much did I spend this quarter?").await;

    assert_eq!(
        reply["data"]["totals"],
        json!([{ "currency": "EUR", "amount_minor": 3_000 }])
    );
}

#[laravel::test(app = boot_food)]
async fn a_category_question_totals_the_categories_below_it(app: Application) {
    let eur = account(&app, "Everyday", "EUR").await;
    let groceries = child(&app, "Groceries", FOOD).await;

    expense(&app, eur, 1_000, "2026-02-10", groceries).await;
    expense(&app, eur, 2_500, "2026-03-10", FOOD).await;
    expense(&app, eur, 4_000, "2026-04-10", TRANSPORT).await;

    let reply = ask(&app, "how much did I spend on food this year?").await;

    assert_eq!(reply["query"]["category_id"], FOOD);
    assert_eq!(
        reply["data"]["totals"],
        json!([{ "currency": "EUR", "amount_minor": 3_500 }])
    );
}

#[laravel::test(app = boot_categories)]
async fn a_breakdown_lists_each_category_per_currency(app: Application) {
    let eur = account(&app, "Everyday", "EUR").await;
    let usd = account(&app, "Travel", "USD").await;

    expense(&app, eur, 1_000, "2026-01-10", FOOD).await;
    expense(&app, eur, 500, "2026-01-11", TRANSPORT).await;
    expense(&app, usd, 2_000, "2026-01-12", FOOD).await;

    let reply = ask(&app, "where did my money go?").await;
    let lines = reply["data"]["lines"].as_array().expect("category lines");

    let line = |currency: &str, category_id: i64| {
        lines
            .iter()
            .find(|line| line["currency"] == currency && line["category_id"] == category_id)
            .unwrap_or_else(|| panic!("a {currency} line for category {category_id}"))
            .clone()
    };

    assert_eq!(line("EUR", FOOD)["amount_minor"], 1_000);
    assert_eq!(line("EUR", TRANSPORT)["amount_minor"], 500);
    assert_eq!(line("USD", FOOD)["amount_minor"], 2_000);
    assert_eq!(
        lines.len(),
        18,
        "nine live categories in each of two currencies"
    );
}

#[laravel::test(app = boot_month)]
async fn month_over_month_compares_with_the_month_before(app: Application) {
    let eur = account(&app, "Everyday", "EUR").await;

    expense(&app, eur, 4_000, "2026-04-10", FOOD).await;
    expense(&app, eur, 5_000, "2026-05-10", FOOD).await;

    let reply = ask(&app, "how did May compare with April?").await;

    assert_eq!(reply["data"]["month"], "2026-05");
    assert_eq!(reply["data"]["previous"], "2026-04");
    assert_eq!(
        reply["data"]["lines"],
        json!([{
            "currency": "EUR",
            "month_minor": 5_000,
            "previous_minor": 4_000,
            "difference_minor": 1_000
        }])
    );
}

#[laravel::test(app = boot_forecast)]
async fn a_forecast_shows_the_average_and_the_trend_apart(app: Application) {
    let eur = account(&app, "Everyday", "EUR").await;

    expense(&app, eur, 1_000, "2026-01-10", FOOD).await;
    expense(&app, eur, 2_000, "2026-02-10", FOOD).await;
    expense(&app, eur, 3_000, "2026-03-10", FOOD).await;

    let reply = ask(&app, "what will I spend next month?").await;

    assert_eq!(reply["data"]["month"], "2026-04");
    assert_eq!(
        reply["data"]["totals"],
        json!([{ "currency": "EUR", "average_minor": 2_000, "trend_minor": 4_000 }])
    );
    let food = reply["data"]["categories"]
        .as_array()
        .expect("category forecasts")
        .iter()
        .find(|line| line["category_id"] == FOOD)
        .expect("a Food forecast");

    assert_eq!(food["average_minor"], 2_000);
    assert_eq!(food["trend_minor"], 4_000);
}

#[laravel::test(app = boot_thirteen_months)]
async fn a_question_longer_than_twelve_months_is_refused(app: Application) {
    app.post("/api/ask")
        .json(json!({ "question": "how much over the last thirteen months?" }))
        .await
        .assert_unprocessable();
}

#[laravel::test(app = boot_categories)]
async fn a_blank_question_is_refused(app: Application) {
    app.post("/api/ask")
        .json(json!({ "question": "   " }))
        .await
        .assert_unprocessable();
}

#[laravel::test(app = boot_without_a_model)]
async fn a_question_without_a_reasoning_model_says_so(app: Application) {
    app.post("/api/ask")
        .json(json!({ "question": "how much did I spend last month?" }))
        .await
        .assert_status(503);
}

#[laravel::test(app = boot_echoing)]
async fn the_answer_is_grounded_in_the_counted_spend(app: Application) {
    let eur = account(&app, "Everyday", "EUR").await;

    expense(&app, eur, 3_000, "2026-02-10", FOOD).await;

    let reply = ask(&app, "how much did I spend this quarter?").await;
    let grounded = reply["answer"].as_str().expect("the model's wording");

    assert!(
        grounded.contains("\"amount_minor\":3000"),
        "the composed answer carries the counted spend: {grounded}"
    );
}
