//! End-to-end tests: the whole application boots in-process on a temp SQLite file with
//! test doubles for the keychain and the model provider (ADR-0014).

use std::sync::Arc;

use laravel::Application;
use laravel::config::logging::Destination;
use laravel::db;
use laravel::testing::prelude::*;
use penny_pilot_adapters::model::{Models, Provider};
use penny_pilot_core::ports::SecretStore;
use penny_pilot_server::bootstrap::{AppConfig, configure_with};
use penny_pilot_test_support::{FakeModel, FakeSecretStore};

const CONFIG: &str = r#"
[app]
bind = "127.0.0.1:8787"
log_level = "info"
database_path = "DATABASE_PATH"

[model]
provider = "openai"
endpoint = "http://127.0.0.1:9"
classifier_model = "fast"
reasoning_model = "deep"
confidence_threshold = 0.55

[queue]
concurrency = 2

[webhook]
max_attempts = 4
"#;

fn boot() -> Application {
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
    let secrets: Arc<dyn SecretStore> = FakeSecretStore::with("openai_api_key", "sk-test");

    configure_with(config, models, secrets, &dir)
        .expect("the application builds")
        .for_testing(&dir)
        .create()
}

#[laravel::test(app = boot)]
async fn health_returns_ok(app: Application) {
    app.get("/health").await.assert_ok();
}

#[laravel::test(app = boot)]
async fn discovery_reports_the_auth_mode_without_identity(app: Application) {
    app.get("/api/discovery")
        .await
        .assert_ok()
        .assert_json(json!({ "auth_mode": "none" }));
}

#[laravel::test(app = boot)]
async fn config_toml_values_are_loaded_at_startup(app: Application) {
    let config = app.resolve::<AppConfig>().await;

    assert_eq!(config.app.bind, "127.0.0.1:8787");
    assert_eq!(config.app.log_level, "info");
    assert_eq!(config.model.provider, Provider::Openai);
    assert_eq!(config.model.classifier_model.as_deref(), Some("fast"));
    assert_eq!(config.model.reasoning_model.as_deref(), Some("deep"));
    assert_eq!(config.model.confidence_threshold, 0.55);
    assert_eq!(config.queue.concurrency, 2);
    assert_eq!(config.webhook.max_attempts, 4);

    let channels = &app.config().logging.channels;
    assert!(
        channels
            .iter()
            .any(|channel| channel.destination == Destination::Daily),
        "logs rotate to a daily file"
    );
}

#[laravel::test(app = boot)]
async fn sqlite_opens_with_wal_a_five_second_timeout_and_full_sync(
    _app: Application,
) -> laravel::Result<()> {
    let journal = db::query!("PRAGMA journal_mode")
        .scalar::<String>()
        .await?
        .expect("journal_mode is set");
    assert_eq!(journal.to_lowercase(), "wal");

    let busy_timeout = db::query!("PRAGMA busy_timeout")
        .scalar::<i64>()
        .await?
        .expect("busy_timeout is set");
    assert_eq!(busy_timeout, 5000);

    let synchronous = db::query!("PRAGMA synchronous")
        .scalar::<i64>()
        .await?
        .expect("synchronous is set");
    assert_eq!(synchronous, 2, "2 is FULL");

    Ok(())
}

#[laravel::test(app = boot)]
async fn a_keychain_secret_never_renders_its_value(app: Application) {
    let secrets = app.resolve::<Arc<dyn SecretStore>>().await;
    let secret = secrets
        .get("openai_api_key")
        .expect("the store answers")
        .expect("the key is stored");

    assert!(!format!("{secret:?}").contains("sk-test"));
    assert!(!format!("{:?}", app.resolve::<AppConfig>().await).contains("sk-test"));
}

#[laravel::test(app = boot_with_fake_model)]
async fn the_fake_model_adapter_answers_through_the_port(app: Application) -> laravel::Result<()> {
    let models = app.resolve::<Models>().await;
    let suggestion = models
        .classifier()
        .classify("Continente", &["Groceries".to_owned()])
        .await?;

    assert_eq!(suggestion.category, "Groceries");
    assert_eq!(suggestion.confidence, 0.9);

    Ok(())
}

fn boot_with_fake_model() -> Application {
    boot_with(Models::with_classifier(FakeModel::new("Groceries", 0.9)))
}

#[laravel::test(app = boot_with_fake_reasoner)]
async fn the_fake_model_answers_the_reasoning_role(app: Application) -> laravel::Result<()> {
    let models = app.resolve::<Models>().await;

    assert_eq!(
        models.reasoning().answer("How much did I spend?").await?,
        "You spent 10.00 EUR."
    );

    Ok(())
}

fn boot_with_fake_reasoner() -> Application {
    boot_with(Models::with_reasoning(
        FakeModel::new("Groceries", 0.9).answering("You spent 10.00 EUR."),
    ))
}

