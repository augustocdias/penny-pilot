//! The `budget` table (spec #25): one monthly target per category. The unique key keeps a
//! category to a single target per month, and setting it again replaces it.

use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("budget", |table| {
            table.id();
            table.foreign_id("category_id").references("category");
            table.string("period");
            table.big_integer("amount_minor");
            table.string("currency");
            table.timestamps();
            table.unique(["category_id", "period"]);
        })
        .await?;

    Ok(())
}
