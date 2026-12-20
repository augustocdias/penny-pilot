//! The `merchant`, `merchant_pattern` and `merchant_rule` tables (spec #25, ADR-0008). A
//! merchant is a stored entity with a canonical name; its patterns are regexes resolved against
//! source text; its rule names the category the merchant's transactions belong to.

use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("merchant", |table| {
            table.id();
            table.string("name");
            table.timestamps();
        })
        .await?;

    tx.schema()
        .create("merchant_pattern", |table| {
            table.id();
            table.foreign_id("merchant_id").references("merchant");
            table.text("pattern");
            table.timestamps();
            table.index(["merchant_id"]);
        })
        .await?;

    tx.schema()
        .create("merchant_rule", |table| {
            table.id();
            table.foreign_id("merchant_id").references("merchant");
            table.foreign_id("category_id").references("category");
            table.timestamps();
            // One rule per merchant: a confirmation or correction replaces the last one.
            table.unique(["merchant_id"]);
        })
        .await?;

    Ok(())
}
