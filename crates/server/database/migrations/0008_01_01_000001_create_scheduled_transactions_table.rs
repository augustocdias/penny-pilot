//! The `scheduled_tx` table (spec #25): one recurring rule per row. A rule names what it costs,
//! how often it repeats and when it is next due, and projects upcoming spend. Nothing posts it:
//! there is no column here that records a transaction, and no writer besides the API.

use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("scheduled_tx", |table| {
            table.id();
            table.foreign_id("category_id").references("category");
            table.big_integer("amount_minor");
            table.string("currency");
            table.string("cadence");
            table.big_integer("interval");
            // The anchor a monthly rule keeps, so a short month does not move it for good.
            table.big_integer("day_of_month").nullable();
            table.big_integer("next_date");
            table.timestamps();
            table.soft_deletes();
            table.index(["category_id"]);
        })
        .await?;

    Ok(())
}
