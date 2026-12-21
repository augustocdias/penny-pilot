//! The `alert` table (spec #25): a condition that fired, stored once per subject and month, with
//! the read and dismiss state the user gives it and how far its webhook post got.

use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("alert", |table| {
            table.id();
            table.string("kind");
            // What the condition is about and the month it fired in, as one string, so the database
            // enforces the dedupe the user asked for instead of trusting the writer.
            table.string("dedupe_key");
            table.string("currency");
            table.foreign_id("category_id")
                .nullable()
                .references("category");
            table.string("period");
            table.big_integer("amount_minor");
            // When the condition fired, so a webhook body dates the event it reports.
            table.big_integer("fired_at");
            table.big_integer("read_at").nullable();
            table.big_integer("dismissed_at").nullable();
            table.string("webhook_status");
            table.big_integer("webhook_attempts");
            table.text("webhook_error").nullable();
            table.timestamps();
            table.unique(["dedupe_key"]);
            table.index(["read_at", "dismissed_at"]);
        })
        .await?;

    Ok(())
}
