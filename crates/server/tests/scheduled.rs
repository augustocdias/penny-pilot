//! End-to-end scheduled transactions: a recurring rule of every cadence, the upcoming list it
//! projects, and the committed spend a budget shows without a rule ever posting a transaction.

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

async fn set_budget(app: &Application, category_id: i64, period: &str, amount_minor: i64) {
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

async fn create_rule(app: &Application, body: serde_json::Value) -> serde_json::Value {
    app.post("/api/scheduled-transactions")
        .json(body)
        .await
        .assert_created()
        .json()
}

async fn upcoming(app: &Application, query: &str) -> serde_json::Value {
    let response = app
        .get(format!("/api/scheduled-transactions/upcoming?{query}"))
        .await;
    response.assert_ok();

    response.json()
}

fn dates(list: &serde_json::Value) -> Vec<String> {
    list["occurrences"]
        .as_array()
        .expect("the occurrences")
        .iter()
        .map(|occurrence| {
            occurrence["due_on"]
                .as_str()
                .expect("a due date")
                .to_owned()
        })
        .collect()
}

async fn budget_line(app: &Application, category_id: i64) -> serde_json::Value {
    app.get("/api/budgets?period=2026-12&currency=EUR")
        .await
        .assert_ok()
        .json()["lines"]
        .as_array()
        .expect("budget lines")
        .iter()
        .find(|line| line["category_id"] == category_id)
        .unwrap_or_else(|| panic!("a budget line for category {category_id}"))
        .clone()
}

#[laravel::test(app = boot)]
async fn a_rule_is_created_and_read_back(app: Application) {
    let groceries = category(&app, "Food").await;

    let rule = create_rule(
        &app,
        json!({
            "amount_minor": 25_000,
            "currency": "EUR",
            "category_id": groceries,
            "cadence": "monthly",
            "interval": 1,
            "next_date": "2027-01-05"
        }),
    )
    .await;

    let id = rule["id"].as_i64().expect("the created rule id");
    assert_eq!(rule["cadence"], "monthly");
    assert_eq!(rule["interval"], 1);
    assert_eq!(rule["day_of_month"], 5);
    assert_eq!(rule["day_of_week"], serde_json::Value::Null);
    assert_eq!(rule["next_date"], "2027-01-05");
    assert_eq!(rule["amount_minor"], 25_000);
    assert_eq!(rule["currency"], "EUR");
    assert_eq!(rule["category_id"], groceries);

    let list = app
        .get("/api/scheduled-transactions")
        .await
        .assert_ok()
        .json();
    assert_eq!(list.as_array().expect("the rule list").len(), 1);

    app.get(format!("/api/scheduled-transactions/{id}"))
        .await
        .assert_ok()
        .assert_json(&rule);
}

#[laravel::test(app = boot)]
async fn every_cadence_can_be_created(app: Application) {
    let transport = category(&app, "Transport").await;

    let daily = create_rule(
        &app,
        json!({
            "amount_minor": 300,
            "currency": "EUR",
            "category_id": transport,
            "cadence": "daily",
            "interval": 3,
            "next_date": "2026-12-07"
        }),
    )
    .await;
    let weekly = create_rule(
        &app,
        json!({
            "amount_minor": 1_200,
            "currency": "EUR",
            "category_id": transport,
            "cadence": "weekly",
            "interval": 2,
            "day_of_week": "monday",
            "next_date": "2026-12-07"
        }),
    )
    .await;
    let monthly = create_rule(
        &app,
        json!({
            "amount_minor": 90_000,
            "currency": "EUR",
            "category_id": transport,
            "cadence": "monthly",
            "interval": 1,
            "day_of_month": 31,
            "next_date": "2027-01-31"
        }),
    )
    .await;
    let yearly = create_rule(
        &app,
        json!({
            "amount_minor": 12_000,
            "currency": "EUR",
            "category_id": transport,
            "cadence": "yearly",
            "interval": 1,
            "next_date": "2027-02-28"
        }),
    )
    .await;
    let once = create_rule(
        &app,
        json!({
            "amount_minor": 4_500,
            "currency": "EUR",
            "category_id": transport,
            "cadence": "once",
            "interval": 1,
            "next_date": "2027-03-01"
        }),
    )
    .await;

    assert_eq!(daily["cadence"], "daily");
    assert_eq!(daily["interval"], 3);
    assert_eq!(daily["day_of_week"], serde_json::Value::Null);
    assert_eq!(daily["day_of_month"], serde_json::Value::Null);

    assert_eq!(weekly["cadence"], "weekly");
    assert_eq!(weekly["day_of_week"], "monday");
    assert_eq!(weekly["day_of_month"], serde_json::Value::Null);

    assert_eq!(monthly["cadence"], "monthly");
    assert_eq!(monthly["day_of_month"], 31);
    assert_eq!(monthly["day_of_week"], serde_json::Value::Null);

    assert_eq!(yearly["cadence"], "yearly");
    assert_eq!(yearly["next_date"], "2027-02-28");
    assert_eq!(yearly["day_of_month"], 28);
    assert_eq!(once["cadence"], "once");

    app.assert_database_count("scheduled_tx", 5).await;
}

#[laravel::test(app = boot)]
async fn a_request_that_breaks_a_rule_is_refused(app: Application) {
    let transport = category(&app, "Transport").await;
    let valid = json!({
        "amount_minor": 1_000,
        "currency": "EUR",
        "category_id": transport,
        "cadence": "daily",
        "interval": 1,
        "next_date": "2026-12-07"
    });

    for (change, field) in [
        (json!({ "cadence": "hourly" }), "cadence"),
        (json!({ "interval": 0 }), "interval"),
        (json!({ "interval": 1_001 }), "interval"),
        (json!({ "amount_minor": 0 }), "amount_minor"),
        (json!({ "currency": "XYZ" }), "currency"),
        (json!({ "next_date": "31/12/2026" }), "next_date"),
        (json!({ "category_id": 999_999 }), "category_id"),
        (json!({ "cadence": "weekly" }), "day_of_week"),
        (
            json!({ "cadence": "weekly", "day_of_week": "tuesday" }),
            "day_of_week",
        ),
        (
            json!({ "cadence": "monthly", "day_of_month": 15 }),
            "day_of_month",
        ),
        (json!({ "day_of_month": 7 }), "day_of_month"),
    ] {
        let mut body = valid.clone();
        for (key, value) in change.as_object().expect("an object of changes") {
            body[key] = value.clone();
        }

        app.post("/api/scheduled-transactions")
            .json(body)
            .await
            .assert_unprocessable()
            .assert_invalid(&[field]);
    }

    app.assert_database_count("scheduled_tx", 0).await;
}

#[laravel::test(app = boot)]
async fn the_upcoming_list_projects_every_rule_and_can_name_one_currency(app: Application) {
    let housing = category(&app, "Housing").await;
    let food = category(&app, "Food").await;
    let leisure = category(&app, "Leisure").await;

    let monthly = create_rule(
        &app,
        json!({
            "amount_minor": 150_000,
            "currency": "EUR",
            "category_id": housing,
            "cadence": "monthly",
            "interval": 1,
            "next_date": "2026-12-05"
        }),
    )
    .await;
    let weekly = create_rule(
        &app,
        json!({
            "amount_minor": 1_500,
            "currency": "EUR",
            "category_id": food,
            "cadence": "weekly",
            "interval": 2,
            "day_of_week": "wednesday",
            "next_date": "2026-12-02"
        }),
    )
    .await;
    create_rule(
        &app,
        json!({
            "amount_minor": 9_000,
            "currency": "EUR",
            "category_id": leisure,
            "cadence": "once",
            "interval": 1,
            "next_date": "2027-01-15"
        }),
    )
    .await;
    create_rule(
        &app,
        json!({
            "amount_minor": 700,
            "currency": "USD",
            "category_id": leisure,
            "cadence": "monthly",
            "interval": 1,
            "next_date": "2026-12-10"
        }),
    )
    .await;

    let list = upcoming(&app, "from=2026-12-01&to=2027-01-31&currency=EUR").await;

    assert_eq!(list["from"], "2026-12-01");
    assert_eq!(list["to"], "2027-01-31");
    assert_eq!(list["currency"], "EUR");
    assert_eq!(
        dates(&list),
        [
            "2026-12-02",
            "2026-12-05",
            "2026-12-16",
            "2026-12-30",
            "2027-01-05",
            "2027-01-13",
            "2027-01-15",
            "2027-01-27"
        ]
    );

    let first = &list["occurrences"][0];
    assert_eq!(first["rule_id"], weekly["id"]);
    assert_eq!(first["category_id"], food);
    assert_eq!(first["amount_minor"], 1_500);
    assert_eq!(first["currency"], "EUR");
    assert_eq!(list["occurrences"][1]["rule_id"], monthly["id"]);

    // Without a currency, the same range also shows the dollars: two monthly occurrences.
    let all = upcoming(&app, "from=2026-12-01&to=2027-01-31").await;
    assert_eq!(
        dates(&all).len(),
        10,
        "the monthly USD rule adds the 10th of December and January"
    );
}

#[laravel::test(app = boot)]
async fn committed_spend_is_the_actual_spend_plus_the_projection(app: Application) {
    let food = category(&app, "Food").await;
    let groceries = app
        .post("/api/categories")
        .json(json!({ "name": "Groceries", "parent_id": food }))
        .await
        .assert_created()
        .json()["id"]
        .as_i64()
        .expect("the created category id");
    let account = account(&app).await;

    set_budget(&app, groceries, "2026-12", 10_000).await;
    expense(&app, account, groceries, 3_000, "2026-12-05").await;
    create_rule(
        &app,
        json!({
            "amount_minor": 2_000,
            "currency": "EUR",
            "category_id": groceries,
            "cadence": "monthly",
            "interval": 1,
            "next_date": "2026-12-20"
        }),
    )
    .await;

    let line = budget_line(&app, groceries).await;
    assert_eq!(line["spent_minor"], 3_000);
    assert_eq!(line["projected_minor"], 2_000);
    assert_eq!(line["committed_minor"], 5_000);
    assert_eq!(line["remaining_minor"], 5_000);

    // A rule in another currency commits nothing against a euro budget.
    create_rule(
        &app,
        json!({
            "amount_minor": 70_000,
            "currency": "USD",
            "category_id": groceries,
            "cadence": "monthly",
            "interval": 1,
            "next_date": "2026-12-21"
        }),
    )
    .await;

    // The parent commits what its child does, and one rule of another month is not this month's.
    let parent = budget_line(&app, food).await;
    assert_eq!(parent["projected_minor"], 2_000);
    assert_eq!(parent["committed_minor"], 5_000);
    assert_eq!(parent["remaining_minor"], 5_000);

    let january = app
        .get("/api/budgets?period=2027-01&currency=EUR")
        .await
        .assert_ok()
        .json();
    let line = january["lines"]
        .as_array()
        .expect("budget lines")
        .iter()
        .find(|line| line["category_id"] == groceries)
        .expect("the groceries line")
        .clone();
    assert_eq!(line["spent_minor"], 0);
    assert_eq!(line["projected_minor"], 2_000);
    assert_eq!(line["committed_minor"], 2_000);
    assert_eq!(
        line["remaining_minor"],
        serde_json::Value::Null,
        "January holds no budget of its own"
    );
}

#[laravel::test(app = boot)]
async fn a_rule_never_posts_a_transaction(app: Application) {
    let transport = category(&app, "Transport").await;

    let rule = create_rule(
        &app,
        json!({
            "amount_minor": 2_500,
            "currency": "EUR",
            "category_id": transport,
            "cadence": "monthly",
            "interval": 1,
            "next_date": "2026-12-20"
        }),
    )
    .await;

    let listed = upcoming(&app, "from=2026-12-01&to=2026-12-31").await;
    assert_eq!(dates(&listed), ["2026-12-20"]);
    app.get("/api/budgets?period=2026-12&currency=EUR")
        .await
        .assert_ok();

    // The list and the budget view only project: nothing is stored, and the rule is unchanged.
    app.assert_database_count("transaction", 0).await;
    app.get(format!(
        "/api/scheduled-transactions/{}",
        rule["id"].as_i64().expect("the rule id")
    ))
    .await
    .assert_ok()
    .assert_json(&rule);
}

#[laravel::test(app = boot)]
async fn an_upcoming_list_names_a_range_it_can_project(app: Application) {
    app.get("/api/scheduled-transactions/upcoming?to=2026-12-31")
        .await
        .assert_unprocessable()
        .assert_invalid(&["from"]);

    app.get("/api/scheduled-transactions/upcoming?from=2026-12-01")
        .await
        .assert_unprocessable()
        .assert_invalid(&["to"]);

    app.get("/api/scheduled-transactions/upcoming?from=2026-12-31&to=2026-12-01")
        .await
        .assert_unprocessable()
        .assert_invalid(&["to"]);

    app.get("/api/scheduled-transactions/upcoming?from=01/12/2026&to=2026-12-31")
        .await
        .assert_unprocessable()
        .assert_invalid(&["from"]);
}

#[laravel::test(app = boot)]
async fn a_rule_can_be_edited_and_its_projection_follows(app: Application) {
    let transport = category(&app, "Transport").await;

    let rule = create_rule(
        &app,
        json!({
            "amount_minor": 2_000,
            "currency": "EUR",
            "category_id": transport,
            "cadence": "monthly",
            "interval": 1,
            "next_date": "2026-12-05"
        }),
    )
    .await;
    let id = rule["id"].as_i64().expect("the rule id");

    // Logging the December payment moves the rule on, so the month stops committing it twice.
    app.put(format!("/api/scheduled-transactions/{id}"))
        .json(json!({
            "amount_minor": 2_400,
            "currency": "EUR",
            "category_id": transport,
            "cadence": "monthly",
            "interval": 1,
            "next_date": "2027-01-05"
        }))
        .await
        .assert_ok()
        .assert_json(json!({
            "id": id,
            "amount_minor": 2_400,
            "currency": "EUR",
            "category_id": transport,
            "cadence": "monthly",
            "interval": 1,
            "day_of_week": null,
            "day_of_month": 5,
            "next_date": "2027-01-05"
        }));

    let december = upcoming(&app, "from=2026-12-01&to=2026-12-31").await;
    assert!(dates(&december).is_empty(), "December is no longer due");

    let january = upcoming(&app, "from=2027-01-01&to=2027-01-31").await;
    assert_eq!(dates(&january), ["2027-01-05"]);
    assert_eq!(january["occurrences"][0]["amount_minor"], 2_400);

    app.assert_database_count("scheduled_tx", 1).await;

    app.put("/api/scheduled-transactions/999999")
        .json(json!({
            "amount_minor": 2_400,
            "currency": "EUR",
            "category_id": transport,
            "cadence": "monthly",
            "interval": 1,
            "next_date": "2027-01-05"
        }))
        .await
        .assert_not_found();

    app.put(format!("/api/scheduled-transactions/{id}"))
        .json(json!({
            "amount_minor": 2_400,
            "currency": "EUR",
            "category_id": 999_999,
            "cadence": "monthly",
            "interval": 1,
            "next_date": "2027-01-05"
        }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["category_id"]);
}

#[laravel::test(app = boot)]
async fn a_removed_rule_leaves_the_projection(app: Application) {
    let transport = category(&app, "Transport").await;

    let rule = create_rule(
        &app,
        json!({
            "amount_minor": 2_500,
            "currency": "EUR",
            "category_id": transport,
            "cadence": "weekly",
            "interval": 1,
            "day_of_week": "monday",
            "next_date": "2026-12-07"
        }),
    )
    .await;
    let id = rule["id"].as_i64().expect("the rule id");

    app.delete(format!("/api/scheduled-transactions/{id}"))
        .await
        .assert_no_content();

    let listed = upcoming(&app, "from=2026-12-01&to=2026-12-31").await;
    assert!(dates(&listed).is_empty());
    app.assert_database_count("scheduled_tx", 1).await;
}

#[laravel::test(app = boot)]
async fn a_rule_is_removed(app: Application) {
    let transport = category(&app, "Transport").await;

    let rule = create_rule(
        &app,
        json!({
            "amount_minor": 2_500,
            "currency": "EUR",
            "category_id": transport,
            "cadence": "yearly",
            "interval": 1,
            "next_date": "2027-01-10"
        }),
    )
    .await;
    let id = rule["id"].as_i64().expect("the rule id");

    app.delete(format!("/api/scheduled-transactions/{id}"))
        .await
        .assert_no_content();

    app.get("/api/scheduled-transactions")
        .await
        .assert_ok()
        .assert_json(json!([]));
    app.get(format!("/api/scheduled-transactions/{id}"))
        .await
        .assert_not_found();
    app.delete(format!("/api/scheduled-transactions/{id}"))
        .await
        .assert_not_found();
}
