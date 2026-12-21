//! End-to-end auto-categorization (ADR-0007, ADR-0014): one durable job per transaction saved
//! without a category, parked while no model is configured and fired once one is.

use std::path::{Path, PathBuf};

use std::sync::Arc;

use chrono::NaiveDate;
use laravel::Application;
use laravel::db;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use penny_pilot_adapters::model::Models;
use penny_pilot_core::Error;
use penny_pilot_core::Result as CoreResult;
use penny_pilot_core::ask::Query;
use penny_pilot_core::ports::{BoxFuture, ModelProvider, SecretStore, Suggestion};
use penny_pilot_server::bootstrap::{AppConfig, configure_with};
use penny_pilot_server::transactions::service::{self, Categorization};
use penny_pilot_test_support::{FakeModel, FakeSecretStore};

const CONFIG: &str = r#"
[app]
bind = "127.0.0.1:8787"
database_path = "DATABASE_PATH"

[model]
provider = "none"
"#;

/// Boot the application on `dir` with `toml` (holding a `DATABASE_PATH` placeholder), with
/// `models` behind the classifier role.
fn boot_from(dir: &Path, toml: &str, models: Models) -> Application {
    let database = dir.join("penny-pilot.sqlite");
    let config_path = dir.join("config.toml");
    let toml = toml.replace("DATABASE_PATH", &database.display().to_string());
    std::fs::write(&config_path, toml).expect("the config file");

    let config = AppConfig::load(Some(&config_path)).expect("the configuration loads");
    let secrets: Arc<dyn SecretStore> = FakeSecretStore::with("unused_api_key", "unused");

    configure_with(config, models, secrets, dir)
        .expect("the application builds")
        .for_testing(dir)
        .create()
}

fn boot_in(dir: &Path, models: Models) -> Application {
    boot_from(dir, CONFIG, models)
}

/// A gate of 0.95 in front of a model that answers 0.9, so the default 0.7 would take it.
fn boot_with_a_strict_threshold() -> Application {
    const STRICT: &str = r#"
[app]
bind = "127.0.0.1:8787"
database_path = "DATABASE_PATH"

[model]
provider = "none"
confidence_threshold = 0.95
"#;

    boot_from(
        &temp_dir(),
        STRICT,
        Models::with_classifier(FakeModel::new("Food", 0.9)),
    )
}

/// A directory that outlives the call, so a test boots twice on one SQLite file.
fn temp_dir() -> PathBuf {
    tempfile::tempdir().expect("a temp dir").keep()
}

fn boot() -> Application {
    boot_in(&temp_dir(), Models::default())
}

fn boot_with(model: FakeModel) -> Application {
    boot_in(&temp_dir(), Models::with_classifier(model))
}

fn boot_with_a_model() -> Application {
    boot_with(FakeModel::new("Food", 0.9))
}

fn boot_with_failing_model() -> Application {
    boot_with(FakeModel::new("Food", 0.9).failing_first(1, "the model is down"))
}

fn boot_with_a_model_that_suggests_leisure() -> Application {
    boot_with(FakeModel::new("Leisure", 0.9))
}

fn boot_with_a_low_confidence_model() -> Application {
    boot_with(FakeModel::new("Food", 0.2))
}

/// A model that never answers, so a run fails and its retry has nothing to fall back on.
fn boot_with_a_broken_model() -> Application {
    boot_with(FakeModel::new("Food", 0.9).failing_first(10, "the model is down"))
}

