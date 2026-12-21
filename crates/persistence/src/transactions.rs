//! The transaction repository: live rows as `core::transactions::Transaction`, with their
//! split lines and verbatim source fields (ADR-0013). Writes of a transaction and its children
//! run in one SQLite transaction, so a failed split never leaves a half-written entry.

use std::collections::HashMap;

use chrono::NaiveDate;
use laravel::db::{self, col, values};
use penny_pilot_core::Violation;
use penny_pilot_core::transactions::{
    NewTransaction, SourceFields, SplitLine, Transaction, TransactionType, validate_amount,
    validate_splits,
};

use crate::{day_from_unix, day_to_unix};

/// The columns every read names, in the order [`stored`] decodes them.
const COLUMNS: [&str; 8] = [
    "id",
    "transaction_type",
    "amount_minor",
    "occurred_at",
    "account_id",
    "category_id",
    "note",
    "merchant_id",
];

type Stored = (
    i64,
    String,
    i64,
    i64,
    i64,
    Option<i64>,
    Option<String>,
    Option<i64>,
);
type SplitStored = (i64, i64, i64);
type SourceStored = (
    i64,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

pub struct Transactions;

impl Transactions {
    /// Every live transaction that occurred first, oldest first, with split lines in their
    /// request order.
    pub async fn list(&self) -> laravel::Result<Vec<Transaction>> {
        let rows = db::table("transaction")
            .select(COLUMNS)
            .filter(col("deleted_at").is_null())
            .order_by("occurred_at")
            .order_by("id")
            .get::<Stored>()
            .await?;

        self.assemble(rows).await
    }

    pub async fn find(&self, id: i64) -> laravel::Result<Option<Transaction>> {
        let row = db::table("transaction")
            .select(COLUMNS)
            .filter(col("id").eq(id))
            .filter(col("deleted_at").is_null())
            .first::<Stored>()
            .await?;

        let Some(row) = row else {
            return Ok(None);
        };

        Ok(self.assemble(vec![row]).await?.pop())
    }

    /// Every live transaction dated from `from` up to, but not including, `to`, oldest first.
    pub async fn between_dates(
        &self,
        from: NaiveDate,
        to: NaiveDate,
    ) -> laravel::Result<Vec<Transaction>> {
        let rows = db::table("transaction")
            .select(COLUMNS)
            .filter(col("deleted_at").is_null())
            .filter(col("occurred_at").ge(day_to_unix(from)))
            .filter(col("occurred_at").lt(day_to_unix(to)))
            .order_by("occurred_at")
            .order_by("id")
            .get::<Stored>()
            .await?;

        self.assemble(rows).await
    }

    /// The live transactions among `ids`, with their children, in one pass. A transfer reads
    /// its two legs through this, so a list of transfers stays a handful of queries.
    pub async fn find_many(&self, ids: &[i64]) -> laravel::Result<Vec<Transaction>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }

        let rows = db::table("transaction")
            .select(COLUMNS)
            .filter(col("deleted_at").is_null())
            .filter(col("id").is_in(ids.to_vec()))
            .order_by("id")
            .get::<Stored>()
            .await?;

        self.assemble(rows).await
    }

    pub async fn create(&self, transaction: &NewTransaction) -> laravel::Result<Transaction> {
        let id = db::transaction(async |_| {
            let id = db::table("transaction")
                .insert_get_id(
                    values! {
                        transaction_type: transaction.transaction_type.as_str(),
                        amount_minor: transaction.amount_minor,
                        occurred_at: day_to_unix(transaction.occurred_at),
                        account_id: transaction.account_id,
                        category_id: transaction.category_id,
                        note: transaction.note.clone(),
                        merchant_id: transaction.merchant_id,
                        created_at: db::raw!("CURRENT_TIMESTAMP"),
                        updated_at: db::raw!("CURRENT_TIMESTAMP")
                    },
                    "id",
                )
                .await?;

            insert_children(id, transaction).await?;

            Ok(id)
        })
        .await?;

        Ok(transaction.clone().into_transaction(id))
    }

    /// Replaces the fields of a live row and its children, and reports whether one changed, so
    /// the caller can answer 404.
    pub async fn replace(&self, id: i64, transaction: &NewTransaction) -> laravel::Result<bool> {
        db::transaction(async |_| {
            let changed = db::table("transaction")
                .filter(col("id").eq(id))
                .filter(col("deleted_at").is_null())
                .update(values! {
                    transaction_type: transaction.transaction_type.as_str(),
                    amount_minor: transaction.amount_minor,
                    occurred_at: day_to_unix(transaction.occurred_at),
                    account_id: transaction.account_id,
                    category_id: transaction.category_id,
                    note: transaction.note.clone(),
                    merchant_id: transaction.merchant_id,
                    updated_at: db::raw!("CURRENT_TIMESTAMP")
                })
                .await?;

            if changed == 0 {
                return Ok(false);
            }

            db::table("split")
                .filter(col("transaction_id").eq(id))
                .delete()
                .await?;
            db::table("transaction_source")
                .filter(col("transaction_id").eq(id))
                .delete()
                .await?;
            insert_children(id, transaction).await?;

            Ok(true)
        })
        .await
    }

    /// Gives a live, still-uncategorized transaction its category, and reports whether one
    /// changed. A category a person set first wins, and a transaction that grew split lines
    /// meanwhile is left alone: both are states a rule or model suggestion must not overwrite.
    pub async fn set_category(&self, id: i64, category_id: i64) -> laravel::Result<bool> {
        let splits = db::table("split").filter(col("transaction_id").eq(id));
        let changed = db::table("transaction")
            .filter(col("id").eq(id))
            .filter(col("deleted_at").is_null())
            .filter(col("category_id").is_null())
            .filter(!db::exists(splits))
            .update(values! {
                category_id: category_id,
                updated_at: db::raw!("CURRENT_TIMESTAMP")
            })
            .await?;

        Ok(changed > 0)
    }

    /// Marks a transaction as waiting for the model, so the review queue leaves it out until the
    /// job reaches an answer (ADR-0007).
    pub async fn mark_pending(&self, id: i64) -> laravel::Result<()> {
        db::table("transaction")
            .filter(col("id").eq(id))
            .update(values! { categorization_pending: true })
            .await?;

        Ok(())
    }

    /// Clears the mark: the job reached an answer, or it failed for good and the transaction is
    /// the user's to triage.
    pub async fn clear_pending(&self, id: i64) -> laravel::Result<()> {
        db::table("transaction")
            .filter(col("id").eq(id))
            .update(values! { categorization_pending: false })
            .await?;

        Ok(())
    }

    /// The transactions a person triages (ADR-0007): an income or expense with no category and
    /// no splits, whose job already answered or failed. A transaction a job still waits on is
    /// pending, not reviewable, so the two states never blur.
    pub async fn review_queue(&self) -> laravel::Result<Vec<Transaction>> {
        let rows = db::table("transaction")
            .select(COLUMNS)
            .filter(col("deleted_at").is_null())
            .filter(col("category_id").is_null())
            .filter(col("categorization_pending").eq(false))
            .order_by("occurred_at")
            .order_by("id")
            .get::<Stored>()
            .await?;

        Ok(self
            .assemble(rows)
            .await?
            .into_iter()
            .filter(Transaction::needs_categorization)
            .collect())
    }

    /// Whether a stored row already carries this source transaction id, ignoring one
    /// transaction (the one being replaced). The unique index is the backstop; this check turns
    /// the common duplicate into a request error instead of a failed write.
    pub async fn source_taken(
        &self,
        source_transaction_id: &str,
        except: Option<i64>,
    ) -> laravel::Result<bool> {
        let mut query = db::table("transaction_source")
            .filter(col("source_transaction_id").eq(source_transaction_id));

        if let Some(except) = except {
            query = query.filter(col("transaction_id").ne(except));
        }

        query.exists().await
    }

    /// The live transaction whose source names `source_transaction_id`, so a source event that
    /// arrives twice replays the row it already recorded (ADR-0011).
    ///
    /// limit: a soft-deleted source row answers nothing here, and the unique index then refuses
    /// the write; no API path soft-deletes a transaction today.
    pub async fn find_by_source(
        &self,
        source_transaction_id: &str,
    ) -> laravel::Result<Option<Transaction>> {
        let row = db::table("transaction_source")
            .select(["transaction_id"])
            .filter(col("source_transaction_id").eq(source_transaction_id))
            .first::<i64>()
            .await?;

        match row {
            Some(id) => self.find(id).await,
            None => Ok(None),
        }
    }

    /// The live transaction recorded since `since` that matches `candidate` on account, amount
    /// and merchant: the natural key a replay without a client key is caught by (ADR-0011).
    ///
    /// The type is part of the key and a write that names no merchant has none, so a refund after
    /// the matching purchase, or a second cash withdrawal, is recorded instead of swallowed.
    ///
    /// limit: two same-amount purchases at the same merchant inside the window replay as one
    /// write, as the natural key is defined; revisit if agents record repeated small purchases.
    pub async fn replay_match(
        &self,
        candidate: &NewTransaction,
        since: &str,
    ) -> laravel::Result<Option<Transaction>> {
        let Some(merchant_id) = candidate.merchant_id else {
            return Ok(None);
        };

        let row = db::table("transaction")
            .select(COLUMNS)
            .filter(col("deleted_at").is_null())
            .filter(col("account_id").eq(candidate.account_id))
            .filter(col("amount_minor").eq(candidate.amount_minor))
            .filter(col("merchant_id").eq(merchant_id))
            .filter(col("transaction_type").eq(candidate.transaction_type.as_str()))
            .filter(col("created_at").ge(since))
            .order_by("id")
            .first::<Stored>()
            .await?;
        let Some(row) = row else {
            return Ok(None);
        };

        Ok(self.assemble(vec![row]).await?.pop())
    }

    /// Loads the children of `rows` in two queries and attaches them, so a list stays three
    /// queries whatever its length.
    async fn assemble(&self, rows: Vec<Stored>) -> laravel::Result<Vec<Transaction>> {
        if rows.is_empty() {
            return Ok(Vec::new());
        }

        let ids: Vec<i64> = rows.iter().map(|row| row.0).collect();
        let split_rows = db::table("split")
            .select(["transaction_id", "category_id", "amount_minor"])
            .filter(col("transaction_id").is_in(ids.clone()))
            .order_by("id")
            .get::<SplitStored>()
            .await?;
        let source_rows = db::table("transaction_source")
            .select([
                "transaction_id",
                "source_transaction_id",
                "name",
                "description",
                "memo",
                "reference",
            ])
            .filter(col("transaction_id").is_in(ids))
            .get::<SourceStored>()
            .await?;

        let mut splits: HashMap<i64, Vec<SplitLine>> = HashMap::new();
        for (transaction_id, category_id, amount_minor) in split_rows {
            splits.entry(transaction_id).or_default().push(SplitLine {
                category_id,
                amount_minor,
            });
        }

        let mut sources: HashMap<i64, SourceFields> = HashMap::new();
        for (transaction_id, source_transaction_id, name, description, memo, reference) in
            source_rows
        {
            sources.insert(
                transaction_id,
                SourceFields {
                    source_transaction_id,
                    name,
                    description,
                    memo,
                    reference,
                },
            );
        }

        rows.into_iter()
            .map(|row| {
                let id = row.0;
                stored(
                    row,
                    splits.remove(&id).unwrap_or_default(),
                    sources.remove(&id),
                )
            })
            .collect::<std::result::Result<Vec<_>, Violation>>()
            .map_err(Into::into)
    }
}

