//! End-to-end transactions: typed entries, split lines that add up, verbatim source fields and
//! replace, through the booted application and a real temporary SQLite database (ADR-0014).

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

async fn transactions(app: &Application) -> Vec<serde_json::Value> {
    let response = app.get("/api/transactions").await;
    response.assert_ok();

    response
        .json()
        .as_array()
        .expect("a list of transactions")
        .clone()
}

#[laravel::test(app = boot)]
async fn an_expense_is_recorded_with_its_type_amount_and_date(app: Application) {
    let account = account(&app).await;
    let food = category(&app, "Food").await;
    let merchant = app
        .post("/api/merchants")
        .json(json!({ "name": "Starbucks" }))
        .await
        .assert_created()
        .json()["id"]
        .as_i64()
        .expect("the created merchant id");

    app.post("/api/transactions")
        .json(json!({
            "type": "expense",
            "amount_minor": 4999,
            "occurred_at": "2026-12-19",
            "account_id": account,
            "category_id": food,
            "note": "  Lunch ",
            "merchant_id": merchant
        }))
        .await
        .assert_created()
        .assert_json(json!({
            "type": "expense",
            "amount_minor": 4999,
            "occurred_at": "2026-12-19",
            "account_id": account,
            "category_id": food,
            "note": "Lunch",
            "merchant_id": merchant,
            "splits": [],
            "source": null
        }));

    let listed = transactions(&app).await;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["type"], "expense");
    assert_eq!(listed[0]["amount_minor"], 4999);
    app.assert_database_count("transaction", 1).await;
}

#[laravel::test(app = boot)]
async fn a_transaction_without_a_category_is_uncategorized(app: Application) {
    let account = account(&app).await;

    app.post("/api/transactions")
        .json(json!({
            "type": "income",
            "amount_minor": 250_000,
            "occurred_at": "2026-12-01",
            "account_id": account
        }))
        .await
        .assert_created()
        .assert_json(json!({
            "type": "income",
            "amount_minor": 250_000,
            "category_id": null,
            "note": null,
            "splits": []
        }));
}