fn boot_with_a_model_that_names_no_category() -> Application {
    boot_with(FakeModel::new("Nonsense", 0.9))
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

/// The body of one expense, with `extra` fields on top of the required ones.
fn body(account: i64, extra: serde_json::Value) -> serde_json::Value {
    let mut body = json!({
        "type": "expense",
        "amount_minor": 4999,
        "occurred_at": "2026-12-19",
        "account_id": account,
        "note": "STARBUCKS #04728",
    });
    body.as_object_mut()
        .expect("an object body")
        .extend(extra.as_object().expect("an object").clone());

    body
}

/// Saves one expense and returns the row the API answered.
async fn save(app: &Application, account: i64, extra: serde_json::Value) -> serde_json::Value {
    app.post("/api/transactions")
        .json(body(account, extra))
        .await
        .assert_created()
        .json()
        .clone()
}

async fn replace(
    app: &Application,
    id: i64,
    account: i64,
    extra: serde_json::Value,
) -> serde_json::Value {
    let response = app
        .put(format!("/api/transactions/{id}"))
        .json(body(account, extra))
        .await;
    response.assert_ok();

    response.json().clone()
}

async fn transaction(app: &Application, id: i64) -> serde_json::Value {
    let response = app.get(format!("/api/transactions/{id}")).await;
    response.assert_ok();

    response.json().clone()
}

/// The ids the review queue lists, in the order it answers them.
async fn queued(app: &Application) -> Vec<i64> {
    let response = app.get("/api/review-queue").await;
    response.assert_ok();

    response
        .json()
        .as_array()
        .expect("a list of transactions")
        .iter()
        .map(|transaction| transaction["id"].as_i64().expect("an id"))
        .collect()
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

/// The category the merchant's rule names.
async fn rule(app: &Application, merchant_id: i64) -> i64 {
    app.get(format!("/api/merchants/{merchant_id}/rule"))
        .await
        .assert_ok()
        .json()["category_id"]
        .as_i64()
        .expect("the rule's category id")
}

/// A classifier that rewrites the transaction while it "thinks", so its answer is about text the
/// row no longer holds.
struct Rewriting {
    transaction_id: i64,
}

impl ModelProvider for Rewriting {
    fn name(&self) -> &'static str {
        "rewriting"
    }

    fn classify(
        &self,
        _merchant: &str,
        _categories: &[String],
    ) -> BoxFuture<'_, CoreResult<Suggestion>> {
        let id = self.transaction_id;

        Box::pin(async move {
            db::query!(r#"UPDATE "transaction" SET note = 'CONTINENTE LISBOA' WHERE id = {id}"#)
                .statement()
                .await
                .map_err(|error| Error::Backend(error.to_string()))?;

            Ok(Suggestion {
                category: "Food".to_owned(),
                confidence: 0.9,
            })
        })
    }

    fn interpret(&self, _question: &str, _today: NaiveDate) -> BoxFuture<'_, CoreResult<Query>> {
        Box::pin(async { Err(Error::ModelNotConfigured) })
    }

    fn answer(&self, _question: &str) -> BoxFuture<'_, CoreResult<String>> {
        Box::pin(async { Err(Error::ModelNotConfigured) })
    }
}

#[laravel::test(app = boot_with_a_model)]
async fn a_run_writes_nothing_when_the_text_changed_while_the_model_answered(
    app: Application,
) -> laravel::Result<()> {
    db::migrate().await?;

    let account = account(&app).await;
    let saved = save(&app, account, json!({})).await;
    let id = saved["id"].as_i64().expect("an id");

    let outcome = service::auto_categorize(id, &Rewriting { transaction_id: id }, 0.7).await?;

    // The run classified STARBUCKS, and the row now reads CONTINENTE, so nothing is written.
    assert!(matches!(outcome, Categorization::Superseded));
    assert_eq!(
        transaction(&app, id).await["category_id"],
        serde_json::Value::Null
    );
    assert!(queued(&app).await.is_empty());

    Ok(())
}

#[laravel::test(app = boot_with_a_model)]
async fn a_saved_transaction_without_a_category_is_categorized_by_one_job(
    app: Application,
) -> laravel::Result<()> {
    db::migrate().await?;

    let account = account(&app).await;
    let first = save(&app, account, json!({})).await;
    let second = save(&app, account, json!({})).await;

    app.assert_database_count("jobs", 2).await;

    app.command("queue:work --stop-when-empty")
        .await
        .assert_successful();

    let food = category(&app, "Food").await;
    assert_eq!(
        transaction(&app, first["id"].as_i64().expect("an id")).await["category_id"],
        food
    );
    assert_eq!(
        transaction(&app, second["id"].as_i64().expect("an id")).await["category_id"],
        food
    );
    app.assert_database_empty("jobs").await;

    Ok(())
}

#[laravel::test(app = boot_with_a_model)]
async fn a_transaction_that_already_names_its_categories_enqueues_no_job(
    app: Application,
) -> laravel::Result<()> {
    db::migrate().await?;

    let account = account(&app).await;
    let food = category(&app, "Food").await;
    let transport = category(&app, "Transport").await;

    save(&app, account, json!({ "category_id": food })).await;
    app.assert_database_empty("jobs").await;

    save(
        &app,
        account,
        json!({
            "splits": [
                { "category_id": food, "amount_minor": 3000 },
                { "category_id": transport, "amount_minor": 1999 },
            ]
        }),
    )
    .await;
    app.assert_database_empty("jobs").await;

    Ok(())
}

