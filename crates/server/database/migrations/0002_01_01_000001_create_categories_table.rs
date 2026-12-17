//! The `category` table and its shipped seed (spec #25). The seed inserts once with the new
//! database; every row stays editable through the API (ADR-0002).

use laravel::db::{self, Transaction};

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("category", |table| {
            table.id();
            table.string("name");
            table.foreign_id("parent_id").nullable().references("category");
            table.timestamps();
            table.soft_deletes();
        })
        .await?;

    for name in penny_pilot_core::categories::SEED {
        db::query!(
            "INSERT INTO category (name, created_at, updated_at) \
             VALUES ({name}, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)"
        )
        .statement()
        .await?;
    }

    Ok(())
}
