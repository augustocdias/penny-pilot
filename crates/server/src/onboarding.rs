//! The guided first run (spec #25): accounts → model provider → backup location → optional
//! budgets and scheduled transactions. Step 1 is the accounts API. Steps 2 and 3 write the
//! app configuration the next start reads (ADR-0010), so a status always describes the saved
//! file and `restart_required` says the running process still holds its boot-time values.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use laravel::container::Inject;
use laravel::prelude::*;
use laravel::validation::InvalidInput;
use penny_pilot_adapters::model::Provider;
use penny_pilot_core::Secret;
use penny_pilot_core::onboarding;
use penny_pilot_core::ports::SecretStore;
use toml_edit::{DocumentMut, Item, Table, value};

use crate::accounts;
use crate::bootstrap::AppConfig;
use crate::error::ApiError;

/// Serializes the read-modify-write of `config.toml`. Two steps that land together must not
/// publish each other's bytes.
static WRITE: Mutex<()> = Mutex::new(());

/// What the first run answers: the four steps, whether it is over, and whether the running
/// process still needs the restart that reads the written configuration.
#[derive(Debug, serde::Serialize)]
pub struct FirstRun {
    pub complete: bool,
    pub restart_required: bool,
    pub steps: Vec<onboarding::StepStatus>,
}

/// The provider step's body (ADR-0003, ADR-0006).
#[laravel::input]
pub struct ProviderInput {
    pub provider: String,
    pub endpoint: Option<String>,
    pub classifier_model: String,
    pub reasoning_model: String,
    /// The provider's API key, for the OS keychain. An entry already there is reused.
    pub api_key: Option<String>,
}

/// The backup step's body (ADR-0005).
#[laravel::input]
pub struct BackupInput {
    pub backup_dir: String,
}

/// The four steps and where the first run stands with them.
pub async fn show(config: Inject<AppConfig>) -> laravel::Result<Json<FirstRun>> {
    Ok(Json(first_run(&config).await?))
}

/// Configures the model provider and stores its key, then reports the next step.
pub async fn provider(
    config: Inject<AppConfig>,
    secrets: Inject<Arc<dyn SecretStore>>,
    request: Request,
) -> laravel::Result<Json<FirstRun>> {
    let run = configure_provider(&config, &secrets, request.parse()?).await?;

    Ok(Json(run))
}

/// The provider step itself, shared with the MCP tool that proposes it (ADR-0013).
pub(crate) async fn configure_provider(
    config: &AppConfig,
    secrets: &Arc<dyn SecretStore>,
    input: ProviderInput,
) -> Result<FirstRun, ApiError> {
    let setup = input.into_setup()?;

    // The key lands in the keychain before the file names the provider, so a failed write
    // never leaves a configuration the next start refuses to boot (ADR-0010).
    keep_key(&setup, secrets)?;

    edit(config, |document| {
        let model = section(document, "model")?;
        let previous = model
            .get("provider")
            .and_then(Item::as_str)
            .and_then(Provider::parse);
        // A re-submit that leaves the endpoint out keeps the saved one, so changing a model name
        // never moves the key to the provider's own address. A switch away from a named provider
        // drops it, so the new vendor's key never goes to the old address.
        let switched = previous
            .is_some_and(|previous| previous != Provider::None && previous != setup.provider);
        model["provider"] = value(setup.provider.as_str());
        if let Some(endpoint) = setup.endpoint.as_deref() {
            model["endpoint"] = value(endpoint);
        } else if switched {
            model.remove("endpoint");
        }
        model["classifier_model"] = value(setup.classifier_model.as_str());
        model["reasoning_model"] = value(setup.reasoning_model.as_str());

        Ok(())
    })?;

    Ok(first_run(config).await?)
}

/// Saves the backup location and creates the directory, then reports the next step.
pub async fn backup(
    config: Inject<AppConfig>,
    request: Request,
) -> laravel::Result<Json<FirstRun>> {
    let run = save_backup_location(&config, request.parse()?).await?;

    Ok(Json(run))
}