#[laravel::test(app = boot)]
async fn a_job_parks_until_a_model_is_configured_and_then_categorizes(
    app: Application,
) -> laravel::Result<()> {
    db::migrate().await?;

    let account = account(&app).await;
    let saved = save(&app, account, json!({})).await;
    let id = saved["id"].as_i64().expect("an id");

    app.command("queue:work --stop-when-empty")
        .await
        .assert_successful();

    app.assert_database_count("jobs", 1).await;
    app.assert_database_has("jobs", json!({ "attempts": 1 }))
        .await;
    assert_eq!(
        transaction(&app, id).await["category_id"],
        serde_json::Value::Null
    );

    // The documented configuration change is a restart with a model configured (ADR-0010).
    let dir = app
        .resolve::<AppConfig>()
        .await
        .database_path()
        .parent()
        .expect("the database directory")
        .to_owned();
    let restarted = boot_in(&dir, Models::with_classifier(FakeModel::new("Food", 0.9)));

    // A start is what applies a model (ADR-0010), and it makes the parked job available at
    // once instead of after its 15 minute poll (ADR-0007).
    restarted
        .command("queue:work --stop-when-empty")
        .await
        .assert_successful();

    let food = category(&restarted, "Food").await;
    assert_eq!(transaction(&restarted, id).await["category_id"], food);
    restarted.assert_database_empty("jobs").await;

    Ok(())
}

#[laravel::test(app = boot)]
async fn a_pending_mark_with_no_job_goes_back_to_the_review_queue(
    app: Application,
) -> laravel::Result<()> {
    db::migrate().await?;

    let account = account(&app).await;
    let saved = save(&app, account, json!({})).await;
    let id = saved["id"].as_i64().expect("an id");
    assert!(queued(&app).await.is_empty());

    // A crash between the pending mark and the dispatch leaves the mark behind with no job.
    db::query!("DELETE FROM jobs").statement().await?;

    let dir = app
        .resolve::<AppConfig>()
        .await
        .database_path()
        .parent()
        .expect("the database directory")
        .to_owned();
    let restarted = boot_in(&dir, Models::default());

    assert_eq!(queued(&restarted).await, vec![id]);

    Ok(())
}

#[laravel::test(app = boot_with_a_strict_threshold)]
async fn a_configured_threshold_gates_what_the_default_would_accept(
    app: Application,
) -> laravel::Result<()> {
    db::migrate().await?;

    let account = account(&app).await;
    let saved = save(&app, account, json!({})).await;

    app.command("queue:work --stop-when-empty")
        .await
        .assert_successful();

    // The model reports 0.9, which the default 0.7 takes and the configured 0.95 does not.
    let id = saved["id"].as_i64().expect("an id");
    assert_eq!(
        transaction(&app, id).await["category_id"],
        serde_json::Value::Null
    );

    Ok(())
}

#[laravel::test(app = boot_with_a_low_confidence_model)]
async fn a_suggestion_below_the_threshold_leaves_the_transaction_uncategorized(
    app: Application,
) -> laravel::Result<()> {
    db::migrate().await?;

    let account = account(&app).await;
    let saved = save(&app, account, json!({})).await;

    app.command("queue:work --stop-when-empty")
        .await
        .assert_successful();

    let id = saved["id"].as_i64().expect("an id");
    assert_eq!(
        transaction(&app, id).await["category_id"],
        serde_json::Value::Null
    );
    app.assert_database_empty("jobs").await;

    Ok(())
}

#[laravel::test(app = boot_with_a_model_that_names_no_category)]
async fn a_suggestion_naming_no_live_category_leaves_the_transaction_uncategorized(
    app: Application,
) -> laravel::Result<()> {
    db::migrate().await?;

    let account = account(&app).await;
    let saved = save(&app, account, json!({})).await;

    app.command("queue:work --stop-when-empty")
        .await
        .assert_successful();

    let id = saved["id"].as_i64().expect("an id");
    assert_eq!(
        transaction(&app, id).await["category_id"],
        serde_json::Value::Null
    );
    app.assert_database_empty("jobs").await;

    Ok(())
}