async fn insert_children(id: i64, transaction: &NewTransaction) -> laravel::Result<()> {
    for split in &transaction.splits {
        db::table("split")
            .insert(values! {
                transaction_id: id,
                category_id: split.category_id,
                amount_minor: split.amount_minor,
                created_at: db::raw!("CURRENT_TIMESTAMP"),
                updated_at: db::raw!("CURRENT_TIMESTAMP")
            })
            .await?;
    }

    if let Some(source) = &transaction.source {
        db::table("transaction_source")
            .insert(values! {
                transaction_id: id,
                source_transaction_id: source.source_transaction_id.clone(),
                name: source.name.clone(),
                description: source.description.clone(),
                memo: source.memo.clone(),
                reference: source.reference.clone(),
                created_at: db::raw!("CURRENT_TIMESTAMP"),
                updated_at: db::raw!("CURRENT_TIMESTAMP")
            })
            .await?;
    }

    Ok(())
}

/// A row as a domain transaction. A stored type or timestamp this version cannot read is
/// refused instead of served, so a hand-edited database cannot answer with an unreadable entry.
fn stored(
    row: Stored,
    splits: Vec<SplitLine>,
    source: Option<SourceFields>,
) -> std::result::Result<Transaction, Violation> {
    let (
        id,
        transaction_type,
        amount_minor,
        occurred_at,
        account_id,
        category_id,
        note,
        merchant_id,
    ) = row;

    validate_amount(amount_minor)?;
    if !splits.is_empty() {
        validate_splits(amount_minor, &splits)?;
    }

    Ok(Transaction {
        id,
        transaction_type: TransactionType::parse(&transaction_type)?,
        amount_minor,
        occurred_at: day_from_unix(occurred_at, "occurred_at")?,
        account_id,
        category_id,
        note,
        merchant_id,
        splits,
        source,
    })
}
