//! The `account` table (spec #25): a named place that holds money, typed and with one currency.
//! A credit card also stores its statement closing and due days (ADR-0001, ADR-0012).

use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("account", |table| {
            table.id();
            table.string("name");
            table.string("account_type");
            table.string("currency");
            table.integer("statement_closing_day").nullable();
            table.integer("statement_due_day").nullable();
            table.timestamps();
            table.soft_deletes();
        })
        .await?;

    Ok(())
}