/// The backup step itself, shared with the MCP tool that proposes it (ADR-0013).
pub(crate) async fn save_backup_location(
    config: &AppConfig,
    input: BackupInput,
) -> Result<FirstRun, ApiError> {
    let dir = input.backup_dir.trim();
    if dir.is_empty() {
        return Err(invalid(
            "backup_dir",
            "The backup location cannot be blank.",
        ));
    }

    let dir = PathBuf::from(dir);
    if !dir.is_absolute() {
        return Err(invalid(
            "backup_dir",
            "The backup location must be an absolute path.",
        ));
    }
    let text = dir
        .to_str()
        .map(str::to_owned)
        .ok_or_else(|| invalid("backup_dir", "The backup location must be a UTF-8 path."))?;

    std::fs::create_dir_all(&dir)
        .map_err(|error| storage_error(format!("creating {}: {error}", dir.display())))
        .map_err(ApiError::from)?;

    edit(config, |document| {
        section(document, "app")?["backup_dir"] = value(text);

        Ok(())
    })?;

    Ok(first_run(config).await?)
}

/// The provider and models the first run asks for, once the body passes the rules.
struct ProviderSetup {
    provider: Provider,
    endpoint: Option<String>,
    classifier_model: String,
    reasoning_model: String,
    api_key: Option<String>,
}

impl ProviderInput {
    fn into_setup(self) -> Result<ProviderSetup, ApiError> {
        let provider = Provider::parse(self.provider.trim()).ok_or_else(|| {
            invalid(
                "provider",
                format!(
                    "Unknown provider `{}`; use `openai`, `anthropic` or `ollama`.",
                    self.provider.trim()
                ),
            )
        })?;
        if provider == Provider::None {
            return Err(invalid(
                "provider",
                "`none` means no model is configured; name the provider to set up.",
            ));
        }

        let endpoint = match self.endpoint.as_deref().map(str::trim) {
            None => None,
            Some("") => {
                return Err(invalid(
                    "endpoint",
                    "A blank endpoint was left in; omit it to use the provider's own.",
                ));
            }
            Some(endpoint)
                if !endpoint.starts_with("http://") && !endpoint.starts_with("https://") =>
            {
                return Err(invalid(
                    "endpoint",
                    "The endpoint must start with `http://` or `https://`.",
                ));
            }
            Some(endpoint) => Some(endpoint.to_owned()),
        };

        Ok(ProviderSetup {
            provider,
            endpoint,
            classifier_model: model_name("classifier_model", &self.classifier_model)?,
            reasoning_model: model_name("reasoning_model", &self.reasoning_model)?,
            api_key: self
                .api_key
                .map(|key| key.trim().to_owned())
                .filter(|key| !key.is_empty()),
        })
    }
}

/// Stores the submitted key in the secret store, or accepts one already there, so changing the
/// model names does not ask for the key again (ADR-0010).
fn keep_key(setup: &ProviderSetup, secrets: &Arc<dyn SecretStore>) -> laravel::Result<()> {
    let Some(name) = setup.provider.secret_key() else {
        return Ok(());
    };

    if let Some(api_key) = setup.api_key.as_deref() {
        return secrets
            .set(name, &Secret::new(api_key))
            .map_err(|error| match error {
                // A deployed credential file is read-only; its owner changes it at the source.
                penny_pilot_core::Error::Invalid(message) => owner_edits(message),
                other => storage_error(other.to_string()),
            });
    }

    match secrets.get(name) {
        Ok(Some(_)) => Ok(()),
        Ok(None) => Err(invalid(
            "api_key",
            format!(
                "`{}` needs its API key; it goes to the OS keychain or a credential file, never to `config.toml`.",
                setup.provider.as_str()
            ),
        )
        .into()),
        Err(error) => Err(storage_error(error.to_string())),
    }
}

pub(crate) async fn first_run(config: &AppConfig) -> laravel::Result<FirstRun> {
    let path = config.target_file();
    let saved = saved_config(&path)?;
    let accounts = !accounts::service::list().await?.is_empty();
    let provider = provider_configured(&saved);
    let backup = saved.app.backup_dir.is_some();

    Ok(FirstRun {
        complete: onboarding::complete(accounts, provider, backup),
        restart_required: config.restart_required(),
        steps: onboarding::progress(accounts, provider, backup),
    })
}

/// The configuration the next start reads: the file the wizard writes, not the values this
/// process booted with (ADR-0010 needs a restart to apply a change).
fn saved_config(path: &Path) -> laravel::Result<AppConfig> {
    let loaded = if path.exists() {
        AppConfig::load(Some(path))
    } else {
        AppConfig::load(None)
    };

    loaded.map_err(|error| storage_error(error.to_string()))
}

/// A provider counts as configured when one is named and at least one role names a model. A role
/// without a model resolves to `NotConfigured` and stays off (ADR-0003, ADR-0006), so the other
/// role already works.
fn provider_configured(config: &AppConfig) -> bool {
    config.model.provider != Provider::None
        && (named(config.model.classifier_model.as_deref())
            || named(config.model.reasoning_model.as_deref()))
}

