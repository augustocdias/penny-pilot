//! End-to-end runtime configuration (ADR-0010): the tunables the SQLite file holds, which every
//! request reads so a change needs no restart, and the per-user webhook that carries a URL alone.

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

fn defaults() -> serde_json::Value {
    json!({
        "budget_rollover": false,
        "unusual_spend_multiplier": 3.0,
        "unusual_spend_threshold_minor": null
    })
}

async fn webhook(app: &Application, url: &str) -> i64 {
    app.post("/api/webhooks")
        .json(json!({ "url": url }))
        .await
        .assert_created()
        .json()["id"]
        .as_i64()
        .expect("the created webhook id")
}

#[laravel::test(app = boot)]
async fn the_runtime_config_starts_at_its_defaults(app: Application) {
    app.get("/api/config")
        .await
        .assert_ok()
        .assert_json(defaults());

    // The migration seeds the row, so this answer comes from SQLite rather than the fallback.
    app.assert_database_count("config", 1).await;
}

#[laravel::test(app = boot)]
async fn a_tunable_takes_effect_on_the_next_request(app: Application) {
    let changed = json!({
        "budget_rollover": true,
        "unusual_spend_multiplier": 2.5,
        "unusual_spend_threshold_minor": 50_000
    });

    app.put("/api/config")
        .json(changed.clone())
        .await
        .assert_ok()
        .assert_json(changed.clone());

    app.get("/api/config")
        .await
        .assert_ok()
        .assert_json(changed);

    // One row: the table holds this database's settings, not the history of them.
    app.assert_database_count("config", 1).await;
}

#[laravel::test(app = boot)]
async fn a_tunable_that_could_never_flag_a_spend_is_refused(app: Application) {
    for multiplier in [0.0, -1.5] {
        app.put("/api/config")
            .json(json!({
                "budget_rollover": false,
                "unusual_spend_multiplier": multiplier,
                "unusual_spend_threshold_minor": null
            }))
            .await
            .assert_unprocessable()
            .assert_invalid(&["unusual_spend_multiplier"]);
    }

    app.put("/api/config")
        .json(json!({
            "budget_rollover": false,
            "unusual_spend_multiplier": 3.0,
            "unusual_spend_threshold_minor": -1
        }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["unusual_spend_threshold_minor"]);

    app.get("/api/config")
        .await
        .assert_ok()
        .assert_json(defaults());
}

#[laravel::test(app = boot)]
async fn a_webhook_is_stored_with_its_url_alone(app: Application) {
    let url = "https://example.test/hooks/penny";
    let id = webhook(&app, url).await;

    // The answer carries an id and a url, so no secret rides along (ADR-0010).
    app.get("/api/webhooks")
        .await
        .assert_ok()
        .assert_json(json!([{ "id": id, "url": url }]));

    app.assert_database_count("webhook", 1).await;
}

#[laravel::test(app = boot)]
async fn a_webhook_needs_a_web_address(app: Application) {
    for url in [
        "example.test/hooks",
        "ftp://example.test/hooks",
        "https://user:pass@example.test/hooks",
    ] {
        app.post("/api/webhooks")
            .json(json!({ "url": url }))
            .await
            .assert_unprocessable()
            .assert_invalid(&["url"]);
    }

    app.post("/api/webhooks")
        .json(json!({ "url": "" }))
        .await
        .assert_unprocessable();

    app.get("/api/webhooks")
        .await
        .assert_ok()
        .assert_json(json!([]));
}

#[laravel::test(app = boot)]
async fn a_webhook_is_removed(app: Application) {
    let id = webhook(&app, "https://example.test/hooks/penny").await;

    app.delete(format!("/api/webhooks/{id}"))
        .await
        .assert_no_content();

    app.get("/api/webhooks")
        .await
        .assert_ok()
        .assert_json(json!([]));

    app.delete(format!("/api/webhooks/{id}"))
        .await
        .assert_not_found();
}
