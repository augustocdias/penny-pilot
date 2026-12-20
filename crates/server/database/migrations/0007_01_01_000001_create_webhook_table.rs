//! The `webhook` table (ADR-0010, spec #25): a per-user URL the app posts alerts to. v1 stores no
//! shared secret beside it.

use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("webhook", |table| {
            table.id();
            table.string("url");
            table.timestamps();
        })
        .await?;

    Ok(())
}
