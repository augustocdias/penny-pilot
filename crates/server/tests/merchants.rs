//! End-to-end merchants: the canonical entity, its learned patterns, text resolution and the
//! merchant → category rule, through the booted application and a real temporary SQLite
//! database (ADR-0008, ADR-0014).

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

async fn merchant(app: &Application, name: &str) -> i64 {
    app.post("/api/merchants")
        .json(json!({ "name": name }))
        .await
        .assert_created()
        .json()["id"]
        .as_i64()
        .expect("the created merchant id")
}

async fn pattern(app: &Application, merchant_id: i64, regex: &str) -> i64 {
    app.post(format!("/api/merchants/{merchant_id}/patterns"))
        .json(json!({ "pattern": regex }))
        .await
        .assert_created()
        .json()["id"]
        .as_i64()
        .expect("the created pattern id")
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

async fn resolve(app: &Application, text: &str) -> serde_json::Value {
    app.post("/api/merchants/resolve")
        .json(json!({ "text": text }))
        .await
        .assert_ok()
        .json()
}

#[laravel::test(app = boot)]
async fn a_merchant_is_created_with_its_canonical_name_and_listed(app: Application) {
    let starbucks = app
        .post("/api/merchants")
        .json(json!({ "name": "  Starbucks " }))
        .await;
    starbucks
        .assert_created()
        .assert_json(json!({ "name": "Starbucks" }));

    let id = starbucks.json()["id"].as_i64().expect("the created id");
    app.get(format!("/api/merchants/{id}"))
        .await
        .assert_ok()
        .assert_json(json!({ "id": id, "name": "Starbucks" }));

    let listed = app.get("/api/merchants").await;
    listed.assert_ok();
    assert_eq!(listed.json(), json!([{ "id": id, "name": "Starbucks" }]));
}

#[laravel::test(app = boot)]
async fn a_blank_name_is_refused(app: Application) {
    app.post("/api/merchants")
        .json(json!({ "name": "   " }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["name"]);

    app.get("/api/merchants/999999").await.assert_not_found();
}

#[laravel::test(app = boot)]
async fn a_regex_pattern_is_learned_for_a_merchant(app: Application) {
    let starbucks = merchant(&app, "Starbucks").await;

    app.post(format!("/api/merchants/{starbucks}/patterns"))
        .json(json!({ "pattern": "STARBUCKS #\\d+" }))
        .await
        .assert_created()
        .assert_json(json!({
            "merchant_id": starbucks,
            "pattern": "STARBUCKS #\\d+"
        }));

    let patterns = app
        .get(format!("/api/merchants/{starbucks}/patterns"))
        .await;
    patterns.assert_ok();
    assert_eq!(
        patterns
            .json()
            .as_array()
            .expect("a list of patterns")
            .len(),
        1
    );
    assert_eq!(patterns.json()[0]["merchant_id"], starbucks);
}

#[laravel::test(app = boot)]
async fn a_blank_or_broken_pattern_and_an_unknown_merchant_are_refused(app: Application) {
    let starbucks = merchant(&app, "Starbucks").await;

    app.post(format!("/api/merchants/{starbucks}/patterns"))
        .json(json!({ "pattern": "  " }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["pattern"]);

    app.post(format!("/api/merchants/{starbucks}/patterns"))
        .json(json!({ "pattern": "STARBUCKS (" }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["pattern"]);

    app.post("/api/merchants/999999/patterns")
        .json(json!({ "pattern": "STARBUCKS" }))
        .await
        .assert_not_found();
}

#[laravel::test(app = boot)]
async fn source_text_resolves_to_its_merchant(app: Application) {
    let starbucks = merchant(&app, "Starbucks").await;
    pattern(&app, starbucks, "STARBUCKS #\\d+").await;

    assert_eq!(
        resolve(&app, "  STARBUCKS #04728   LISBOA ").await,
        json!({
            "outcome": "resolved",
            "merchant": { "id": starbucks, "name": "Starbucks" }
        })
    );
}

#[laravel::test(app = boot)]
async fn text_no_pattern_matches_defers_instead_of_guessing(app: Application) {
    let starbucks = merchant(&app, "Starbucks").await;
    pattern(&app, starbucks, "STARBUCKS #\\d+").await;

    assert_eq!(
        resolve(&app, "CONTINENTE LISBOA").await,
        json!({ "outcome": "unmatched" })
    );
}

#[laravel::test(app = boot)]
async fn two_merchants_matching_one_text_defer_as_ambiguous(app: Application) {
    let starbucks = merchant(&app, "Starbucks").await;
    let amazon = merchant(&app, "Amazon").await;
    pattern(&app, starbucks, "STARBUCKS").await;
    pattern(&app, amazon, "AMZN|AMAZON").await;

    assert_eq!(
        resolve(&app, "AMZN Mktp STARBUCKS EU").await,
        json!({
            "outcome": "ambiguous",
            "merchants": [
                { "id": starbucks, "name": "Starbucks" },
                { "id": amazon, "name": "Amazon" }
            ]
        })
    );
}

#[laravel::test(app = boot)]
async fn a_rule_is_stored_once_per_merchant_id(app: Application) {
    let starbucks = merchant(&app, "Starbucks").await;
    let food = category(&app, "Food").await;
    let leisure = category(&app, "Leisure").await;

    app.get(format!("/api/merchants/{starbucks}/rule"))
        .await
        .assert_not_found();

    app.put(format!("/api/merchants/{starbucks}/rule"))
        .json(json!({ "category_id": food }))
        .await
        .assert_ok()
        .assert_json(json!({ "merchant_id": starbucks, "category_id": food }));

    app.get(format!("/api/merchants/{starbucks}/rule"))
        .await
        .assert_ok()
        .assert_json(json!({ "merchant_id": starbucks, "category_id": food }));

    // The most recent confirmation wins; the rule stays one row for this merchant.
    app.put(format!("/api/merchants/{starbucks}/rule"))
        .json(json!({ "category_id": leisure }))
        .await
        .assert_ok()
        .assert_json(json!({ "merchant_id": starbucks, "category_id": leisure }));
    app.assert_database_count("merchant_rule", 1).await;

    app.put(format!("/api/merchants/{starbucks}/rule"))
        .json(json!({ "category_id": 999_999 }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["category_id"]);

    app.put("/api/merchants/999999/rule")
        .json(json!({ "category_id": food }))
        .await
        .assert_not_found();
}

#[laravel::test(app = boot)]
async fn editing_a_pattern_leaves_a_stored_resolution_unchanged(app: Application) {
    let account = app
        .post("/api/accounts")
        .json(json!({ "name": "Everyday", "type": "checking", "currency": "EUR" }))
        .await
        .assert_created()
        .json()["id"]
        .as_i64()
        .expect("the created account id");
    let starbucks = merchant(&app, "Starbucks").await;
    let learned = pattern(&app, starbucks, "STARBUCKS #\\d+").await;

    let transaction = app
        .post("/api/transactions")
        .json(json!({
            "type": "expense",
            "amount_minor": 350,
            "occurred_at": "2026-12-19",
            "account_id": account,
            "merchant_id": starbucks,
            "source": { "name": "STARBUCKS #04728" }
        }))
        .await
        .assert_created()
        .json()["id"]
        .as_i64()
        .expect("the created transaction id");

    app.patch(format!("/api/merchants/{starbucks}/patterns/{learned}"))
        .json(json!({ "pattern": "COSTA" }))
        .await
        .assert_ok()
        .assert_json(json!({
            "id": learned,
            "merchant_id": starbucks,
            "pattern": "COSTA"
        }));

    // Only new text follows the edited pattern.
    assert_eq!(
        resolve(&app, "STARBUCKS #04728").await,
        json!({ "outcome": "unmatched" })
    );
    assert_eq!(
        resolve(&app, "COSTA COFFEE").await,
        json!({
            "outcome": "resolved",
            "merchant": { "id": starbucks, "name": "Starbucks" }
        })
    );

    // The transaction keeps the merchant it was stored with.
    app.get(format!("/api/transactions/{transaction}"))
        .await
        .assert_ok()
        .assert_json(json!({ "id": transaction, "merchant_id": starbucks }));
}

#[laravel::test(app = boot)]
async fn an_unknown_pattern_cannot_be_edited(app: Application) {
    let starbucks = merchant(&app, "Starbucks").await;
    let learned = pattern(&app, starbucks, "STARBUCKS").await;

    app.patch(format!("/api/merchants/{starbucks}/patterns/999999"))
        .json(json!({ "pattern": "COSTA" }))
        .await
        .assert_not_found();

    app.patch(format!("/api/merchants/999999/patterns/{learned}"))
        .json(json!({ "pattern": "COSTA" }))
        .await
        .assert_not_found();

    // The stored pattern is untouched by the refused edits.
    app.patch(format!("/api/merchants/{starbucks}/patterns/{learned}"))
        .json(json!({ "pattern": "STARBUCKS (" }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["pattern"]);
    assert_eq!(
        resolve(&app, "STARBUCKS #04728").await,
        json!({
            "outcome": "resolved",
            "merchant": { "id": starbucks, "name": "Starbucks" }
        })
    );
}
