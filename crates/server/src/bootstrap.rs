//! Shared bootstrap for `serve`, `queue:work`, `schedule:run` and `backup`: read
//! `config.toml`, open SQLite, reach the keychain, and hand the framework its settings
//! (ADR-0010, ADR-0013).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Context;
use directories::ProjectDirs;
use laravel::Application;
use laravel::foundation::ApplicationBuilder;
use laravel::http::middleware::{ConvertEmptyStringsToNull, TrimStrings};
use penny_pilot_adapters::credential_files::CredentialFiles;
use penny_pilot_adapters::keyring_store::KeyringStore;
use penny_pilot_adapters::model::{ClassifierSchema, ModelSettings, Models, Provider};
use penny_pilot_adapters::webhook::WebhookSender;
use penny_pilot_core::Secret;
use penny_pilot_core::ports::SecretStore;
use serde::Deserialize;

use crate::routes;

/// The health check process managers and uptime monitors poll.
pub const HEALTH_PATH: &str = "/health";

/// A `config.toml` path that overrides the XDG location.
pub const CONFIG_ENV: &str = "PENNY_PILOT_CONFIG";

/// The framework's base path. Logs land in `$PENNY_PILOT_BASE_PATH/storage/logs`.
pub const BASE_PATH_ENV: &str = "PENNY_PILOT_BASE_PATH";

/// The documented ceiling for queue workers (spec NFRs).
const MAX_QUEUE_CONCURRENCY: u8 = 4;

/// The app/behavior configuration, read once at startup. A change needs a restart
/// (ADR-0010).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppConfig {
    #[serde(default)]
    pub app: AppSection,
    #[serde(default)]
    pub model: ModelSection,
    #[serde(default)]
    pub webhook: WebhookSection,
    #[serde(default)]
    pub queue: QueueSection,
    #[serde(default)]
    pub auth: AuthSection,
    /// The file this configuration was read from, so a writer updates exactly what the next
    /// start reads. `None` when the defaults were used.
    #[serde(skip)]
    path: Option<PathBuf>,
    /// The file's text at startup, so a write can say whether this process still holds the
    /// values the file no longer has (ADR-0010 needs a restart to apply a change).
    #[serde(skip)]
    booted: Option<String>,
    /// Where a first run writes `config.toml` when this process booted from the defaults, so a
    /// harness can name the file without touching the process environment (ADR-0014).
    #[serde(skip)]
    target: Option<PathBuf>,
    /// Whether the boot applies pending migrations, so a `serve` on a new or older database
    /// answers from the current schema instead of failing every request.
    #[serde(skip)]
    migrate_on_boot: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppSection {
    /// The address `serve` binds.
    #[serde(default = "default_bind")]
    pub bind: String,
    /// The `tracing` filter for the log channels.
    #[serde(default = "default_log_level")]
    pub log_level: String,
    /// Reserved seam: v1 runs `none` only (ADR-0009).
    #[serde(default)]
    pub auth_mode: AuthMode,
    /// The SQLite file. Defaults to `$XDG_DATA_HOME/penny-pilot/penny-pilot.sqlite`.
    #[serde(default)]
    pub database_path: Option<PathBuf>,
    /// Where snapshots are written. Defaults to `$XDG_DATA_HOME/penny-pilot/backups`.
    #[serde(default)]
    pub backup_dir: Option<PathBuf>,
    #[serde(default = "default_backup_retention")]
    pub backup_retention_days: u32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelSection {
    #[serde(default)]
    pub provider: Provider,
    #[serde(default)]
    pub endpoint: Option<String>,
    #[serde(default)]
    pub classifier_model: Option<String>,
    #[serde(default)]
    pub reasoning_model: Option<String>,
    #[serde(default)]
    pub classifier_schema: ClassifierSchema,
    #[serde(default = "default_confidence_threshold")]
    pub confidence_threshold: f32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebhookSection {
    #[serde(default = "default_webhook_attempts")]
    pub max_attempts: u32,
    #[serde(default = "default_webhook_backoff")]
    pub backoff_seconds: Vec<u64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueueSection {
    #[serde(default = "default_concurrency")]
    pub concurrency: u8,
}

/// OAuth client IDs live here; their secrets live in the keychain (ADR-0010).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthSection {
    #[serde(default)]
    pub google_client_id: Option<String>,
    #[serde(default)]
    pub apple_client_id: Option<String>,
}

/// The auth modes v1 reserves (ADR-0009).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AuthMode {
    #[default]
    None,
    Single,
    Multi,
}

impl AuthMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Single => "single",
            Self::Multi => "multi",
        }
    }
}

impl Default for AppSection {
    fn default() -> Self {
        Self {
            bind: default_bind(),
            log_level: default_log_level(),
            auth_mode: AuthMode::None,
            database_path: None,
            backup_dir: None,
            backup_retention_days: default_backup_retention(),
        }
    }
}

