//! The `idempotency_key` table (spec #25, ADR-0011): what one MCP tool answered for a client key,
//! so a repeated request answers the same instead of writing again.

use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("idempotency_key", |table| {
            table.id();
            table.string("tool");
            // `key` is left to SQLite's own words, so the column is named for what a client sends.
            table.string("client_key");
            table.text("result");
            table.big_integer("created_at");
            table.unique(["tool", "client_key"]);
        })
        .await?;

    Ok(())
}
