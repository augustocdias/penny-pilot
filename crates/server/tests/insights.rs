//! End-to-end weekly insight: the trailing week of one currency, the categories it went to, the
//! targets the month went past and the month so far beside the same days of the month before. The
//! insight is computed from the stored rows, so asking for it writes nothing.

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
        .assert_ok();
}

async fn expense(
    app: &Application,
    account_id: i64,
    amount_minor: i64,
    occurred_at: &str,
    category_id: Option<i64>,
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

async fn insight(app: &Application, query: &str) -> serde_json::Value {
    let response = app.get(format!("/api/insights/weekly?{query}")).await;
    response.assert_ok();

    response.json()
}

#[laravel::test(app = boot)]
async fn the_week_names_the_categories_one_currency_spent_most_on(app: Application) {
    let food = category(&app, "Food").await;
    let groceries = child(&app, "Groceries", food).await;
    let restaurants = child(&app, "Restaurants", food).await;
    let transport = category(&app, "Transport").await;
    let euros = account(&app, "EUR").await;
    let dollars = account(&app, "USD").await;

    expense(&app, euros, 5_000, "2026-12-18", Some(groceries)).await;
    expense(&app, euros, 9_000, "2026-12-19", Some(restaurants)).await;
    expense(&app, euros, 1_000, "2026-12-17", None).await;
    expense(&app, euros, 3_000, "2026-12-13", Some(transport)).await;
    expense(&app, dollars, 7_000, "2026-12-18", Some(transport)).await;
    app.post("/api/transactions")
        .json(json!({
            "type": "income",
            "amount_minor": 90_000,
            "occurred_at": "2026-12-18",
            "account_id": euros,
            "category_id": transport
        }))
        .await
        .assert_created();

    let week = insight(&app, "currency=EUR&as_of=2026-12-20").await;

    assert_eq!(week["currency"], "EUR");
    assert_eq!(week["from"], "2026-12-14");
    assert_eq!(week["to"], "2026-12-20");
    // The uncategorized expense counts; the dollar spend and the income of the 13th do not.
    assert_eq!(week["spent_minor"], 15_000);
    // Food carries its two children, so it ranks with them rather than beside them.
    assert_eq!(
        week["top_categories"],
        json!([
            { "category_id": food, "name": "Food", "spent_minor": 14_000 },
            { "category_id": restaurants, "name": "Restaurants", "spent_minor": 9_000 },
            { "category_id": groceries, "name": "Groceries", "spent_minor": 5_000 }
        ])
    );
}

#[laravel::test(app = boot)]
async fn a_split_spends_on_each_category_it_names(app: Application) {
    let food = category(&app, "Food").await;
    let groceries = child(&app, "Groceries", food).await;
    let restaurants = child(&app, "Restaurants", food).await;
    let euros = account(&app, "EUR").await;

    app.post("/api/transactions")
        .json(json!({
            "type": "expense",
            "amount_minor": 6_000,
            "occurred_at": "2026-12-16",
            "account_id": euros,
            "splits": [
                { "category_id": groceries, "amount_minor": 2_000 },
                { "category_id": restaurants, "amount_minor": 4_000 }
            ]
        }))
        .await
        .assert_created();

    let week = insight(&app, "currency=EUR&as_of=2026-12-20").await;

    assert_eq!(week["spent_minor"], 6_000);
    assert_eq!(
        week["top_categories"],
        json!([
            { "category_id": food, "name": "Food", "spent_minor": 6_000 },
            { "category_id": restaurants, "name": "Restaurants", "spent_minor": 4_000 },
            { "category_id": groceries, "name": "Groceries", "spent_minor": 2_000 }
        ])
    );
}

#[laravel::test(app = boot)]
async fn the_month_sits_beside_the_same_days_of_the_month_before(app: Application) {
    let food = category(&app, "Food").await;
    let euros = account(&app, "EUR").await;

    expense(&app, euros, 10_000, "2026-12-05", Some(food)).await;
    expense(&app, euros, 4_000, "2026-11-10", Some(food)).await;
    // Past the twentieth day both months share.
    expense(&app, euros, 7_000, "2026-11-30", Some(food)).await;

    let week = insight(&app, "currency=EUR&as_of=2026-12-20").await;

    assert_eq!(
        week["month"],
        json!({
            "period": "2026-12",
            "spent_minor": 10_000,
            "previous_period": "2026-11",
            "previous_spent_minor": 4_000
        })
    );
}

#[laravel::test(app = boot)]
async fn a_target_the_month_went_past_is_flagged(app: Application) {
    let food = category(&app, "Food").await;
    let groceries = child(&app, "Groceries", food).await;
    let transport = category(&app, "Transport").await;
    let euros = account(&app, "EUR").await;

    set(&app, groceries, "2026-12", 3_000).await;
    set(&app, transport, "2026-12", 50_000).await;
    expense(&app, euros, 5_000, "2026-12-18", Some(groceries)).await;
    expense(&app, euros, 1_000, "2026-12-18", Some(transport)).await;

    let week = insight(&app, "currency=EUR&as_of=2026-12-20").await;

    assert_eq!(
        week["over_budget"],
        json!([
            { "category_id": food, "name": "Food", "budget_minor": 3_000, "spent_minor": 5_000 },
            { "category_id": groceries, "name": "Groceries", "budget_minor": 3_000, "spent_minor": 5_000 }
        ])
    );
}

#[laravel::test(app = boot)]
async fn the_week_defaults_to_the_day_it_is_asked(app: Application) {
    let food = category(&app, "Food").await;
    let euros = account(&app, "EUR").await;
    let today = chrono::Utc::now().date_naive();

    expense(&app, euros, 2_500, &today.to_string(), Some(food)).await;

    let week = insight(&app, "currency=EUR").await;

    assert_eq!(week["to"], today.to_string());
    assert_eq!(week["spent_minor"], 2_500);
}

#[laravel::test(app = boot)]
async fn an_insight_names_a_currency_and_a_readable_day(app: Application) {
    app.get("/api/insights/weekly")
        .await
        .assert_unprocessable()
        .assert_invalid(&["currency"]);

    app.get("/api/insights/weekly?currency=EUR&as_of=20-12-2026")
        .await
        .assert_unprocessable()
        .assert_invalid(&["as_of"]);

    app.get("/api/insights/weekly?currency=NOTACODE")
        .await
        .assert_unprocessable()
        .assert_invalid(&["currency"]);
}

#[laravel::test(app = boot)]
async fn a_carried_surplus_decides_whether_the_target_is_flagged(app: Application) {
    let food = category(&app, "Food").await;
    let groceries = child(&app, "Groceries", food).await;
    let euros = account(&app, "EUR").await;

    for month in ["2026-11", "2026-12"] {
        set(&app, groceries, month, 10_000).await;
    }
    expense(&app, euros, 4_000, "2026-11-10", Some(groceries)).await;
    expense(&app, euros, 12_000, "2026-12-05", Some(groceries)).await;

    let own_target = insight(&app, "currency=EUR&as_of=2026-12-20").await;
    assert_eq!(
        own_target["over_budget"],
        json!([
            { "category_id": food, "name": "Food", "budget_minor": 10_000, "spent_minor": 12_000 },
            { "category_id": groceries, "name": "Groceries", "budget_minor": 10_000, "spent_minor": 12_000 }
        ])
    );

    // November left 6000, which pays for what December went past its own target by.
    let carried = insight(&app, "currency=EUR&as_of=2026-12-20&rollover=true").await;
    assert_eq!(carried["over_budget"], json!([]));
}

#[laravel::test(app = boot)]
async fn a_target_from_months_back_carries_what_those_months_spent(app: Application) {
    let food = category(&app, "Food").await;
    let groceries = child(&app, "Groceries", food).await;
    let euros = account(&app, "EUR").await;

    for month in ["2026-09", "2026-10", "2026-11", "2026-12"] {
        set(&app, groceries, month, 10_000).await;
    }
    // September, October and November each went 5000 past what they were given.
    for day in ["2026-09-10", "2026-10-10", "2026-11-10"] {
        expense(&app, euros, 15_000, day, Some(groceries)).await;
    }
    expense(&app, euros, 12_000, "2026-12-05", Some(groceries)).await;

    let week = insight(&app, "currency=EUR&as_of=2026-12-20&rollover=true").await;

    // Those months left nothing to carry, so December's own 2000 over its target stands.
    assert_eq!(
        week["over_budget"],
        json!([
            { "category_id": food, "name": "Food", "budget_minor": 10_000, "spent_minor": 12_000 },
            { "category_id": groceries, "name": "Groceries", "budget_minor": 10_000, "spent_minor": 12_000 }
        ])
    );
}

#[laravel::test(app = boot)]
async fn a_rollover_read_still_reaches_the_month_it_compares_with(app: Application) {
    let transport = category(&app, "Transport").await;
    let euros = account(&app, "EUR").await;

    // The only target is this month's, so the rollover read has nothing older to start from and
    // must still cover November for the comparison to see what it spent.
    set(&app, transport, "2026-12", 10_000).await;
    expense(&app, euros, 4_000, "2026-11-10", Some(transport)).await;

    let week = insight(&app, "currency=EUR&as_of=2026-12-20&rollover=true").await;

    assert_eq!(week["month"]["previous_spent_minor"], 4_000);
    assert_eq!(week["over_budget"], json!([]));
}
