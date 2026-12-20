//! End-to-end transfers: two linked legs, a pending leg filled by the match or named by hand,
//! and a cross-currency transfer with its manual rate and fee, through the booted application
//! and a real temporary SQLite database (ADR-0014).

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

async fn account(app: &Application, name: &str, currency: &str) -> i64 {
    app.post("/api/accounts")
        .json(json!({ "name": name, "type": "checking", "currency": currency }))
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

#[laravel::test(app = boot)]
async fn a_transfer_records_two_linked_legs(app: Application) {
    let everyday = account(&app, "Everyday", "EUR").await;
    let savings = account(&app, "Savings", "EUR").await;

    let created = app
        .post("/api/transfers")
        .json(json!({
            "occurred_at": "2026-12-19",
            "source_account_id": everyday,
            "dest_account_id": savings,
            "source_amount_minor": 10_000
        }))
        .await
        .assert_created()
        .json()
        .clone();

    assert_eq!(created["source_amount_minor"], 10_000);
    assert_eq!(created["dest_amount_minor"], 10_000);
    assert_eq!(created["rate"], json!(null));
    assert_eq!(created["fee_minor"], json!(null));
    assert_eq!(created["source_leg"]["type"], "transfer");
    assert_eq!(created["source_leg"]["account_id"], everyday);
    assert_eq!(created["source_leg"]["amount_minor"], 10_000);
    assert_eq!(created["source_leg"]["occurred_at"], "2026-12-19");
    assert_eq!(created["source_leg"]["category_id"], json!(null));
    assert_eq!(created["dest_leg"]["type"], "transfer");
    assert_eq!(created["dest_leg"]["account_id"], savings);
    assert_eq!(created["dest_leg"]["amount_minor"], 10_000);
    app.assert_database_count("transfer", 1).await;

    // A leg is a transaction of type transfer with no category, so no spend or budget counts it.
    let legs = app
        .get("/api/transactions")
        .await
        .assert_ok()
        .json()
        .as_array()
        .expect("a list of transactions")
        .clone();
    assert_eq!(legs.len(), 2);
    assert!(legs.iter().all(|leg| leg["type"] == "transfer"));
    assert!(legs.iter().all(|leg| leg["category_id"].is_null()));

    let id = created["id"].as_i64().expect("the created transfer id");
    app.get(format!("/api/transfers/{id}"))
        .await
        .assert_ok()
        .assert_json(json!({ "id": id, "dest_leg": { "account_id": savings } }));

    let listed = app
        .get("/api/transfers")
        .await
        .assert_ok()
        .json()
        .as_array()
        .expect("a list of transfers")
        .clone();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["source_leg"]["account_id"], everyday);
}