#[test]
fn the_configured_models_become_both_roles() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let config_path = dir.path().join("config.toml");
    let database = dir.path().join("penny-pilot.sqlite");
    let toml = CONFIG.replace("DATABASE_PATH", &database.display().to_string());
    std::fs::write(&config_path, toml).expect("the config file");
    let config = AppConfig::load(Some(&config_path)).expect("the configuration loads");
    let secrets = FakeSecretStore::with("openai_api_key", "sk-test");
    let key = secrets.get("openai_api_key").expect("the store answers");

    let models = Models::from_settings(&config.model_settings(), key.as_ref());

    assert_eq!(models.classifier().name(), "openai");
    assert_eq!(models.reasoning().name(), "openai");
}

#[test]
fn a_configured_provider_needs_its_key_in_the_keychain() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let config_path = dir.path().join("config.toml");
    let database = dir.path().join("penny-pilot.sqlite");
    let toml = CONFIG
        .replace("DATABASE_PATH", &database.display().to_string())
        .replace(r#"provider = "openai""#, r#"provider = "anthropic""#);
    std::fs::write(&config_path, toml).expect("the config file");
    let config = AppConfig::load(Some(&config_path)).expect("the configuration loads");
    let secrets: Arc<dyn SecretStore> = FakeSecretStore::with("openai_api_key", "sk-test");

    let error = configure_with(config, Models::default(), secrets, dir.path())
        .expect_err("the anthropic key is missing");

    assert!(error.to_string().contains("anthropic_api_key"), "{error}");
}

#[test]
fn config_toml_refuses_a_secret() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let path = dir.path().join("config.toml");
    std::fs::write(&path, "[model]\napi_key = \"sk-live\"\n").expect("the config file");

    let error = AppConfig::load(Some(&path)).expect_err("a secret cannot live in the file");

    assert!(error.to_string().contains("api_key"), "{error}");
}

#[test]
fn the_queue_concurrency_ceiling_is_four() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let path = dir.path().join("config.toml");
    std::fs::write(&path, "[queue]\nconcurrency = 5\n").expect("the config file");

    let error = AppConfig::load(Some(&path)).expect_err("five workers are over the ceiling");

    assert!(error.to_string().contains("between 1 and 4"), "{error}");
}

#[test]
fn a_file_written_after_a_start_without_one_needs_a_restart() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let path = dir.path().join("config.toml");
    let config = AppConfig::load(None)
        .expect("the defaults load")
        .with_target(path.clone());

    assert!(
        !config.restart_required(),
        "no file yet, so nothing the process booted with has changed"
    );

    std::fs::write(&path, "[model]\nprovider = \"ollama\"\n").expect("the config file");

    assert!(
        config.restart_required(),
        "the running process still answers with `provider = none`"
    );
}

#[test]
fn a_restart_is_needed_once_the_booted_file_changes_or_goes() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let path = dir.path().join("config.toml");
    std::fs::write(&path, "[queue]\nconcurrency = 2\n").expect("the config file");
    let config = AppConfig::load(Some(&path)).expect("the configuration loads");

    assert!(!config.restart_required(), "the file is as it booted");

    std::fs::write(&path, "[queue]\nconcurrency = 3\n").expect("the config file");
    assert!(config.restart_required(), "the file holds a new value");

    std::fs::remove_file(&path).expect("the config file goes");
    assert!(config.restart_required(), "a file that is gone is a change");
}

#[test]
fn a_backup_retention_of_zero_is_refused() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let path = dir.path().join("config.toml");
    std::fs::write(&path, "[app]\nbackup_retention_days = 0\n").expect("the config file");

    let error = AppConfig::load(Some(&path)).expect_err("zero would prune the new snapshot");

    assert!(
        error.to_string().contains("backup_retention_days"),
        "{error}"
    );
}

#[test]
fn the_systemone_schema_needs_the_ollama_provider() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let path = dir.path().join("config.toml");

    std::fs::write(
        &path,
        "[model]\nprovider = \"openai\"\nclassifier_schema = \"systemone\"\n",
    )
    .expect("the config file");
    let error = AppConfig::load(Some(&path)).expect_err("openai serves no /v1/systemone");
    assert!(error.to_string().contains("classifier_schema"), "{error}");

    std::fs::write(
        &path,
        "[model]\nprovider = \"ollama\"\nclassifier_schema = \"systemone\"\n",
    )
    .expect("the config file");
    AppConfig::load(Some(&path)).expect("ollama serves System One");
}

fn boot_unmigrated() -> Application {
    let dir = tempfile::tempdir().expect("a temp dir").keep();
    let database = dir.join("penny-pilot.sqlite");
    let config_path = dir.join("config.toml");
    let toml = format!("[app]\ndatabase_path = \"{}\"\n", database.display());
    std::fs::write(&config_path, toml).expect("the config file");

    let config = AppConfig::load(Some(&config_path))
        .expect("the configuration loads")
        .with_migrate_on_boot();

    configure_with(
        config,
        Models::default(),
        Arc::new(FakeSecretStore::default()),
        &dir,
    )
    .expect("the application builds")
    .for_testing(&dir)
    .create()
}

#[laravel::test(app = boot_unmigrated)]
async fn a_serving_boot_migrates_a_new_database(app: Application) {
    app.get("/api/accounts").await.assert_ok();
}