#[laravel::test(app = boot_with_failing_model)]
async fn a_failed_job_retries_without_holding_up_the_next_transaction(
    app: Application,
) -> laravel::Result<()> {
    db::migrate().await?;

    let account = account(&app).await;
    let first = save(&app, account, json!({})).await;
    let second = save(&app, account, json!({})).await;

    app.command("queue:work --stop-when-empty")
        .await
        .assert_successful();

    // The first job failed and was put back with its backoff; the second ran to the end.
    app.assert_database_count("jobs", 1).await;
    let first_row = transaction(&app, first["id"].as_i64().expect("an id")).await;
    let second_row = transaction(&app, second["id"].as_i64().expect("an id")).await;
    assert_eq!(first_row["category_id"], serde_json::Value::Null);
    assert!(
        second_row["category_id"].is_i64(),
        "the second job categorized its own transaction"
    );

    app.travel(1.minutes());
    app.command("queue:work --stop-when-empty")
        .await
        .assert_successful();

    let food = category(&app, "Food").await;
    assert_eq!(
        transaction(&app, first["id"].as_i64().expect("an id")).await["category_id"],
        food
    );
    app.assert_database_empty("jobs").await;

    Ok(())
}

#[laravel::test(app = boot_with_a_broken_model)]
async fn a_job_that_fails_for_good_leaves_its_transaction_in_the_review_queue(
    app: Application,
) -> laravel::Result<()> {
    db::migrate().await?;

    let account = account(&app).await;
    let saved = save(&app, account, json!({})).await;
    let id = saved["id"].as_i64().expect("an id");

    app.command("queue:work --stop-when-empty")
        .await
        .assert_successful();
    // The run failed and the job waits for its retry, so the transaction stays pending.
    app.assert_database_count("jobs", 1).await;
    assert!(queued(&app).await.is_empty());

    // Past the job's 30 day window its next run fails for good, and the person gets the row.
    app.travel(31.days());
    app.command("queue:work --stop-when-empty")
        .await
        .assert_successful();

    assert_eq!(queued(&app).await, vec![id]);
    app.assert_database_empty("jobs").await;

    Ok(())
}

#[laravel::test(app = boot_with_a_model)]
async fn a_replace_that_removes_the_category_or_changes_the_text_enqueues_the_job_again(
    app: Application,
) -> laravel::Result<()> {
    db::migrate().await?;

    let account = account(&app).await;
    let food = category(&app, "Food").await;
    let saved = save(&app, account, json!({ "category_id": food })).await;
    let id = saved["id"].as_i64().expect("an id");
    app.assert_database_empty("jobs").await;

    replace(&app, id, account, json!({})).await;
    app.assert_database_count("jobs", 1).await;

    // The same body again: the transaction already has its job, so no second one is enqueued.
    replace(&app, id, account, json!({})).await;
    app.assert_database_count("jobs", 1).await;

    // New text for the model to read, while the job waits: it needs a run of its own.
    replace(&app, id, account, json!({ "note": "CONTINENTE LISBOA" })).await;
    app.assert_database_count("jobs", 2).await;

    app.command("queue:work --stop-when-empty")
        .await
        .assert_successful();

    assert_eq!(transaction(&app, id).await["category_id"], food);
    app.assert_database_empty("jobs").await;

    Ok(())
}

#[laravel::test(app = boot_with_a_model)]
async fn a_category_a_person_sets_while_the_job_waits_is_kept(
    app: Application,
) -> laravel::Result<()> {
    db::migrate().await?;

    let account = account(&app).await;
    let leisure = category(&app, "Leisure").await;
    let saved = save(&app, account, json!({})).await;
    let id = saved["id"].as_i64().expect("an id");

    replace(&app, id, account, json!({ "category_id": leisure })).await;
    app.command("queue:work --stop-when-empty")
        .await
        .assert_successful();

    assert_eq!(transaction(&app, id).await["category_id"], leisure);
    app.assert_database_empty("jobs").await;

    Ok(())
}

#[laravel::test(app = boot_with_a_model)]
async fn a_transaction_edited_into_splits_is_not_categorized(
    app: Application,
) -> laravel::Result<()> {
    db::migrate().await?;

    let account = account(&app).await;
    let food = category(&app, "Food").await;
    let transport = category(&app, "Transport").await;
    let saved = save(&app, account, json!({})).await;
    let id = saved["id"].as_i64().expect("an id");

    replace(
        &app,
        id,
        account,
        json!({
            "splits": [
                { "category_id": food, "amount_minor": 3000 },
                { "category_id": transport, "amount_minor": 1999 },
            ]
        }),
    )
    .await;

    app.command("queue:work --stop-when-empty")
        .await
        .assert_successful();

    let row = transaction(&app, id).await;
    assert_eq!(row["category_id"], serde_json::Value::Null);
    assert_eq!(row["splits"].as_array().expect("the split lines").len(), 2);
    app.assert_database_empty("jobs").await;

    Ok(())
}

