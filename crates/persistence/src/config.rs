//! The single-row runtime configuration (ADR-0010). Every read goes to SQLite, so a change applies
//! to the next request.

use laravel::db::{self, col};
use penny_pilot_core::config::RuntimeConfig;

type Stored = (bool, f32, Option<i64>);

pub struct RuntimeConfigs;

impl RuntimeConfigs {
    /// The stored tunables. A database without its row answers the defaults rather than failing,
    /// so a restore of an older snapshot still serves.
    pub async fn get(&self) -> laravel::Result<RuntimeConfig> {
        let row = db::table("config")
            .select([
                "budget_rollover",
                "unusual_spend_multiplier",
                "unusual_spend_threshold_minor",
            ])
            .filter(col("id").eq(1))
            .first::<Stored>()
            .await?;

        let Some((budget_rollover, unusual_spend_multiplier, unusual_spend_threshold_minor)) = row
        else {
            return Ok(RuntimeConfig::default());
        };

        Ok(RuntimeConfig {
            budget_rollover,
            unusual_spend_multiplier,
            unusual_spend_threshold_minor,
        }
        .validate()?)
    }

    /// Replaces the one row. The upsert keeps a hand-edited database with no row working.
    pub async fn save(&self, config: &RuntimeConfig) -> laravel::Result<()> {
        let budget_rollover = config.budget_rollover;
        let unusual_spend_multiplier = config.unusual_spend_multiplier;
        let unusual_spend_threshold_minor = config.unusual_spend_threshold_minor;

        db::query!(
            "INSERT INTO config (id, budget_rollover, unusual_spend_multiplier, unusual_spend_threshold_minor, created_at, updated_at) \
             VALUES (1, {budget_rollover}, {unusual_spend_multiplier}, {unusual_spend_threshold_minor}, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP) \
             ON CONFLICT (id) DO UPDATE SET budget_rollover = excluded.budget_rollover, \
             unusual_spend_multiplier = excluded.unusual_spend_multiplier, \
             unusual_spend_threshold_minor = excluded.unusual_spend_threshold_minor, \
             updated_at = CURRENT_TIMESTAMP"
        )
        .statement()
        .await?;

        Ok(())
    }
}