impl Default for ModelSection {
    fn default() -> Self {
        Self {
            provider: Provider::None,
            endpoint: None,
            classifier_model: None,
            reasoning_model: None,
            classifier_schema: ClassifierSchema::Chat,
            confidence_threshold: default_confidence_threshold(),
        }
    }
}

impl Default for WebhookSection {
    fn default() -> Self {
        Self {
            max_attempts: default_webhook_attempts(),
            backoff_seconds: default_webhook_backoff(),
        }
    }
}

impl Default for QueueSection {
    fn default() -> Self {
        Self {
            concurrency: default_concurrency(),
        }
    }
}

fn default_bind() -> String {
    "127.0.0.1:8787".to_owned()
}

fn default_log_level() -> String {
    "info".to_owned()
}

fn default_backup_retention() -> u32 {
    30
}

fn default_confidence_threshold() -> f32 {
    0.7
}

fn default_webhook_attempts() -> u32 {
    5
}

fn default_webhook_backoff() -> Vec<u64> {
    vec![30, 60, 300, 900, 3600]
}

fn default_concurrency() -> u8 {
    1
}

/// Why the configuration or a startup step failed.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("{path}: {source}")]
    Read {
        path: PathBuf,
        #[source]
        source: config::ConfigError,
    },
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    Secret(String),
}

impl AppConfig {
    /// Read `config.toml`, or the defaults when no path is given. Unknown keys and
    /// out-of-range values stop the process, so a typo never runs silently.
    pub fn load(path: Option<&Path>) -> Result<Self, ConfigError> {
        let mut builder = config::Config::builder();
        if let Some(path) = path {
            builder = builder.add_source(config::File::from(path).required(true));
        }

        let read = |source: config::ConfigError| ConfigError::Read {
            path: path
                .map(Path::to_owned)
                .unwrap_or_else(|| PathBuf::from("config.toml")),
            source,
        };
        let mut config: Self = builder
            .build()
            .map_err(read)?
            .try_deserialize()
            .map_err(read)?;
        config.path = path.map(Path::to_owned);
        config.booted = path.and_then(|path| std::fs::read_to_string(path).ok());

        config.validate()?;

        Ok(config)
    }