#[laravel::test(app = boot_with_a_model)]
async fn a_replace_that_keeps_the_splits_enqueues_no_job(app: Application) -> laravel::Result<()> {
    db::migrate().await?;

    let account = account(&app).await;
    let food = category(&app, "Food").await;
    let transport = category(&app, "Transport").await;
    let splits = json!({
        "splits": [
            { "category_id": food, "amount_minor": 3000 },
            { "category_id": transport, "amount_minor": 1999 },
        ]
    });
    let saved = save(&app, account, splits.clone()).await;
    let id = saved["id"].as_i64().expect("an id");
    app.assert_database_empty("jobs").await;

    replace(&app, id, account, splits).await;

    app.assert_database_empty("jobs").await;
    let row = transaction(&app, id).await;
    assert_eq!(row["category_id"], serde_json::Value::Null);
    assert_eq!(row["splits"].as_array().expect("the split lines").len(), 2);

    Ok(())
}

#[laravel::test(app = boot_with_a_model_that_suggests_leisure)]
async fn a_replace_that_removes_the_splits_enqueues_the_job(
    app: Application,
) -> laravel::Result<()> {
    db::migrate().await?;

    let account = account(&app).await;
    let food = category(&app, "Food").await;
    let transport = category(&app, "Transport").await;

    // The split lines name their own categories, so the saved transaction needs no job.
    let saved = save(
        &app,
        account,
        json!({
            "splits": [
                { "category_id": food, "amount_minor": 3000 },
                { "category_id": transport, "amount_minor": 1999 },
            ]
        }),
    )
    .await;
    let id = saved["id"].as_i64().expect("an id");
    app.assert_database_empty("jobs").await;

    // Without the splits and without a category, nothing names a category any more.
    replace(&app, id, account, json!({})).await;
    app.assert_database_count("jobs", 1).await;

    app.command("queue:work --stop-when-empty")
        .await
        .assert_successful();

    // The model answers Leisure, so the category does not come from the dropped splits.
    let leisure = category(&app, "Leisure").await;
    assert_eq!(transaction(&app, id).await["category_id"], leisure);
    app.assert_database_empty("jobs").await;

    Ok(())
}

#[laravel::test(app = boot_with_a_low_confidence_model)]
async fn a_transaction_the_model_could_not_place_waits_in_the_review_queue(
    app: Application,
) -> laravel::Result<()> {
    db::migrate().await?;

    let account = account(&app).await;
    let saved = save(&app, account, json!({})).await;
    let id = saved["id"].as_i64().expect("an id");

    // Its job is still queued, so the transaction is pending rather than the user's to triage.
    assert!(queued(&app).await.is_empty());

    app.command("queue:work --stop-when-empty")
        .await
        .assert_successful();

    // The model answered below the threshold: the transaction is the user's to triage now.
    assert_eq!(queued(&app).await, vec![id]);

    let leisure = category(&app, "Leisure").await;
    replace(&app, id, account, json!({ "category_id": leisure })).await;
    assert!(queued(&app).await.is_empty());

    Ok(())
}

#[laravel::test(app = boot)]
async fn a_transaction_whose_job_parks_is_not_in_the_review_queue(
    app: Application,
) -> laravel::Result<()> {
    db::migrate().await?;

    let account = account(&app).await;
    save(&app, account, json!({})).await;

    app.command("queue:work --stop-when-empty")
        .await
        .assert_successful();

    // No model answered, so the job parks and the transaction waits instead of surfacing.
    app.assert_database_count("jobs", 1).await;
    assert!(queued(&app).await.is_empty());

    Ok(())
}

#[laravel::test(app = boot_with_a_model)]
async fn a_categorized_transaction_never_reaches_the_review_queue(
    app: Application,
) -> laravel::Result<()> {
    db::migrate().await?;

    let account = account(&app).await;
    let food = category(&app, "Food").await;

    save(&app, account, json!({ "category_id": food })).await;
    app.command("queue:work --stop-when-empty")
        .await
        .assert_successful();

    assert!(queued(&app).await.is_empty());

    Ok(())
}

