//! Marks the transaction that waits for a model (ADR-0007): pending categorization is a state of
//! its own, so the review queue can tell it from one the model judged and left alone.

use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("transaction", |table| {
            table.boolean("categorization_pending").default(false);
        })
        .await?;

    Ok(())
}
