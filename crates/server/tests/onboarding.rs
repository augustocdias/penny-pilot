//! End-to-end onboarding: the guided first run through the booted application, a real
//! temporary SQLite file, a saved `config.toml` and the fake model adapter (ADR-0010,
//! ADR-0014).

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Arc;

use laravel::Application;
use laravel::testing::prelude::*;
use penny_pilot_adapters::model::{Models, Provider};
use penny_pilot_core::ports::SecretStore;
use penny_pilot_server::bootstrap::{AppConfig, configure_with};
use penny_pilot_test_support::{FakeModel, FakeSecretStore};

/// A provider that needs no key, so a walk reaches the backup step without one.
const CONFIG: &str = r#"
[app]
bind = "127.0.0.1:8787"
database_path = "DATABASE_PATH"

[model]
provider = "none"

[queue]
concurrency = 3
"#;

/// Only the classifier names a model; the reasoning role stays off (ADR-0006).
const ONE_ROLE: &str = r#"
[app]
bind = "127.0.0.1:8787"
database_path = "DATABASE_PATH"

[model]
provider = "ollama"
classifier_model = "llama3.2"

[queue]
concurrency = 3
"#;

/// An endpoint the owner set before naming a provider; the first provider submitted keeps it.
const OWNER_ENDPOINT: &str = r#"
[app]
bind = "127.0.0.1:8787"
database_path = "DATABASE_PATH"

[model]
endpoint = "http://gpu-box:11434"
classifier_model = "llama3.2"

[queue]
concurrency = 3
"#;

/// `[app]` written as an inline table, which the loader accepts like a section.
const INLINE: &str = r#"
app = { bind = "127.0.0.1:8787", database_path = "DATABASE_PATH" }

[model]
provider = "none"

[queue]
concurrency = 3
"#;

fn boot() -> Application {
    boot_from(CONFIG, false)
}

fn boot_inline() -> Application {
    boot_from(INLINE, false)
}

fn boot_managed() -> Application {
    boot_from(CONFIG, true)
}

fn boot_one_role() -> Application {
    boot_from(ONE_ROLE, false)
}

fn boot_owner_endpoint() -> Application {
    boot_from(OWNER_ENDPOINT, false)
}

/// A first start with no `config.toml` at all: the defaults, a temp file the wizard may write,
/// and no process environment set (`set_var` is unsafe in edition 2024).
fn boot_defaults() -> Application {
    // Leaked on purpose: the application and its SQLite file outlive this call.
    let dir = tempfile::tempdir().expect("a temp dir").keep();
    let mut config = AppConfig::load(None)
        .expect("the defaults load")
        .with_target(dir.join("config.toml"));
    config.app.database_path = Some(dir.join("penny-pilot.sqlite"));
    let secrets: Arc<dyn SecretStore> = FakeSecretStore::with("unused_api_key", "unused");

    configure_with(config, Models::default(), secrets, &dir)
        .expect("the application builds")
        .for_testing(&dir)
        .refresh_database()
        .create()
}

fn boot_from(template: &str, managed: bool) -> Application {
    // Leaked on purpose: the application and its SQLite file outlive this call.
    let dir = tempfile::tempdir().expect("a temp dir").keep();
    let config_path = dir.join("config.toml");
    let toml = template.replace(
        "DATABASE_PATH",
        &dir.join("penny-pilot.sqlite").display().to_string(),
    );

    if managed {
        // What home-manager's `home.file` leaves behind: a read-only file in the store and a
        // symlink to it, so the app never owns the file it reads.
        let store = dir.join("store");
        std::fs::create_dir_all(&store).expect("the store directory");
        let source = store.join("config.toml");
        std::fs::write(&source, toml).expect("the store file");
        let mut permissions = std::fs::metadata(&source)
            .expect("the store file")
            .permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&source, permissions).expect("a read-only store file");
        std::os::unix::fs::symlink(&source, &config_path).expect("the config symlink");
    } else {
        std::fs::write(&config_path, toml).expect("the config file");
    }

    let config = AppConfig::load(Some(&config_path)).expect("the configuration loads");
    let secrets: Arc<dyn SecretStore> = FakeSecretStore::with("unused_api_key", "unused");

    configure_with(
        config,
        Models::with_classifier(FakeModel::new("Groceries", 0.9)),
        secrets,
        &dir,
    )
    .expect("the application builds")
    .for_testing(&dir)
    .refresh_database()
    .create()
}

/// The first run as the API answers it.
async fn first_run(app: &Application) -> serde_json::Value {
    let response = app.get("/api/onboarding").await;
    response.assert_ok();

    response.json()
}

