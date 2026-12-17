//! End-to-end categories: the seeded tree and its CRUD, through the booted application and a
//! real temporary SQLite database (ADR-0014).

use std::sync::Arc;

use laravel::Application;
use laravel::testing::prelude::*;
use penny_pilot_adapters::fake::FakeSecretStore;
use penny_pilot_adapters::model::{Models, Provider};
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

    configure_with(config, Models::from_provider(Provider::None), secrets, &dir)
        .expect("the application builds")
        .for_testing(&dir)
        .refresh_database()
        .create()
}

async fn categories(app: &Application) -> Vec<serde_json::Value> {
    let response = app.get("/api/categories").await;
    response.assert_ok();

    response
        .json()
        .as_array()
        .expect("a list of categories")
        .clone()
}

async fn category_named(app: &Application, name: &str) -> serde_json::Value {
    categories(app)
        .await
        .into_iter()
        .find(|category| category["name"] == name)
        .unwrap_or_else(|| panic!("a category named {name}"))
}

async fn id_named(app: &Application, name: &str) -> i64 {
    category_named(app, name).await["id"]
        .as_i64()
        .expect("an id")
}

#[laravel::test(app = boot)]
async fn the_seed_categories_ship_with_every_database(app: Application) {
    let names: Vec<String> = categories(&app)
        .await
        .iter()
        .map(|category| category["name"].as_str().expect("a name").to_owned())
        .collect();

    assert_eq!(
        names,
        [
            "Food",
            "Transport",
            "Housing",
            "Utilities",
            "Leisure",
            "Health",
            "Shopping",
            "Salary",
            "Interest",
        ]
    );

    for category in categories(&app).await {
        assert_eq!(category["parent_id"], serde_json::Value::Null);
    }
}

#[laravel::test(app = boot)]
async fn a_category_is_created_under_a_parent(app: Application) {
    let food = id_named(&app, "Food").await;

    let response = app
        .post("/api/categories")
        .json(json!({ "name": "  Groceries ", "parent_id": food }))
        .await;
    response
        .assert_created()
        .assert_json(json!({ "name": "Groceries", "parent_id": food }));

    let created = category_named(&app, "Groceries").await;
    assert_eq!(created["id"], response.json()["id"]);
    assert_eq!(created["parent_id"], food);
}

#[laravel::test(app = boot)]
async fn a_seed_category_is_renamed(app: Application) {
    let food = id_named(&app, "Food").await;

    app.patch(format!("/api/categories/{food}"))
        .json(json!({ "name": "Food & drink" }))
        .await
        .assert_ok()
        .assert_json(json!({ "id": food, "name": "Food & drink" }));

    assert_eq!(category_named(&app, "Food & drink").await["id"], food);
    assert!(categories(&app).await.iter().all(|c| c["name"] != "Food"));
}

#[laravel::test(app = boot)]
async fn a_category_moves_to_the_top_and_a_cycle_is_refused(app: Application) {
    let food = id_named(&app, "Food").await;
    let groceries = app
        .post("/api/categories")
        .json(json!({ "name": "Groceries", "parent_id": food }))
        .await
        .json()["id"]
        .as_i64()
        .expect("the created id");

    app.patch(format!("/api/categories/{food}"))
        .json(json!({ "parent_id": groceries }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["parent_id"]);

    app.patch(format!("/api/categories/{groceries}"))
        .json(json!({ "parent_id": null }))
        .await
        .assert_ok()
        .assert_json(json!({ "parent_id": null }));
}

#[laravel::test(app = boot)]
async fn a_blank_name_and_an_unknown_parent_are_refused(app: Application) {
    app.post("/api/categories")
        .json(json!({ "name": "   " }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["name"]);

    app.post("/api/categories")
        .json(json!({ "name": "Pets", "parent_id": 999_999 }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["parent_id"]);
}

#[laravel::test(app = boot)]
async fn a_soft_deleted_category_disappears_and_its_row_stays(app: Application) {
    let pets = app
        .post("/api/categories")
        .json(json!({ "name": "Pets" }))
        .await
        .json()["id"]
        .as_i64()
        .expect("the created id");

    app.delete(format!("/api/categories/{pets}"))
        .await
        .assert_no_content();

    assert!(categories(&app).await.iter().all(|c| c["name"] != "Pets"));
    // Nine seeds plus the created row: the row is marked, not removed.
    app.assert_database_count("category", 10).await;
}

#[laravel::test(app = boot)]
async fn a_category_with_children_cannot_be_deleted(app: Application) {
    let food = id_named(&app, "Food").await;
    app.post("/api/categories")
        .json(json!({ "name": "Groceries", "parent_id": food }))
        .await
        .assert_created();

    app.delete(format!("/api/categories/{food}"))
        .await
        .assert_unprocessable()
        .assert_invalid(&["id"]);

    assert_eq!(category_named(&app, "Food").await["id"], food);
}

#[laravel::test(app = boot)]
async fn a_category_is_shown_by_id_and_an_unknown_one_is_not_found(app: Application) {
    let food = id_named(&app, "Food").await;

    app.get(format!("/api/categories/{food}"))
        .await
        .assert_ok()
        .assert_json(json!({ "id": food, "name": "Food", "parent_id": null }));

    app.get("/api/categories/999999").await.assert_not_found();
}

#[laravel::test(app = boot)]
async fn a_rename_needs_a_name_when_the_field_is_sent(app: Application) {
    let transport = id_named(&app, "Transport").await;

    app.patch(format!("/api/categories/{transport}"))
        .json(json!({ "name": "   " }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["name"]);

    app.patch(format!("/api/categories/{transport}"))
        .json(json!({ "name": null }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["name"]);

    // A left-out name keeps the current one.
    app.patch(format!("/api/categories/{transport}"))
        .json(json!({ "parent_id": null }))
        .await
        .assert_ok();

    assert_eq!(category_named(&app, "Transport").await["id"], transport);
}

#[laravel::test(app = boot)]
async fn deleting_an_unknown_category_is_not_found(app: Application) {
    app.delete("/api/categories/999999")
        .await
        .assert_not_found();
}

#[laravel::test(app = boot)]
async fn a_soft_deleted_category_cannot_be_changed(app: Application) {
    let pets = app
        .post("/api/categories")
        .json(json!({ "name": "Pets" }))
        .await
        .json()["id"]
        .as_i64()
        .expect("the created id");
    app.delete(format!("/api/categories/{pets}"))
        .await
        .assert_no_content();

    app.patch(format!("/api/categories/{pets}"))
        .json(json!({ "name": "Birds" }))
        .await
        .assert_not_found();
    app.get(format!("/api/categories/{pets}"))
        .await
        .assert_not_found();

    // The row keeps its name: a refused update must not revive or rewrite it.
    app.assert_database_has("category", json!({ "id": pets, "name": "Pets" }))
        .await;
}

#[laravel::test(app = boot)]
async fn every_category_row_carries_its_write_timestamps(app: Application) {
    let pets = app
        .post("/api/categories")
        .json(json!({ "name": "Pets" }))
        .await
        .json()["id"]
        .as_i64()
        .expect("the created id");
    app.patch(format!("/api/categories/{pets}"))
        .json(json!({ "name": "Pets & animals" }))
        .await
        .assert_ok();

    // The seed rows and the created row both carry the write timestamps.
    app.assert_database_missing("category", json!({ "created_at": null }))
        .await;
    app.assert_database_missing("category", json!({ "updated_at": null }))
        .await;
}
