//! Runtime configuration use-cases shared by the HTTP handlers and, later, the MCP tools
//! (ADR-0013).

use penny_pilot_core::config::RuntimeConfig;
use penny_pilot_persistence::config::RuntimeConfigs;

pub async fn get() -> laravel::Result<RuntimeConfig> {
    RuntimeConfigs.get().await
}

pub async fn replace(config: RuntimeConfig) -> laravel::Result<RuntimeConfig> {
    RuntimeConfigs.save(&config).await?;

    Ok(config)
}
