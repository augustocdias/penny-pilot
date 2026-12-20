//! The `config` table (ADR-0010, spec #25): one row of per-user tunables, seeded with the database
//! so a read always finds the row it updates.

use laravel::db::{self, Transaction};

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("config", |table| {
            table.id();
            table.boolean("budget_rollover");
            table.float("unusual_spend_multiplier");
            table.big_integer("unusual_spend_threshold_minor").nullable();
            table.timestamps();
        })
        .await?;

    let defaults = penny_pilot_core::config::RuntimeConfig::default();
    let budget_rollover = defaults.budget_rollover;
    let unusual_spend_multiplier = defaults.unusual_spend_multiplier;
    let unusual_spend_threshold_minor = defaults.unusual_spend_threshold_minor;

    db::query!(
        "INSERT INTO config (id, budget_rollover, unusual_spend_multiplier, unusual_spend_threshold_minor, created_at, updated_at) \
         VALUES (1, {budget_rollover}, {unusual_spend_multiplier}, {unusual_spend_threshold_minor}, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)"
    )
    .statement()
    .await?;

    Ok(())
}