fn steps(run: &serde_json::Value, field: &str) -> Vec<String> {
    run["steps"]
        .as_array()
        .expect("the four steps")
        .iter()
        .map(|step| step[field].as_str().expect("a step field").to_owned())
        .collect()
}

/// The configuration file this application reads, and the directory it sits in.
async fn config(app: &Application) -> PathBuf {
    app.resolve::<AppConfig>()
        .await
        .file()
        .expect("the booted config file")
        .to_owned()
}

#[laravel::test(app = boot)]
async fn the_first_run_walks_accounts_then_provider_then_backup(app: Application) {
    let start = first_run(&app).await;
    assert_eq!(
        steps(&start, "step"),
        ["accounts", "provider", "backup", "optional"]
    );
    assert_eq!(
        steps(&start, "status"),
        ["current", "pending", "pending", "optional"]
    );
    assert_eq!(start["complete"], false);
    assert_eq!(start["restart_required"], false);

    app.post("/api/accounts")
        .json(json!({ "name": "Everyday", "type": "checking", "currency": "EUR" }))
        .await
        .assert_created();

    let after_accounts = first_run(&app).await;
    assert_eq!(
        steps(&after_accounts, "status"),
        ["done", "current", "pending", "optional"]
    );

    app.post("/api/onboarding/provider")
        .json(json!({
            "provider": "ollama",
            "endpoint": "http://127.0.0.1:9",
            "classifier_model": "llama3.2",
            "reasoning_model": "qwen3"
        }))
        .await
        .assert_ok()
        .assert_json(json!({
            "complete": false,
            "restart_required": true,
            "steps": [
                { "step": "accounts", "status": "done" },
                { "step": "provider", "status": "done" },
                { "step": "backup", "status": "current" },
                { "step": "optional", "status": "optional" }
            ]
        }));

    let backups = config(&app)
        .await
        .parent()
        .expect("a temp dir")
        .join("backups");
    app.post("/api/onboarding/backup")
        .json(json!({ "backup_dir": backups.display().to_string() }))
        .await
        .assert_ok()
        .assert_json(json!({
            "complete": true,
            "restart_required": true,
            "steps": [
                { "step": "accounts", "status": "done" },
                { "step": "provider", "status": "done" },
                { "step": "backup", "status": "done" },
                { "step": "optional", "status": "optional" }
            ]
        }));

    // What the next start reads, and the directory the backup command will write into.
    let saved = AppConfig::load(Some(&config(&app).await)).expect("the configuration loads");
    assert_eq!(saved.model.provider, Provider::Ollama);
    assert_eq!(saved.model.endpoint.as_deref(), Some("http://127.0.0.1:9"));
    assert_eq!(saved.model.classifier_model.as_deref(), Some("llama3.2"));
    assert_eq!(saved.model.reasoning_model.as_deref(), Some("qwen3"));
    assert_eq!(saved.app.backup_dir.as_deref(), Some(backups.as_path()));
    assert_eq!(saved.queue.concurrency, 3, "the other sections survive");
    assert!(backups.is_dir());

    let models = Models::from_settings(&saved.model_settings(), None);
    assert_eq!(models.classifier().name(), "ollama");
    assert_eq!(models.reasoning().name(), "ollama");
}

