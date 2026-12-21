//! The `pending_approval` table (spec #25, ADR-0011). A `confirm`-level agent operation is a row
//! here until a human decides it: the operation it stands for, the row it targets when it names
//! one, the parameters it runs with, the client key that proposed it and what the run answered.
//!
//! Times are integer Unix epoch seconds (UTC), so the 24-hour window is arithmetic rather than
//! text comparison.

use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("pending_approval", |table| {
            table.id();
            // The tool that proposed the operation, such as `transfers.create`.
            table.string("entity_type");
            // The row the operation names, when its arguments carry an id.
            table.big_integer("entity_id").nullable();
            table.text("proposed");
            // A repeated request with the same client key reuses this approval instead of
            // queueing a second one.
            table.string("idempotency_key").nullable();
            table.string("decision").nullable();
            table.text("result").nullable();
            table.big_integer("created_at");
            table.big_integer("expires_at");
            table.unique(["entity_type", "idempotency_key"]);
            table.index(["expires_at"]);
        })
        .await?;

    Ok(())
}