#[laravel::test(app = boot)]
async fn an_unknown_type_and_a_transfer_are_refused(app: Application) {
    let account = account(&app).await;

    app.post("/api/transactions")
        .json(json!({
            "type": "gift",
            "amount_minor": 100,
            "occurred_at": "2026-12-19",
            "account_id": account
        }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["type"]);

    app.post("/api/transactions")
        .json(json!({
            "type": "transfer",
            "amount_minor": 100,
            "occurred_at": "2026-12-19",
            "account_id": account
        }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["type"]);
}

#[laravel::test(app = boot)]
async fn an_amount_is_positive_and_a_date_is_a_day_of_the_calendar(app: Application) {
    let account = account(&app).await;

    for amount_minor in [0, -100] {
        app.post("/api/transactions")
            .json(json!({
                "type": "expense",
                "amount_minor": amount_minor,
                "occurred_at": "2026-12-19",
                "account_id": account
            }))
            .await
            .assert_unprocessable()
            .assert_invalid(&["amount_minor"]);
    }

    app.post("/api/transactions")
        .json(json!({
            "type": "expense",
            "amount_minor": 100,
            "occurred_at": "2026-02-30",
            "account_id": account
        }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["occurred_at"]);
}

#[laravel::test(app = boot)]
async fn a_transaction_points_at_a_live_account_and_live_categories(app: Application) {
    let account = account(&app).await;

    app.post("/api/transactions")
        .json(json!({
            "type": "expense",
            "amount_minor": 100,
            "occurred_at": "2026-12-19",
            "account_id": 999_999
        }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["account_id"]);

    app.post("/api/transactions")
        .json(json!({
            "type": "expense",
            "amount_minor": 100,
            "occurred_at": "2026-12-19",
            "account_id": account,
            "category_id": 999_999
        }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["category_id"]);

    app.post("/api/transactions")
        .json(json!({
            "type": "expense",
            "amount_minor": 100,
            "occurred_at": "2026-12-19",
            "account_id": account,
            "splits": [{ "category_id": 999_999, "amount_minor": 100 }]
        }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["splits"]);
}

#[laravel::test(app = boot)]
async fn a_transaction_points_at_a_live_merchant(app: Application) {
    let account = account(&app).await;

    app.post("/api/transactions")
        .json(json!({
            "type": "expense",
            "amount_minor": 100,
            "occurred_at": "2026-12-19",
            "account_id": account,
            "merchant_id": 999_999
        }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["merchant_id"]);
}

#[laravel::test(app = boot)]
async fn a_split_names_one_category_per_line_and_the_lines_add_up(app: Application) {
    let account = account(&app).await;
    let food = category(&app, "Food").await;
    let shopping = category(&app, "Shopping").await;

    app.post("/api/transactions")
        .json(json!({
            "type": "expense",
            "amount_minor": 5000,
            "occurred_at": "2026-12-19",
            "account_id": account,
            "splits": [
                { "category_id": food, "amount_minor": 3000 },
                { "category_id": shopping, "amount_minor": 2000 }
            ]
        }))
        .await
        .assert_created()
        .assert_json(json!({
            "type": "expense",
            "amount_minor": 5000,
            "category_id": null,
            "splits": [
                { "category_id": food, "amount_minor": 3000 },
                { "category_id": shopping, "amount_minor": 2000 }
            ]
        }));

    // A split transaction carries no category of its own.
    app.post("/api/transactions")
        .json(json!({
            "type": "expense",
            "amount_minor": 5000,
            "occurred_at": "2026-12-19",
            "account_id": account,
            "category_id": food,
            "splits": [{ "category_id": food, "amount_minor": 5000 }]
        }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["splits"]);

    // The lines must add up to the transaction amount.
    app.post("/api/transactions")
        .json(json!({
            "type": "expense",
            "amount_minor": 5000,
            "occurred_at": "2026-12-19",
            "account_id": account,
            "splits": [
                { "category_id": food, "amount_minor": 3000 },
                { "category_id": shopping, "amount_minor": 1000 }
            ]
        }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["splits"]);
}

#[laravel::test(app = boot)]
async fn source_fields_are_served_exactly_as_they_arrived(app: Application) {
    let account = account(&app).await;
    let source = json!({
        "source_transaction_id": "SRC-2026-0001",
        "name": "  SQ *CAFÉ  ",
        "description": "CARD PURCHASE  LISBON ",
        "memo": "",
        "reference": "ref\t1 — café"
    });

    let id = app
        .post("/api/transactions")
        .json(json!({
            "type": "expense",
            "amount_minor": 350,
            "occurred_at": "2026-12-19",
            "account_id": account,
            "source": source
        }))
        .await
        .assert_created()
        .assert_json(json!({
            "type": "expense",
            "amount_minor": 350,
            "source": source
        }))
        .json()["id"]
        .as_i64()
        .expect("the created id");

    app.get(format!("/api/transactions/{id}"))
        .await
        .assert_ok()
        .assert_json(json!({ "id": id, "source": source }));

    assert_eq!(transactions(&app).await[0]["source"].clone(), source);
}

#[laravel::test(app = boot)]
async fn a_transaction_is_shown_by_id_and_an_unknown_one_is_not_found(app: Application) {
    let account = account(&app).await;
    let food = category(&app, "Food").await;

    let id = app
        .post("/api/transactions")
        .json(json!({
            "type": "expense",
            "amount_minor": 1200,
            "occurred_at": "2026-12-19",
            "account_id": account,
            "category_id": food
        }))
        .await
        .assert_created()
        .json()["id"]
        .as_i64()
        .expect("the created id");

    app.get(format!("/api/transactions/{id}"))
        .await
        .assert_ok()
        .assert_json(json!({
            "id": id,
            "type": "expense",
            "amount_minor": 1200,
            "occurred_at": "2026-12-19",
            "account_id": account,
            "category_id": food
        }));

    app.get("/api/transactions/999999").await.assert_not_found();
}

#[laravel::test(app = boot)]
async fn a_replace_swaps_the_fields_and_the_split_lines(app: Application) {
    let account = account(&app).await;
    let food = category(&app, "Food").await;
    let shopping = category(&app, "Shopping").await;

    let id = app
        .post("/api/transactions")
        .json(json!({
            "type": "expense",
            "amount_minor": 5000,
            "occurred_at": "2026-12-19",
            "account_id": account,
            "category_id": food,
            "note": "Groceries",
            "source": { "name": "OLD NAME" }
        }))
        .await
        .assert_created()
        .json()["id"]
        .as_i64()
        .expect("the created id");

    app.put(format!("/api/transactions/{id}"))
        .json(json!({
            "type": "expense",
            "amount_minor": 4500,
            "occurred_at": "2026-12-20",
            "account_id": account,
            "splits": [
                { "category_id": shopping, "amount_minor": 1500 },
                { "category_id": food, "amount_minor": 3000 }
            ],
            "note": "Split groceries"
        }))
        .await
        .assert_ok()
        .assert_json(json!({
            "id": id,
            "type": "expense",
            "amount_minor": 4500,
            "occurred_at": "2026-12-20",
            "category_id": null,
            "note": "Split groceries",
            "splits": [
                { "category_id": shopping, "amount_minor": 1500 },
                { "category_id": food, "amount_minor": 3000 }
            ],
            "source": null
        }));

    // The lines come from the replace, not from the create they replaced.
    app.get(format!("/api/transactions/{id}"))
        .await
        .assert_ok()
        .assert_json(json!({
            "amount_minor": 4500,
            "splits": [
                { "category_id": shopping, "amount_minor": 1500 },
                { "category_id": food, "amount_minor": 3000 }
            ]
        }));
    app.assert_database_count("split", 2).await;
    app.assert_database_count("transaction", 1).await;

    app.put("/api/transactions/999999")
        .json(json!({
            "type": "expense",
            "amount_minor": 100,
            "occurred_at": "2026-12-19",
            "account_id": account
        }))
        .await
        .assert_not_found();
}

#[laravel::test(app = boot)]
async fn a_source_transaction_id_belongs_to_one_transaction(app: Application) {
    let account = account(&app).await;
    let other = app
        .post("/api/accounts")
        .json(json!({ "name": "Savings", "type": "investment", "currency": "EUR" }))
        .await
        .assert_created()
        .json()["id"]
        .as_i64()
        .expect("the second account id");

    let id = app
        .post("/api/transactions")
        .json(json!({
            "type": "expense",
            "amount_minor": 900,
            "occurred_at": "2026-12-19",
            "account_id": account,
            "source": { "source_transaction_id": "SRC-2026-0042" }
        }))
        .await
        .assert_created()
        .json()["id"]
        .as_i64()
        .expect("the created id");

    // A second transaction claiming the same id is a request error, not a failed write.
    app.post("/api/transactions")
        .json(json!({
            "type": "expense",
            "amount_minor": 900,
            "occurred_at": "2026-12-19",
            "account_id": other,
            "source": { "source_transaction_id": "SRC-2026-0042" }
        }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["source.source_transaction_id"]);

    // Replacing that transaction with its own source id still works.
    app.put(format!("/api/transactions/{id}"))
        .json(json!({
            "type": "expense",
            "amount_minor": 950,
            "occurred_at": "2026-12-19",
            "account_id": account,
            "source": { "source_transaction_id": "SRC-2026-0042" }
        }))
        .await
        .assert_ok()
        .assert_json(
            json!({ "amount_minor": 950, "source": { "source_transaction_id": "SRC-2026-0042" } }),
        );

    app.assert_database_count("transaction", 1).await;
    app.assert_database_count("transaction_source", 1).await;
}

#[laravel::test(app = boot)]
async fn a_list_holds_each_transaction_with_its_own_children(app: Application) {
    let account = account(&app).await;
    let food = category(&app, "Food").await;
    let salary = category(&app, "Salary").await;

    app.post("/api/transactions")
        .json(json!({
            "type": "income",
            "amount_minor": 250_000,
            "occurred_at": "2026-12-01",
            "account_id": account,
            "category_id": salary
        }))
        .await
        .assert_created();

    app.post("/api/transactions")
        .json(json!({
            "type": "expense",
            "amount_minor": 5000,
            "occurred_at": "2026-12-19",
            "account_id": account,
            "splits": [{ "category_id": food, "amount_minor": 5000 }]
        }))
        .await
        .assert_created();

    let listed = transactions(&app).await;
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0]["type"], "income");
    assert_eq!(listed[0]["splits"].clone(), json!([]));
    assert_eq!(listed[1]["type"], "expense");
    assert_eq!(
        listed[1]["splits"].clone(),
        json!([{ "category_id": food, "amount_minor": 5000 }])
    );
}
