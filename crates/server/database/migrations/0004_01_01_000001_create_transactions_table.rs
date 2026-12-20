//! The `transaction`, `split` and `transaction_source` tables (spec #25, ADR-0002). A
//! transaction is typed and keeps the magnitude of its amount; the type gives the sign. A
//! split line names one category. Source fields keep their received text.

use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("transaction", |table| {
            table.id();
            table.string("transaction_type");
            table.big_integer("amount_minor");
            table.big_integer("occurred_at");
            table.foreign_id("account_id").references("account");
            table
                .foreign_id("category_id")
                .nullable()
                .references("category");
            // Checked in the service once the merchant table exists (#34); no FK, because this
            // table is created before it.
            table.foreign_id("merchant_id").nullable();
            table.text("note").nullable();
            table.timestamps();
            table.soft_deletes();
            table.index(["account_id", "occurred_at"]);
            table.index(["category_id", "occurred_at"]);
            table.index(["occurred_at"]);
            table.index(["merchant_id"]);
        })
        .await?;

    tx.schema()
        .create("split", |table| {
            table.id();
            table
                .foreign_id("transaction_id")
                .references("transaction");
            table.foreign_id("category_id").references("category");
            table.big_integer("amount_minor");
            table.timestamps();
            table.index(["transaction_id"]);
        })
        .await?;

    tx.schema()
        .create("transaction_source", |table| {
            table.id();
            table
                .foreign_id("transaction_id")
                .references("transaction");
            table.string("source_transaction_id").nullable();
            table.text("name").nullable();
            table.text("description").nullable();
            table.text("memo").nullable();
            table.text("reference").nullable();
            table.timestamps();
            table.unique(["transaction_id"]);
            table.unique(["source_transaction_id"]);
        })
        .await?;

    Ok(())
}
