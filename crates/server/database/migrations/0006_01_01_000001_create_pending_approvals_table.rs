//! The `pending_approval` table (spec #25, ADR-0011). A `confirm`-level agent operation is a
//! row here until a human decides it, carrying its operation, its parameters, the client key that
//! proposed it and the result of the run.
//!
//! Times are integer Unix epoch seconds (UTC), so the 24-hour window is arithmetic rather than
//! text comparison.

use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("pending_approval", |table| {
            table.id();
            table.string("operation");
            table.text("parameters");
            // A repeated request with the same client key reuses this approval instead of
            // queueing a second one.
            table.string("idempotency_key").nullable();
            table.string("decision").nullable();
            table.text("result").nullable();
            table.big_integer("created_at");
            table.big_integer("expires_at");
            table.unique(["operation", "idempotency_key"]);
            table.index(["expires_at"]);
        })
        .await?;

    Ok(())
}