    /// The file this configuration was read from, or `None` when it is the defaults.
    pub fn file(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Names the file a first run writes when this configuration booted from the defaults.
    pub fn with_target(mut self, path: impl Into<PathBuf>) -> Self {
        self.target = Some(path.into());
        self
    }

    /// Applies pending migrations when the application boots. Only the process that serves asks
    /// for it, because two processes must not migrate the same file at once.
    pub fn with_migrate_on_boot(mut self) -> Self {
        self.migrate_on_boot = true;
        self
    }

    /// The file the next start reads: the one this process booted from, else where a first run
    /// writes `config.toml` (ADR-0010).
    pub fn target_file(&self) -> PathBuf {
        self.path
            .clone()
            .or_else(|| self.target.clone())
            .unwrap_or_else(config_file)
    }

    /// Whether the file the next start reads holds values this process did not boot with, so the
    /// running process still answers with the old ones (ADR-0010). A boot from the defaults read
    /// no file, so a file at that path is a change, and a booted file that is gone is one too.
    pub fn restart_required(&self) -> bool {
        match self.booted.as_deref() {
            Some(booted) => std::fs::read_to_string(self.target_file())
                .map(|saved| saved != booted)
                .unwrap_or(true),
            None => self.target_file().exists(),
        }
    }

    fn validate(&self) -> Result<(), ConfigError> {
        if self.queue.concurrency == 0 || self.queue.concurrency > MAX_QUEUE_CONCURRENCY {
            return Err(ConfigError::Invalid(format!(
                "`queue.concurrency` must be between 1 and {MAX_QUEUE_CONCURRENCY}, not {}",
                self.queue.concurrency
            )));
        }

        if !(0.0..=1.0).contains(&self.model.confidence_threshold) {
            return Err(ConfigError::Invalid(format!(
                "`model.confidence_threshold` must be between 0 and 1, not {}",
                self.model.confidence_threshold
            )));
        }

        if self.model.classifier_schema == ClassifierSchema::Systemone
            && self.model.provider != Provider::Ollama
        {
            return Err(ConfigError::Invalid(format!(
                "`model.classifier_schema` is `systemone`, which only `ollama` serves, but `model.provider` is `{}`",
                self.model.provider.as_str()
            )));
        }

        if self.app.bind.parse::<std::net::SocketAddr>().is_err() {
            return Err(ConfigError::Invalid(format!(
                "`app.bind` must be an IP address and port such as `127.0.0.1:8787`, not `{}`",
                self.app.bind
            )));
        }

        if self.app.auth_mode != AuthMode::None {
            return Err(ConfigError::Invalid(format!(
                "`app.auth_mode` is `{}`, but v1 only runs `none` (ADR-0009)",
                self.app.auth_mode.as_str()
            )));
        }

        if self.app.backup_retention_days == 0 {
            return Err(ConfigError::Invalid(
                "`app.backup_retention_days` must be at least 1, not 0".to_owned(),
            ));
        }

        Ok(())
    }

    /// The `[model]` section as the adapters read it (ADR-0003, ADR-0006).
    pub fn model_settings(&self) -> ModelSettings {
        ModelSettings {
            provider: self.model.provider,
            endpoint: self.model.endpoint.clone(),
            classifier_model: self.model.classifier_model.clone(),
            reasoning_model: self.model.reasoning_model.clone(),
            classifier_schema: self.model.classifier_schema,
        }
    }

    /// The SQLite file to open (ADR-0010 keeps its path here, not in the database).
    pub fn database_path(&self) -> PathBuf {
        self.app.database_path.clone().unwrap_or_else(|| {
            project_dirs()
                .map(|dirs| dirs.data_dir().join("penny-pilot.sqlite"))
                .unwrap_or_else(|| PathBuf::from("penny-pilot.sqlite"))
        })
    }

    /// Where snapshots go (ADR-0005).
    pub fn backup_dir(&self) -> PathBuf {
        self.app.backup_dir.clone().unwrap_or_else(|| {
            project_dirs()
                .map(|dirs| dirs.data_dir().join("backups"))
                .unwrap_or_else(|| PathBuf::from("backups"))
        })
    }

    /// The variables the framework reads at startup. `config.toml` wins over the
    /// process environment for every key listed here.
    fn framework_env(&self, base_path: &Path) -> Vec<(&'static str, String)> {
        let (host, port) = self.app.bind_parts();

        vec![
            ("APP_NAME", "Penny Pilot".to_owned()),
            ("APP_DEBUG", "false".to_owned()),
            ("APP_URL", format!("http://{}", self.app.bind)),
            ("APP_BASE_PATH", base_path.display().to_string()),
            ("SERVER_HOST", host),
            ("SERVER_PORT", port),
            ("LOG_CHANNEL", "stderr,daily".to_owned()),
            // The framework logs a line per request at debug level outside `local`, because a
            // platform's access log normally covers it. Penny Pilot runs self-hosted with no
            // such log, so its request lines stay on with the configured level for everything
            // else. `RUST_LOG` wins over `LOG_LEVEL`, so both carry the same filter.
            (
                "LOG_LEVEL",
                format!("{},laravel::request=debug", self.app.log_level),
            ),
            (
                "RUST_LOG",
                format!("{},laravel::request=debug", self.app.log_level),
            ),
            ("DB_CONNECTION", "sqlite".to_owned()),
            (
                "DATABASE_URL",
                penny_pilot_persistence::database_url(&self.database_path()),
            ),
            ("QUEUE_CONNECTION", "database".to_owned()),
            ("SESSION_DRIVER", "memory".to_owned()),
            ("CACHE_STORE", "memory".to_owned()),
        ]
    }
}

impl AppSection {
    /// Host and port for the framework's own server settings.
    fn bind_parts(&self) -> (String, String) {
        let address: std::net::SocketAddr = self
            .bind
            .parse()
            .expect("`app.bind` is validated when the configuration loads");

        (address.ip().to_string(), address.port().to_string())
    }
}

/// Boot from the XDG `config.toml` and the secret store: systemd's credential files when the
/// unit provides them, the OS keychain otherwise (ADR-0010).
pub fn configure() -> anyhow::Result<ApplicationBuilder> {
    let mut config = AppConfig::load(config_path().as_deref())?;
    if serving() {
        config = config.with_migrate_on_boot();
    }
    let secrets: Arc<dyn SecretStore> = match CredentialFiles::from_env() {
        Some(files) => files,
        None => KeyringStore::new(),
    };
    let key = model_key(&config, secrets.as_ref())?;
    let models = Models::from_settings(&config.model_settings(), key.as_ref());

    configure_with(config, models, secrets, &base_path())
}

/// Boot from an explicit configuration, model ports, secret store and base path. The
/// end-to-end suite calls this with a temp directory and test doubles (ADR-0014).
pub fn configure_with(
    config: AppConfig,
    models: Models,
    secrets: Arc<dyn SecretStore>,
    base_path: &Path,
) -> anyhow::Result<ApplicationBuilder> {
    // Validate here too: the end-to-end suite and any other caller build this config by hand,
    // and discovery must never advertise a mode the routes do not enforce.
    config.validate()?;

    let database = config.database_path();
    if let Some(parent) = database.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }

    require_model_key(&config, secrets.as_ref())?;

    let logs = base_path.join("storage").join("logs");
    std::fs::create_dir_all(&logs).with_context(|| format!("creating {}", logs.display()))?;