#[laravel::test(app = boot)]
async fn a_provider_key_goes_to_the_keychain_and_never_to_the_file(app: Application) {
    let response = app
        .post("/api/onboarding/provider")
        .json(json!({
            "provider": "openai",
            "classifier_model": "fast",
            "reasoning_model": "deep",
            "api_key": "sk-live-test"
        }))
        .await;
    response.assert_ok();
    assert!(!response.text().contains("sk-live-test"));

    let secrets = app.resolve::<Arc<dyn SecretStore>>().await;
    let key = secrets
        .get("openai_api_key")
        .expect("the store answers")
        .expect("the key is stored");
    assert_eq!(key.expose(), "sk-live-test");

    let file = std::fs::read_to_string(config(&app).await).expect("the config file");
    assert!(!file.contains("sk-live-test"));
    assert!(file.contains(r#"provider = "openai""#));
}

#[laravel::test(app = boot)]
async fn a_provider_that_needs_a_key_is_refused_without_one(app: Application) {
    let before = std::fs::read_to_string(config(&app).await).expect("the config file");

    app.post("/api/onboarding/provider")
        .json(json!({
            "provider": "anthropic",
            "classifier_model": "fast",
            "reasoning_model": "deep"
        }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["api_key"]);

    assert_eq!(
        std::fs::read_to_string(config(&app).await).expect("the config file"),
        before,
        "a refused provider leaves the configuration alone"
    );
}

#[laravel::test(app = boot)]
async fn a_stored_key_is_reused_when_the_models_change(app: Application) {
    app.post("/api/onboarding/provider")
        .json(json!({
            "provider": "openai",
            "endpoint": "https://gateway.internal/v1",
            "classifier_model": "fast",
            "reasoning_model": "deep",
            "api_key": "sk-live-test"
        }))
        .await
        .assert_ok();

    app.post("/api/onboarding/provider")
        .json(json!({
            "provider": "openai",
            "classifier_model": "faster",
            "reasoning_model": "deeper"
        }))
        .await
        .assert_ok();

    let saved = AppConfig::load(Some(&config(&app).await)).expect("the configuration loads");
    assert_eq!(saved.model.classifier_model.as_deref(), Some("faster"));
    assert_eq!(saved.model.reasoning_model.as_deref(), Some("deeper"));
    assert_eq!(
        saved.model.endpoint.as_deref(),
        Some("https://gateway.internal/v1"),
        "a body without an endpoint keeps the saved one instead of moving the key to the vendor"
    );
}

#[laravel::test(app = boot)]
async fn an_unknown_or_unconfigured_provider_is_refused(app: Application) {
    for provider in ["savings", "none", "  "] {
        app.post("/api/onboarding/provider")
            .json(json!({
                "provider": provider,
                "classifier_model": "fast",
                "reasoning_model": "deep"
            }))
            .await
            .assert_unprocessable()
            .assert_invalid(&["provider"]);
    }
}

#[laravel::test(app = boot)]
async fn both_roles_need_a_model_name(app: Application) {
    app.post("/api/onboarding/provider")
        .json(json!({
            "provider": "ollama",
            "classifier_model": "  ",
            "reasoning_model": "qwen3"
        }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["classifier_model"]);

    app.post("/api/onboarding/provider")
        .json(json!({
            "provider": "ollama",
            "classifier_model": "llama3.2",
            "reasoning_model": ""
        }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["reasoning_model"]);
}

#[laravel::test(app = boot)]
async fn a_backup_location_must_be_an_absolute_path(app: Application) {
    for dir in ["backups", "  "] {
        app.post("/api/onboarding/backup")
            .json(json!({ "backup_dir": dir }))
            .await
            .assert_unprocessable()
            .assert_invalid(&["backup_dir"]);
    }
}

/// A role without a model stays off (ADR-0006), so one named role is a provider the first run
/// can finish with; otherwise a boot-valid configuration could never leave the step.
#[laravel::test(app = boot_one_role)]
async fn one_named_role_is_enough_for_the_provider_step(app: Application) {
    let start = first_run(&app).await;

    assert_eq!(
        steps(&start, "status"),
        ["current", "done", "pending", "optional"]
    );
}

/// home-manager owns `config.toml` as a read-only symlink into the store, so a step write is an
/// owner action, not a server fault: 409 with the path, and the link stays put.
#[laravel::test(app = boot_managed)]
async fn a_config_owned_by_the_machine_refuses_the_write(app: Application) {
    let path = config(&app).await;
    let target = std::fs::read_link(&path).expect("a symlinked config");
    let before = std::fs::read_to_string(&path).expect("the store file");

    app.post("/api/onboarding/backup")
        .json(json!({ "backup_dir": path.parent().expect("a temp dir").join("backups").display().to_string() }))
        .await
        .assert_status(409);

    assert_eq!(
        std::fs::read_link(&path).expect("still a symlink"),
        target,
        "the link home-manager owns is left in place"
    );
    assert_eq!(
        std::fs::read_to_string(&path).expect("the store file"),
        before,
        "the store file is untouched"
    );
    assert_eq!(
        first_run(&app).await["steps"][2]["status"],
        "pending",
        "the step stays unfinished"
    );
}

/// A configuration the app boots from may write `[app]` as an inline table; the step still saves.
#[laravel::test(app = boot_inline)]
async fn an_inline_section_takes_the_backup_step(app: Application) {
    let backups = config(&app)
        .await
        .parent()
        .expect("a temp dir")
        .join("backups");

    app.post("/api/onboarding/backup")
        .json(json!({ "backup_dir": backups.display().to_string() }))
        .await
        .assert_ok();

    let saved = AppConfig::load(Some(&config(&app).await)).expect("the configuration loads");
    assert_eq!(saved.app.backup_dir.as_deref(), Some(backups.as_path()));
    assert_eq!(
        saved.queue.concurrency, 3,
        "the inline table keeps its own keys"
    );
}

/// The process booted from this file, so a step must not rebuild it from one section after the
/// owner removed it: that would drop bind, database_path and every other setting.
#[laravel::test(app = boot)]
async fn a_config_removed_while_running_is_not_rebuilt(app: Application) {
    let path = config(&app).await;
    std::fs::remove_file(&path).expect("the config file goes");

    app.post("/api/onboarding/backup")
        .json(json!({ "backup_dir": path.parent().expect("a temp dir").join("backups").display().to_string() }))
        .await
        .assert_status(500);

    assert!(!path.exists(), "the step leaves the missing file missing");
}

/// A 0600 configuration stays 0600: the staged copy must not widen it to the umask default.
#[laravel::test(app = boot)]
async fn a_step_write_keeps_the_file_mode(app: Application) {
    let path = config(&app).await;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
        .expect("a 0600 configuration");

    app.post("/api/onboarding/backup")
        .json(json!({ "backup_dir": path.parent().expect("a temp dir").join("backups").display().to_string() }))
        .await
        .assert_ok();

    let mode = std::fs::metadata(&path)
        .expect("the config file")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600);
}

/// A new provider must not inherit the previous one's endpoint: the new vendor's key would go to
/// the old address.
#[laravel::test(app = boot)]
async fn switching_provider_drops_the_previous_endpoint(app: Application) {
    app.post("/api/onboarding/provider")
        .json(json!({
            "provider": "ollama",
            "endpoint": "http://127.0.0.1:11434",
            "classifier_model": "llama3.2",
            "reasoning_model": "qwen3"
        }))
        .await
        .assert_ok();

    app.post("/api/onboarding/provider")
        .json(json!({
            "provider": "openai",
            "classifier_model": "fast",
            "reasoning_model": "deep",
            "api_key": "sk-live-test"
        }))
        .await
        .assert_ok();

    let saved = AppConfig::load(Some(&config(&app).await)).expect("the configuration loads");
    assert_eq!(saved.model.provider, Provider::Openai);
    assert_eq!(
        saved.model.endpoint, None,
        "the new provider's key must not go to the old provider's address"
    );
}

/// The endpoint the owner set belongs to no provider yet, so the first provider submitted keeps
/// it instead of quietly discarding the owner's address.
#[laravel::test(app = boot_owner_endpoint)]
async fn the_first_provider_keeps_the_endpoint_the_owner_set(app: Application) {
    app.post("/api/onboarding/provider")
        .json(json!({
            "provider": "ollama",
            "classifier_model": "llama3.2",
            "reasoning_model": "qwen3"
        }))
        .await
        .assert_ok();

    let saved = AppConfig::load(Some(&config(&app).await)).expect("the configuration loads");
    assert_eq!(saved.model.provider, Provider::Ollama);
    assert_eq!(
        saved.model.endpoint.as_deref(),
        Some("http://gpu-box:11434")
    );
}

/// A first start with no `config.toml` writes one, and the running process answers that it
/// still holds the defaults until it restarts.
#[laravel::test(app = boot_defaults)]
async fn a_first_save_with_no_config_file_asks_for_a_restart(app: Application) {
    let start = first_run(&app).await;
    assert_eq!(
        steps(&start, "status"),
        ["current", "pending", "pending", "optional"]
    );
    assert_eq!(start["restart_required"], false);

    let target = app.resolve::<AppConfig>().await.target_file();
    let backups = target.parent().expect("a temp dir").join("backups");

    app.post("/api/accounts")
        .json(json!({ "name": "Everyday", "type": "checking", "currency": "EUR" }))
        .await
        .assert_created();

    app.post("/api/onboarding/provider")
        .json(json!({
            "provider": "ollama",
            "endpoint": "http://127.0.0.1:9",
            "classifier_model": "llama3.2",
            "reasoning_model": "qwen3"
        }))
        .await
        .assert_ok()
        .assert_json(json!({
            "complete": false,
            "restart_required": true,
            "steps": [
                { "step": "accounts", "status": "done" },
                { "step": "provider", "status": "done" },
                { "step": "backup", "status": "current" },
                { "step": "optional", "status": "optional" }
            ]
        }));

    app.post("/api/onboarding/backup")
        .json(json!({ "backup_dir": backups.display().to_string() }))
        .await
        .assert_ok()
        .assert_json(json!({
            "complete": true,
            "restart_required": true,
            "steps": [
                { "step": "accounts", "status": "done" },
                { "step": "provider", "status": "done" },
                { "step": "backup", "status": "done" },
                { "step": "optional", "status": "optional" }
            ]
        }));

    // The file this process did not boot from now holds the wizard's answers.
    let saved = AppConfig::load(Some(&target)).expect("the configuration loads");
    assert_eq!(saved.model.provider, Provider::Ollama);
    assert_eq!(saved.app.backup_dir.as_deref(), Some(backups.as_path()));
}