#[laravel::test(app = boot_with_a_model_that_suggests_leisure)]
async fn a_confirmation_and_a_correction_each_teach_the_merchant_rule(
    app: Application,
) -> laravel::Result<()> {
    db::migrate().await?;

    let account = account(&app).await;
    let food = category(&app, "Food").await;
    let leisure = category(&app, "Leisure").await;
    let starbucks = merchant(&app, "Starbucks").await;

    let saved = save(&app, account, json!({ "merchant_id": starbucks })).await;
    let id = saved["id"].as_i64().expect("an id");
    app.command("queue:work --stop-when-empty")
        .await
        .assert_successful();
    assert_eq!(transaction(&app, id).await["category_id"], leisure);

    // The person keeps the model's answer, so the merchant learns it.
    replace(
        &app,
        id,
        account,
        json!({ "merchant_id": starbucks, "category_id": leisure }),
    )
    .await;
    assert_eq!(rule(&app, starbucks).await, leisure);

    // The person disagrees, and the latest answer wins; the rule stays one row.
    replace(
        &app,
        id,
        account,
        json!({ "merchant_id": starbucks, "category_id": food }),
    )
    .await;
    assert_eq!(rule(&app, starbucks).await, food);
    app.assert_database_count("merchant_rule", 1).await;

    // A later transaction of the same merchant takes the taught category.
    let later = save(&app, account, json!({ "merchant_id": starbucks })).await;
    let later = later["id"].as_i64().expect("an id");
    app.command("queue:work --stop-when-empty")
        .await
        .assert_successful();
    assert_eq!(transaction(&app, later).await["category_id"], food);

    Ok(())
}

#[laravel::test(app = boot_with_a_broken_model)]
async fn a_taught_rule_categorizes_without_asking_the_model(
    app: Application,
) -> laravel::Result<()> {
    db::migrate().await?;

    let account = account(&app).await;
    let food = category(&app, "Food").await;
    let starbucks = merchant(&app, "Starbucks").await;
    app.put(format!("/api/merchants/{starbucks}/rule"))
        .json(json!({ "category_id": food }))
        .await
        .assert_ok();

    // A model that cannot answer would fail the job, so a categorized row proves none was asked.
    let saved = save(&app, account, json!({ "merchant_id": starbucks })).await;
    app.command("queue:work --stop-when-empty")
        .await
        .assert_successful();

    let id = saved["id"].as_i64().expect("an id");
    assert_eq!(transaction(&app, id).await["category_id"], food);
    app.assert_database_empty("jobs").await;

    Ok(())
}

#[laravel::test(app = boot_with_a_model_that_suggests_leisure)]
async fn an_unrelated_edit_leaves_a_newer_rule_alone(app: Application) -> laravel::Result<()> {
    db::migrate().await?;

    let account = account(&app).await;
    let food = category(&app, "Food").await;
    let leisure = category(&app, "Leisure").await;
    let starbucks = merchant(&app, "Starbucks").await;

    let first = save(&app, account, json!({ "merchant_id": starbucks })).await;
    let first = first["id"].as_i64().expect("an id");
    app.command("queue:work --stop-when-empty")
        .await
        .assert_successful();
    replace(
        &app,
        first,
        account,
        json!({ "merchant_id": starbucks, "category_id": leisure }),
    )
    .await;
    assert_eq!(rule(&app, starbucks).await, leisure);

    let second = save(&app, account, json!({ "merchant_id": starbucks })).await;
    let second = second["id"].as_i64().expect("an id");
    app.command("queue:work --stop-when-empty")
        .await
        .assert_successful();
    replace(
        &app,
        second,
        account,
        json!({ "merchant_id": starbucks, "category_id": food }),
    )
    .await;
    assert_eq!(rule(&app, starbucks).await, food);

    // The older row keeps the category it was given when the rule still said Leisure; editing
    // its note must not drag the rule back.
    replace(
        &app,
        first,
        account,
        json!({
            "merchant_id": starbucks,
            "category_id": leisure,
            "note": "STARBUCKS #00123",
        }),
    )
    .await;

    assert_eq!(rule(&app, starbucks).await, food);

    Ok(())
}

#[laravel::test(app = boot_with_a_model_that_suggests_leisure)]
async fn a_taught_merchant_rule_runs_before_the_model(app: Application) -> laravel::Result<()> {
    db::migrate().await?;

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
    app.put(format!("/api/merchants/{merchant}/rule"))
        .json(json!({ "category_id": food }))
        .await
        .assert_ok();

    // The model would answer Leisure, so a Food category comes from the rule alone.
    let saved = save(&app, account, json!({ "merchant_id": merchant })).await;

    app.command("queue:work --stop-when-empty")
        .await
        .assert_successful();

    let id = saved["id"].as_i64().expect("an id");
    assert_eq!(transaction(&app, id).await["category_id"], food);
    app.assert_database_empty("jobs").await;

    Ok(())
}