    let env = config.framework_env(base_path);
    let migrate_on_boot = config.migrate_on_boot;
    let sender = WebhookSender::new();

    Ok(Application::configure()
        .with_envs(env)
        .with_middleware(|middleware, _| {
            // Source fields are stored exactly as the source sent them (spec #25), so the
            // global input normalizers leave them alone; every other field keeps trimming.
            let source_fields = penny_pilot_core::transactions::SOURCE_FIELDS
                .map(|field| format!("source.{field}"));
            middleware.replace(TrimStrings::except(source_fields.clone()));
            middleware.replace(ConvertEmptyStringsToNull::except(source_fields));

            // Every route under the `api` group enters the auth seam, which no-ops in mode
            // `none` (ADR-0009).
            middleware.api(|api| {
                api.append(crate::auth::authenticate);
            });
        })
        .with_routing(|routing, _| {
            routing.api(routes::api).health(HEALTH_PATH);
        })
        .with_commands(|commands, _| {
            commands.add::<crate::backup::Backup>();
            commands.add::<crate::alerts::run::AlertsRun>();
        })
        .with_schedule(|schedule, _| {
            // One launchd agent runs `schedule:run` on the minute (ADR-0005); these tasks run at
            // 00:00 UTC.
            schedule.command("backup").daily();
            schedule.command("alerts:run").daily();
        })
        .booted(move |_| async move {
            // Fail before serving when SQLite is unusable, and make the first connection
            // apply the pragmas the URL asks for.
            laravel::db::query!("SELECT 1").statement().await?;

            if migrate_on_boot {
                let ran = laravel::db::migrate().await?;
                if ran > 0 {
                    tracing::info!(ran, "Applied pending migrations");
                }
            }

            // A parked job waits 15 minutes between polls, and a start that brings a model
            // should not (ADR-0007). A database without its tables yet has no job to wake, so a
            // failure here is logged instead of stopping the start.
            if let Err(error) = crate::transactions::jobs::reconcile_pending().await {
                tracing::warn!(%error, "Could not settle pending marks with no job");
            }

            if let Err(error) = crate::transactions::jobs::wake_parked().await {
                tracing::warn!(%error, "Could not wake parked categorization jobs");
            }

            Ok(())
        })
        .with_services(move |services| {
            services.instance(config);
            services.instance(models);
            services.instance(secrets);
            services.instance(sender);
        })
        .with_migrations(crate::migrations()))
}

/// The key a configured provider needs, read from the secret store (ADR-0010).
fn model_key(config: &AppConfig, secrets: &dyn SecretStore) -> Result<Option<Secret>, ConfigError> {
    let Some(key) = config.model.provider.secret_key() else {
        return Ok(None);
    };

    secrets
        .get(key)
        .map_err(|error| ConfigError::Secret(error.to_string()))
}

/// A configured provider needs its key in the secret store before the server starts, so a
/// missing key is a startup error rather than a runtime surprise (ADR-0010).
fn require_model_key(config: &AppConfig, secrets: &dyn SecretStore) -> Result<(), ConfigError> {
    let Some(key) = config.model.provider.secret_key() else {
        return Ok(());
    };

    if model_key(config, secrets)?.is_none() {
        return Err(ConfigError::Invalid(format!(
            "`model.provider` is `{}`, but there is no `{key}` in the OS keychain or `${}`",
            config.model.provider.as_str(),
            CredentialFiles::ENV
        )));
    }

    Ok(())
}

/// `$PENNY_PILOT_CONFIG` when set, else `$XDG_CONFIG_HOME/penny-pilot/config.toml`
/// when that file exists. A missing XDG file means the defaults, not an error.
pub fn config_path() -> Option<PathBuf> {
    if std::env::var_os(CONFIG_ENV).is_some() {
        return Some(config_file());
    }

    let path = config_file();
    path.exists().then_some(path)
}

/// Where `config.toml` belongs, whether or not it exists yet: the first run writes this
/// file when the machine owner has not planted one there (ADR-0010).
pub fn config_file() -> PathBuf {
    if let Some(path) = std::env::var_os(CONFIG_ENV) {
        return PathBuf::from(path);
    }

    project_dirs()
        .map(|dirs| dirs.config_dir().join("config.toml"))
        .unwrap_or_else(|| PathBuf::from("config.toml"))
}

/// Whether this process runs `serve`: the first argument that is not a flag names the command.
fn serving() -> bool {
    std::env::args()
        .skip(1)
        .find(|argument| !argument.starts_with('-'))
        .is_some_and(|command| command == "serve")
}

fn base_path() -> PathBuf {
    std::env::var_os(BASE_PATH_ENV)
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."))
}

fn project_dirs() -> Option<ProjectDirs> {
    ProjectDirs::from("", "", "penny-pilot")
}
