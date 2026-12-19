//! End-to-end accounts: CRUD with a type and one currency each, through the booted application
//! and a real temporary SQLite database (ADR-0014).

use std::sync::Arc;

use laravel::Application;
use laravel::testing::prelude::*;
use penny_pilot_adapters::fake::FakeSecretStore;
use penny_pilot_adapters::model::Models;
use penny_pilot_core::ports::SecretStore;
use penny_pilot_server::bootstrap::{AppConfig, configure_with};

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

async fn accounts(app: &Application) -> Vec<serde_json::Value> {
    let response = app.get("/api/accounts").await;
    response.assert_ok();

    response
        .json()
        .as_array()
        .expect("a list of accounts")
        .clone()
}

async fn create(app: &Application, body: serde_json::Value) -> i64 {
    app.post("/api/accounts")
        .json(body)
        .await
        .assert_created()
        .json()["id"]
        .as_i64()
        .expect("the created id")
}

#[laravel::test(app = boot)]
async fn an_account_is_created_with_its_type_and_currency(app: Application) {
    app.post("/api/accounts")
        .json(json!({ "name": "  Everyday ", "type": "checking", "currency": "EUR" }))
        .await
        .assert_created()
        .assert_json(json!({
            "name": "Everyday",
            "type": "checking",
            "currency": "EUR",
            "statement_closing_day": null,
            "statement_due_day": null
        }));

    let listed = accounts(&app).await;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["currency"], "EUR");
}

#[laravel::test(app = boot)]
async fn a_credit_card_keeps_its_statement_days(app: Application) {
    app.post("/api/accounts")
        .json(json!({
            "name": "Visa",
            "type": "credit_card",
            "currency": "USD",
            "statement_closing_day": 5,
            "statement_due_day": 20
        }))
        .await
        .assert_created()
        .assert_json(json!({
            "name": "Visa",
            "type": "credit_card",
            "currency": "USD",
            "statement_closing_day": 5,
            "statement_due_day": 20
        }));

    assert_eq!(accounts(&app).await[0]["statement_due_day"], 20);
}

#[laravel::test(app = boot)]
async fn a_credit_card_needs_both_statement_days(app: Application) {
    app.post("/api/accounts")
        .json(json!({ "name": "Visa", "type": "credit_card", "currency": "EUR" }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["statement_closing_day"]);

    app.post("/api/accounts")
        .json(json!({
            "name": "Visa",
            "type": "credit_card",
            "currency": "EUR",
            "statement_closing_day": 5
        }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["statement_due_day"]);
}

#[laravel::test(app = boot)]
async fn only_a_credit_card_has_statement_days(app: Application) {
    app.post("/api/accounts")
        .json(json!({
            "name": "Broker",
            "type": "investment",
            "currency": "EUR",
            "statement_closing_day": 5,
            "statement_due_day": 20
        }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["statement_closing_day"]);
}

#[laravel::test(app = boot)]
async fn a_statement_day_outside_the_month_is_refused(app: Application) {
    app.post("/api/accounts")
        .json(json!({
            "name": "Visa",
            "type": "credit_card",
            "currency": "EUR",
            "statement_closing_day": 0,
            "statement_due_day": 20
        }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["statement_closing_day"]);

    app.post("/api/accounts")
        .json(json!({
            "name": "Visa",
            "type": "credit_card",
            "currency": "EUR",
            "statement_closing_day": 5,
            "statement_due_day": 32
        }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["statement_due_day"]);
}

#[laravel::test(app = boot)]
async fn an_unknown_type_and_an_unknown_currency_are_refused(app: Application) {
    app.post("/api/accounts")
        .json(json!({ "name": "Piggy bank", "type": "savings", "currency": "EUR" }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["type"]);

    app.post("/api/accounts")
        .json(json!({ "name": "Piggy bank", "type": "checking", "currency": "XYZ" }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["currency"]);
}

#[laravel::test(app = boot)]
async fn a_blank_or_over_long_name_is_refused(app: Application) {
    // The framework's own rule answers first; the domain rule covers the read path.
    app.post("/api/accounts")
        .json(json!({ "name": "   ", "type": "checking", "currency": "EUR" }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["name"]);

    app.post("/api/accounts")
        .json(json!({
            "name": "a".repeat(256),
            "type": "checking",
            "currency": "EUR"
        }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["name"]);
}

#[laravel::test(app = boot)]
async fn an_account_is_shown_by_id_and_an_unknown_one_is_not_found(app: Application) {
    let id = create(
        &app,
        json!({ "name": "Everyday", "type": "checking", "currency": "EUR" }),
    )
    .await;

    app.get(format!("/api/accounts/{id}"))
        .await
        .assert_ok()
        .assert_json(json!({
            "id": id,
            "name": "Everyday",
            "type": "checking",
            "currency": "EUR",
            "statement_closing_day": null,
            "statement_due_day": null
        }));

    app.get("/api/accounts/999999").await.assert_not_found();
}

#[laravel::test(app = boot)]
async fn an_account_is_replaced_and_an_unknown_one_is_not_found(app: Application) {
    let id = create(
        &app,
        json!({ "name": "Everyday", "type": "checking", "currency": "EUR" }),
    )
    .await;

    app.put(format!("/api/accounts/{id}"))
        .json(json!({ "name": "Joint", "type": "checking", "currency": "CHF" }))
        .await
        .assert_ok()
        .assert_json(json!({
            "id": id,
            "name": "Joint",
            "type": "checking",
            "currency": "CHF",
            "statement_closing_day": null,
            "statement_due_day": null
        }));

    assert_eq!(accounts(&app).await[0]["currency"], "CHF");

    app.put("/api/accounts/999999")
        .json(json!({ "name": "Joint", "type": "checking", "currency": "EUR" }))
        .await
        .assert_not_found();
}

#[laravel::test(app = boot)]
async fn a_replace_runs_the_same_rules_as_a_create(app: Application) {
    let id = create(
        &app,
        json!({ "name": "Everyday", "type": "checking", "currency": "EUR" }),
    )
    .await;

    app.put(format!("/api/accounts/{id}"))
        .json(json!({ "name": "Visa", "type": "credit_card", "currency": "EUR" }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["statement_closing_day"]);

    // A refused replace leaves the stored account alone.
    app.get(format!("/api/accounts/{id}"))
        .await
        .assert_ok()
        .assert_json(json!({ "name": "Everyday", "type": "checking" }));
}

#[laravel::test(app = boot)]
async fn a_soft_deleted_account_disappears_and_its_row_stays(app: Application) {
    let id = create(
        &app,
        json!({ "name": "Everyday", "type": "checking", "currency": "EUR" }),
    )
    .await;

    app.delete(format!("/api/accounts/{id}"))
        .await
        .assert_no_content();

    assert!(accounts(&app).await.is_empty());
    app.assert_database_count("account", 1).await;

    app.get(format!("/api/accounts/{id}"))
        .await
        .assert_not_found();
    app.delete(format!("/api/accounts/{id}"))
        .await
        .assert_not_found();
}

#[laravel::test(app = boot)]
async fn an_account_of_each_type_is_listed_with_its_own_currency(app: Application) {
    for (name, account_type, currency) in [
        ("Everyday", "checking", "EUR"),
        ("Tokyo", "investment", "JPY"),
    ] {
        create(
            &app,
            json!({ "name": name, "type": account_type, "currency": currency }),
        )
        .await;
    }

    let listed = accounts(&app).await;
    let currencies: Vec<&str> = listed
        .iter()
        .map(|account| account["currency"].as_str().expect("a currency"))
        .collect();

    assert_eq!(currencies, ["EUR", "JPY"]);
}
