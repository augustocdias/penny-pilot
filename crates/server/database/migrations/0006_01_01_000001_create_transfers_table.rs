//! The `transfer` table (spec #25, ADR-0002): one movement between two own accounts, holding
//! the plan both legs follow and a link to each leg's transaction. A leg link that is null is
//! the pending side, so a transfer is complete only when both links are set.

use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("transfer", |table| {
            table.id();
            table.big_integer("occurred_at");
            table.foreign_id("source_account_id").references("account");
            table.foreign_id("dest_account_id").references("account");
            table.big_integer("source_amount_minor");
            table.big_integer("dest_amount_minor");
            table
                .foreign_id("tx_id_source")
                .nullable()
                .references("transaction");
            table
                .foreign_id("tx_id_dest")
                .nullable()
                .references("transaction");
            // A manual rate and fee belong to this transfer only (ADR-0001), so they sit here
            // and never on an account.
            table.string("rate").nullable();
            table.big_integer("fee_minor").nullable();
            table.timestamps();
            table.soft_deletes();
            table.index(["occurred_at"]);
        })
        .await
}