#[laravel::test(app = boot)]
async fn a_pending_leg_is_filled_by_the_counterpart_that_arrives(app: Application) {
    let everyday = account(&app, "Everyday", "EUR").await;
    let savings = account(&app, "Savings", "EUR").await;

    let created = app
        .post("/api/transfers")
        .json(json!({
            "occurred_at": "2026-12-19",
            "source_account_id": everyday,
            "dest_account_id": savings,
            "source_amount_minor": 10_000,
            "pending": "destination"
        }))
        .await
        .assert_created()
        .json()
        .clone();

    assert_eq!(created["dest_leg"], json!(null));
    assert_eq!(created["source_leg"]["account_id"], everyday);
    let id = created["id"].as_i64().expect("the created transfer id");

    // Nothing has arrived on the destination account yet.
    app.post(format!("/api/transfers/{id}/fill"))
        .json(json!({}))
        .await
        .assert_unprocessable()
        .assert_invalid(&["transaction_id"]);

    // A transaction on another amount is not the counterpart.
    app.post("/api/transactions")
        .json(json!({
            "type": "income",
            "amount_minor": 9_000,
            "occurred_at": "2026-12-19",
            "account_id": savings
        }))
        .await
        .assert_created();
    app.post(format!("/api/transfers/{id}/fill"))
        .json(json!({}))
        .await
        .assert_unprocessable()
        .assert_invalid(&["transaction_id"]);

    // The counterpart arrives: same account, amount and date.
    let arrived = app
        .post("/api/transactions")
        .json(json!({
            "type": "income",
            "amount_minor": 10_000,
            "occurred_at": "2026-12-19",
            "account_id": savings
        }))
        .await
        .assert_created()
        .json()["id"]
        .as_i64()
        .expect("the arriving transaction id");

    let filled = app
        .post(format!("/api/transfers/{id}/fill"))
        .json(json!({}))
        .await
        .assert_ok()
        .json()
        .clone();
    assert_eq!(filled["dest_leg"]["id"], arrived);
    assert_eq!(filled["dest_leg"]["type"], "transfer");
    assert_eq!(filled["dest_leg"]["category_id"], json!(null));

    // Both legs are present, so the transfer refuses a second fill.
    app.post(format!("/api/transfers/{id}/fill"))
        .json(json!({ "transaction_id": arrived }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["pending"]);
    app.assert_database_count("transfer", 1).await;
}

#[laravel::test(app = boot)]
async fn a_counterpart_on_another_date_is_named_by_hand(app: Application) {
    let everyday = account(&app, "Everyday", "EUR").await;
    let savings = account(&app, "Savings", "EUR").await;
    let food = category(&app, "Food").await;

    let id = app
        .post("/api/transfers")
        .json(json!({
            "occurred_at": "2026-12-19",
            "source_account_id": everyday,
            "dest_account_id": savings,
            "source_amount_minor": 5_000,
            "pending": "destination"
        }))
        .await
        .assert_created()
        .json()["id"]
        .as_i64()
        .expect("the created transfer id");

    // The bank posted the credit a day later, with a category of its own.
    let late = app
        .post("/api/transactions")
        .json(json!({
            "type": "income",
            "amount_minor": 5_000,
            "occurred_at": "2026-12-20",
            "account_id": savings,
            "splits": [{ "category_id": food, "amount_minor": 5_000 }]
        }))
        .await
        .assert_created()
        .json()["id"]
        .as_i64()
        .expect("the late transaction id");

    app.post(format!("/api/transfers/{id}/fill"))
        .json(json!({}))
        .await
        .assert_unprocessable()
        .assert_invalid(&["transaction_id"]);

    let filled = app
        .post(format!("/api/transfers/{id}/fill"))
        .json(json!({ "transaction_id": late }))
        .await
        .assert_ok()
        .json()
        .clone();
    assert_eq!(filled["dest_leg"]["id"], late);
    assert_eq!(filled["dest_leg"]["occurred_at"], "2026-12-20");

    // The counterpart is a transfer leg now: it keeps no category and no split line.
    app.get(format!("/api/transactions/{late}"))
        .await
        .assert_ok()
        .assert_json(json!({
            "type": "transfer",
            "category_id": null,
            "splits": []
        }));
    app.assert_database_count("split", 0).await;
}

#[laravel::test(app = boot)]
async fn two_matching_counterparts_are_refused_until_one_is_named(app: Application) {
    let everyday = account(&app, "Everyday", "EUR").await;
    let savings = account(&app, "Savings", "EUR").await;

    let id = app
        .post("/api/transfers")
        .json(json!({
            "occurred_at": "2026-12-19",
            "source_account_id": everyday,
            "dest_account_id": savings,
            "source_amount_minor": 3_000,
            "pending": "destination"
        }))
        .await
        .assert_created()
        .json()["id"]
        .as_i64()
        .expect("the created transfer id");

    let mut arrived = Vec::new();
    for _ in 0..2 {
        arrived.push(
            app.post("/api/transactions")
                .json(json!({
                    "type": "income",
                    "amount_minor": 3_000,
                    "occurred_at": "2026-12-19",
                    "account_id": savings
                }))
                .await
                .assert_created()
                .json()["id"]
                .as_i64()
                .expect("the arriving transaction id"),
        );
    }

    app.post(format!("/api/transfers/{id}/fill"))
        .json(json!({}))
        .await
        .assert_unprocessable()
        .assert_invalid(&["transaction_id"]);

    app.post(format!("/api/transfers/{id}/fill"))
        .json(json!({ "transaction_id": arrived[1] }))
        .await
        .assert_ok()
        .assert_json(json!({ "dest_leg": { "id": arrived[1] } }));
}

#[laravel::test(app = boot)]
async fn a_leg_belongs_to_one_transfer_only(app: Application) {
    let everyday = account(&app, "Everyday", "EUR").await;
    let savings = account(&app, "Savings", "EUR").await;

    let created = app
        .post("/api/transfers")
        .json(json!({
            "occurred_at": "2026-12-19",
            "source_account_id": everyday,
            "dest_account_id": savings,
            "source_amount_minor": 10_000
        }))
        .await
        .assert_created()
        .json()
        .clone();
    let leg = created["dest_leg"]["id"]
        .as_i64()
        .expect("the destination leg id");

    let second = app
        .post("/api/transfers")
        .json(json!({
            "occurred_at": "2026-12-19",
            "source_account_id": savings,
            "dest_account_id": everyday,
            "source_amount_minor": 10_000,
            "pending": "source"
        }))
        .await
        .assert_created()
        .json()["id"]
        .as_i64()
        .expect("the second transfer id");

    app.post(format!("/api/transfers/{second}/fill"))
        .json(json!({ "transaction_id": leg }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["transaction_id"]);
}

#[laravel::test(app = boot)]
async fn a_cross_currency_transfer_records_its_manual_rate_and_fee(app: Application) {
    let euro = account(&app, "Everyday", "EUR").await;
    let dollar = account(&app, "US Dollars", "USD").await;

    app.post("/api/transfers")
        .json(json!({
            "occurred_at": "2026-12-19",
            "source_account_id": euro,
            "dest_account_id": dollar,
            "source_amount_minor": 100_000,
            "dest_amount_minor": 92_000,
            "rate": " 0.92 ",
            "fee_minor": 250
        }))
        .await
        .assert_created()
        .assert_json(json!({
            "source_amount_minor": 100_000,
            "dest_amount_minor": 92_000,
            "rate": "0.92",
            "fee_minor": 250,
            "source_leg": { "amount_minor": 100_000, "account_id": euro },
            "dest_leg": { "amount_minor": 92_000, "account_id": dollar }
        }));

    // A zero fee is no fee, so a client that always sends the field is accepted.
    app.post("/api/transfers")
        .json(json!({
            "occurred_at": "2026-12-19",
            "source_account_id": euro,
            "dest_account_id": dollar,
            "source_amount_minor": 100_000,
            "dest_amount_minor": 92_000,
            "rate": "0.92",
            "fee_minor": 0
        }))
        .await
        .assert_created()
        .assert_json(json!({ "fee_minor": null }));

    // The rate is what the transfer used, so it is required across currencies.
    app.post("/api/transfers")
        .json(json!({
            "occurred_at": "2026-12-19",
            "source_account_id": euro,
            "dest_account_id": dollar,
            "source_amount_minor": 100_000,
            "dest_amount_minor": 92_000
        }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["rate"]);

    // Without the amount that lands, the destination leg has nothing to record.
    app.post("/api/transfers")
        .json(json!({
            "occurred_at": "2026-12-19",
            "source_account_id": euro,
            "dest_account_id": dollar,
            "source_amount_minor": 100_000,
            "rate": "0.92"
        }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["dest_amount_minor"]);

    // A transfer between accounts of one currency records no rate and no fee.
    let other_euro = account(&app, "Savings", "EUR").await;
    for body in [
        json!({
            "occurred_at": "2026-12-19",
            "source_account_id": euro,
            "dest_account_id": other_euro,
            "source_amount_minor": 100_000,
            "rate": "1"
        }),
        json!({
            "occurred_at": "2026-12-19",
            "source_account_id": euro,
            "dest_account_id": other_euro,
            "source_amount_minor": 100_000,
            "fee_minor": 100
        }),
    ] {
        let field = if body["rate"].is_null() {
            "fee_minor"
        } else {
            "rate"
        };

        app.post("/api/transfers")
            .json(body)
            .await
            .assert_unprocessable()
            .assert_invalid(&[field]);
    }
}

#[laravel::test(app = boot)]
async fn a_pending_leg_matches_by_the_amount_that_lands_on_its_side(app: Application) {
    let euro = account(&app, "Everyday", "EUR").await;
    let dollar = account(&app, "US Dollars", "USD").await;

    let id = app
        .post("/api/transfers")
        .json(json!({
            "occurred_at": "2026-12-19",
            "source_account_id": euro,
            "dest_account_id": dollar,
            "source_amount_minor": 100_000,
            "dest_amount_minor": 92_000,
            "rate": "0.92",
            "pending": "destination"
        }))
        .await
        .assert_created()
        .json()["id"]
        .as_i64()
        .expect("the created transfer id");

    // An expense moves money out of the destination account, so it is not the credit.
    app.post("/api/transactions")
        .json(json!({
            "type": "expense",
            "amount_minor": 92_000,
            "occurred_at": "2026-12-19",
            "account_id": dollar
        }))
        .await
        .assert_created();

    // The source amount is not what lands, so a credit of it is not the counterpart either.
    app.post("/api/transactions")
        .json(json!({
            "type": "income",
            "amount_minor": 100_000,
            "occurred_at": "2026-12-19",
            "account_id": dollar
        }))
        .await
        .assert_created();

    app.post(format!("/api/transfers/{id}/fill"))
        .json(json!({}))
        .await
        .assert_unprocessable()
        .assert_invalid(&["transaction_id"]);

    let landed = app
        .post("/api/transactions")
        .json(json!({
            "type": "income",
            "amount_minor": 92_000,
            "occurred_at": "2026-12-19",
            "account_id": dollar
        }))
        .await
        .assert_created()
        .json()["id"]
        .as_i64()
        .expect("the arriving credit id");

    app.post(format!("/api/transfers/{id}/fill"))
        .json(json!({}))
        .await
        .assert_ok()
        .assert_json(json!({ "dest_leg": { "id": landed, "amount_minor": 92_000 } }));
}

#[laravel::test(app = boot)]
async fn a_pending_leg_is_not_filled_into_a_deleted_account(app: Application) {
    let everyday = account(&app, "Everyday", "EUR").await;
    let savings = account(&app, "Savings", "EUR").await;

    let id = app
        .post("/api/transfers")
        .json(json!({
            "occurred_at": "2026-12-19",
            "source_account_id": everyday,
            "dest_account_id": savings,
            "source_amount_minor": 5_000,
            "pending": "destination"
        }))
        .await
        .assert_created()
        .json()["id"]
        .as_i64()
        .expect("the created transfer id");

    app.delete(format!("/api/accounts/{savings}"))
        .await
        .assert_no_content();

    let arrived = app
        .post("/api/transactions")
        .json(json!({
            "type": "income",
            "amount_minor": 5_000,
            "occurred_at": "2026-12-19",
            "account_id": everyday
        }))
        .await
        .assert_created()
        .json()["id"]
        .as_i64()
        .expect("the arriving transaction id");

    app.post(format!("/api/transfers/{id}/fill"))
        .json(json!({ "transaction_id": arrived }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["pending"]);
}

#[laravel::test(app = boot)]
async fn a_leg_is_not_replaced_on_its_own(app: Application) {
    let everyday = account(&app, "Everyday", "EUR").await;
    let savings = account(&app, "Savings", "EUR").await;

    let created = app
        .post("/api/transfers")
        .json(json!({
            "occurred_at": "2026-12-19",
            "source_account_id": everyday,
            "dest_account_id": savings,
            "source_amount_minor": 10_000
        }))
        .await
        .assert_created()
        .json()
        .clone();
    let leg = created["dest_leg"]["id"].as_i64().expect("the leg id");

    app.put(format!("/api/transactions/{leg}"))
        .json(json!({
            "type": "expense",
            "amount_minor": 10_000,
            "occurred_at": "2026-12-19",
            "account_id": savings
        }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["type"]);

    // The leg is still a transfer, so nothing counts it as spending.
    app.get(format!("/api/transactions/{leg}"))
        .await
        .assert_ok()
        .assert_json(json!({ "type": "transfer", "category_id": null }));
}

#[laravel::test(app = boot)]
async fn a_transfer_moves_money_between_two_different_live_accounts(app: Application) {
    let everyday = account(&app, "Everyday", "EUR").await;
    let savings = account(&app, "Savings", "EUR").await;

    app.post("/api/transfers")
        .json(json!({
            "occurred_at": "2026-12-19",
            "source_account_id": everyday,
            "dest_account_id": everyday,
            "source_amount_minor": 1_000
        }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["dest_account_id"]);

    app.post("/api/transfers")
        .json(json!({
            "occurred_at": "2026-12-19",
            "source_account_id": 999_999,
            "dest_account_id": savings,
            "source_amount_minor": 1_000
        }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["source_account_id"]);

    app.post("/api/transfers")
        .json(json!({
            "occurred_at": "2026-12-19",
            "source_account_id": everyday,
            "dest_account_id": 999_999,
            "source_amount_minor": 1_000
        }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["dest_account_id"]);

    for amount_minor in [0, -1] {
        app.post("/api/transfers")
            .json(json!({
                "occurred_at": "2026-12-19",
                "source_account_id": everyday,
                "dest_account_id": savings,
                "source_amount_minor": amount_minor
            }))
            .await
            .assert_unprocessable()
            .assert_invalid(&["source_amount_minor"]);
    }

    app.post("/api/transfers")
        .json(json!({
            "occurred_at": "2026-02-30",
            "source_account_id": everyday,
            "dest_account_id": savings,
            "source_amount_minor": 1_000
        }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["occurred_at"]);

    app.get("/api/transfers/999999").await.assert_not_found();
    app.post("/api/transfers/999999/fill")
        .json(json!({}))
        .await
        .assert_not_found();
}