fn named(model: Option<&str>) -> bool {
    model.is_some_and(|model| !model.trim().is_empty())
}

/// Rewrites the configuration and publishes it in a single rename, so a reader never sees a
/// half-written file. The staged file is validated as the next start would read it before it
/// replaces the original.
fn edit(
    config: &AppConfig,
    change: impl FnOnce(&mut DocumentMut) -> laravel::Result<()>,
) -> laravel::Result<()> {
    let _writing = WRITE.lock().unwrap_or_else(|error| error.into_inner());

    let named = config.target_file();
    if config.file().is_some() && !named.exists() {
        return Err(storage_error(format!(
            "{} was removed while the server ran; restore it and restart",
            named.display()
        )));
    }

    // A link the owner keeps elsewhere, such as a dotfiles repo, is written through so the link
    // survives. A link into a read-only store is refused below instead of being detached.
    let path = std::fs::canonicalize(&named).unwrap_or_else(|_| named.clone());
    match std::fs::metadata(&path) {
        Ok(metadata) if metadata.permissions().readonly() => {
            return Err(owner_edits(format!(
                "{} is read-only, so the machine's configuration owns it; set the same keys where it is written",
                named.display()
            )));
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(storage_error(format!(
                "reading {}: {error}",
                named.display()
            )));
        }
    }

    let mut document = read_document(&path)?;
    change(&mut document)?;

    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| storage_error(format!("creating {}: {error}", parent.display())))?;
    }
    // The `config` crate names a format from the file name and refuses an unknown one, so the
    // staged copy keeps a `.toml` ending until it replaces the original.
    let staged = path.with_extension(format!("{}.staged.toml", std::process::id()));
    let mode = std::fs::metadata(&path).ok().map(|file| file.permissions());
    std::fs::write(&staged, document.to_string())
        .map_err(|error| storage_error(format!("writing {}: {error}", staged.display())))?;
    // Keep the mode the owner set, so a 0600 configuration does not become 0644 on a step write.
    if let Some(mode) = mode {
        std::fs::set_permissions(&staged, mode)
            .map_err(|error| storage_error(format!("writing {}: {error}", staged.display())))?;
    }

    if let Err(error) = AppConfig::load(Some(&staged)) {
        let _ = std::fs::remove_file(&staged);
        return Err(storage_error(error.to_string()));
    }

    if let Err(error) = std::fs::rename(&staged, &path) {
        let _ = std::fs::remove_file(&staged);
        return Err(storage_error(format!(
            "replacing {}: {error}",
            path.display()
        )));
    }

    Ok(())
}

fn read_document(path: &Path) -> laravel::Result<DocumentMut> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => {
            return Err(storage_error(format!(
                "reading {}: {error}",
                path.display()
            )));
        }
    };

    text.parse()
        .map_err(|error| storage_error(format!("{} is not valid TOML: {error}", path.display())))
}

/// The named section of the configuration, created when the file has none yet. An inline table
/// is valid TOML the app boots from, so it becomes a section rather than a refusal.
fn section<'a>(document: &'a mut DocumentMut, name: &str) -> laravel::Result<&'a mut Table> {
    let item = document
        .as_table_mut()
        .entry(name)
        .or_insert(Item::Table(Table::new()));

    if let Item::Value(toml_edit::Value::InlineTable(inline)) = item {
        *item = Item::Table(inline.clone().into_table());
    }

    item.as_table_mut()
        .ok_or_else(|| storage_error(format!("`[{name}]` in the configuration is not a table")))
}

fn model_name(field: &'static str, name: &str) -> Result<String, ApiError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(invalid(
            field,
            "A role without a model name stays off; name the model this role uses.",
        ));
    }

    Ok(name.to_owned())
}

fn invalid(field: &'static str, message: impl Into<String>) -> ApiError {
    ApiError::Invalid(InvalidInput::new().with(field, message))
}

/// A failure to read or write the saved configuration or the keychain, reported to the wizard
/// that asked for the step.
fn storage_error(message: impl Into<String>) -> laravel::Error {
    laravel::abort_with(500, message)
}

/// A refusal the machine owner settles by editing the file or the configuration that writes it,
/// which is expected input rather than a server fault (ADR-0013).
fn owner_edits(message: impl Into<String>) -> laravel::Error {
    laravel::abort_with(409, message)
}
