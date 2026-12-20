//! The transfer repository: one row linking two legs, and the legs read as transactions
//! (ADR-0002, ADR-0013). A create writes the transfer row and its legs in one SQLite
//! transaction, so a stored transfer never points at a leg that is not there.

use std::collections::HashMap;

use chrono::NaiveDate;
use laravel::db::{self, col, values};
use penny_pilot_core::transactions::{Transaction, TransactionType};
use penny_pilot_core::transfers::{NewTransfer, Side, Transfer};
use penny_pilot_core::{Result, Violation};

use crate::transactions::Transactions;
use crate::{day_from_unix, day_to_unix};

/// The columns every read names, in the order [`stored`] decodes them.
const COLUMNS: [&str; 10] = [
    "id",
    "occurred_at",
    "source_account_id",
    "dest_account_id",
    "source_amount_minor",
    "dest_amount_minor",
    "tx_id_source",
    "tx_id_dest",
    "rate",
    "fee_minor",
];

type Stored = (
    i64,
    i64,
    i64,
    i64,
    i64,
    i64,
    Option<i64>,
    Option<i64>,
    Option<String>,
    Option<i64>,
);

/// What a fill did. A side that already holds a leg or a transaction already on another
/// transfer cannot be filled, so both cases report themselves instead of overwriting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Filled {
    Filled,
    SideTaken,
    LegTaken,
}

pub struct Transfers;

impl Transfers {
    /// Every live transfer that occurred first, oldest first.
    pub async fn list(&self) -> laravel::Result<Vec<Transfer>> {
        let rows = db::table("transfer")
            .select(COLUMNS)
            .filter(col("deleted_at").is_null())
            .order_by("occurred_at")
            .order_by("id")
            .get::<Stored>()
            .await?;

        self.assemble(rows).await
    }

    pub async fn find(&self, id: i64) -> laravel::Result<Option<Transfer>> {
        let row = db::table("transfer")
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

    /// Records the transfer and a leg for every side that is known now; a pending side has no
    /// leg until it is filled.
    pub async fn create(&self, transfer: &NewTransfer) -> laravel::Result<Transfer> {
        let (id, source_leg, dest_leg) = db::transaction(async |_| {
            let id = db::table("transfer")
                .insert_get_id(
                    values! {
                        occurred_at: day_to_unix(transfer.occurred_at),
                        source_account_id: transfer.source_account_id,
                        dest_account_id: transfer.dest_account_id,
                        source_amount_minor: transfer.source_amount_minor,
                        dest_amount_minor: transfer.amount(Side::Destination),
                        rate: transfer.rate.clone(),
                        fee_minor: transfer.fee_minor,
                        created_at: db::raw!("CURRENT_TIMESTAMP"),
                        updated_at: db::raw!("CURRENT_TIMESTAMP")
                    },
                    "id",
                )
                .await?;

            let mut source_leg = None;
            let mut dest_leg = None;

            for side in transfer.recorded_sides() {
                let leg = transfer.leg(side);
                let leg_id = db::table("transaction")
                    .insert_get_id(
                        values! {
                            transaction_type: TransactionType::Transfer.as_str(),
                            amount_minor: leg.amount_minor,
                            occurred_at: day_to_unix(transfer.occurred_at),
                            account_id: leg.account_id,
                            created_at: db::raw!("CURRENT_TIMESTAMP"),
                            updated_at: db::raw!("CURRENT_TIMESTAMP")
                        },
                        "id",
                    )
                    .await?;

                let leg_row = Transaction {
                    id: leg_id,
                    transaction_type: TransactionType::Transfer,
                    amount_minor: leg.amount_minor,
                    occurred_at: transfer.occurred_at,
                    account_id: leg.account_id,
                    category_id: None,
                    note: None,
                    merchant_id: None,
                    splits: Vec::new(),
                    source: None,
                };

                match side {
                    Side::Source => source_leg = Some(leg_row),
                    Side::Destination => dest_leg = Some(leg_row),
                }

                set_leg(id, side, leg_id).await?;
            }

            Ok((id, source_leg, dest_leg))
        })
        .await?;

        Ok(Transfer {
            id,
            occurred_at: transfer.occurred_at,
            source_account_id: transfer.source_account_id,
            dest_account_id: transfer.dest_account_id,
            source_amount_minor: transfer.source_amount_minor,
            dest_amount_minor: transfer.amount(Side::Destination),
            source_leg,
            dest_leg,
            rate: transfer.rate.clone(),
            fee_minor: transfer.fee_minor,
        })
    }

    /// Links the pending side to a stored transaction and makes that row a transfer leg: a
    /// transfer has no category, so the row loses its split lines and stops counting as
    /// spending (ADR-0002). The check and both writes share one SQLite transaction, so a
    /// counterpart that arrived at the same moment cannot become a leg twice.
    pub async fn fill(&self, id: i64, side: Side, transaction_id: i64) -> laravel::Result<Filled> {
        db::transaction(async |_| {
            if self.linked(transaction_id).await? {
                return Ok(Filled::LegTaken);
            }

            if !set_leg(id, side, transaction_id).await? {
                return Ok(Filled::SideTaken);
            }

            let no_category: Option<i64> = None;

            db::table("transaction")
                .filter(col("id").eq(transaction_id))
                .update(values! {
                    transaction_type: TransactionType::Transfer.as_str(),
                    category_id: no_category,
                    updated_at: db::raw!("CURRENT_TIMESTAMP")
                })
                .await?;
            db::table("split")
                .filter(col("transaction_id").eq(transaction_id))
                .delete()
                .await?;

            Ok(Filled::Filled)
        })
        .await
    }

    /// Whether a transaction already sits on a transfer, so it cannot be matched again.
    pub async fn linked(&self, transaction_id: i64) -> laravel::Result<bool> {
        if db::table("transfer")
            .filter(col("tx_id_source").eq(transaction_id))
            .exists()
            .await?
        {
            return Ok(true);
        }

        db::table("transfer")
            .filter(col("tx_id_dest").eq(transaction_id))
            .exists()
            .await
    }

    /// The live transactions that could be the pending leg: the same account, amount and date,
    /// typed the way money moves on that side, and not already on a transfer. The caller
    /// decides which one to use.
    pub async fn candidates(
        &self,
        account_id: i64,
        amount_minor: i64,
        day: NaiveDate,
        side: Side,
    ) -> laravel::Result<Vec<i64>> {
        let rows = db::table("transaction")
            .select(["id"])
            .filter(col("deleted_at").is_null())
            .filter(col("account_id").eq(account_id))
            .filter(col("amount_minor").eq(amount_minor))
            .filter(col("occurred_at").eq(day_to_unix(day)))
            .filter(col("transaction_type").ne(side.contradicting_type().as_str()))
            .order_by("id")
            .get::<i64>()
            .await?;

        let mut candidates = Vec::new();
        for id in rows {
            if !self.linked(id).await? {
                candidates.push(id);
            }
        }

        Ok(candidates)
    }

    /// Loads the legs of `rows` in one query and attaches them, so a list stays two queries
    /// whatever its length.
    async fn assemble(&self, rows: Vec<Stored>) -> laravel::Result<Vec<Transfer>> {
        let leg_ids: Vec<i64> = rows
            .iter()
            .flat_map(|row| [row.6, row.7])
            .flatten()
            .collect();
        let legs: HashMap<i64, Transaction> = Transactions
            .find_many(&leg_ids)
            .await?
            .into_iter()
            .map(|transaction| (transaction.id, transaction))
            .collect();

        rows.into_iter()
            .map(|row| {
                let (_, _, _, _, _, _, tx_id_source, tx_id_dest, _, _) = row;

                stored(
                    row,
                    tx_id_source.and_then(|id| legs.get(&id).cloned()),
                    tx_id_dest.and_then(|id| legs.get(&id).cloned()),
                )
            })
            .collect::<Result<Vec<_>>>()
            .map_err(Into::into)
    }
}

/// Links one side of a transfer row to the transaction that records it, and reports whether
/// the side still waited for a leg, so a second fill cannot replace the link.
async fn set_leg(id: i64, side: Side, leg_id: i64) -> laravel::Result<bool> {
    let changed = match side {
        Side::Source => {
            db::table("transfer")
                .filter(col("id").eq(id))
                .filter(col("tx_id_source").is_null())
                .update(values! {
                    tx_id_source: Some(leg_id),
                    updated_at: db::raw!("CURRENT_TIMESTAMP")
                })
                .await?
        }
        Side::Destination => {
            db::table("transfer")
                .filter(col("id").eq(id))
                .filter(col("tx_id_dest").is_null())
                .update(values! {
                    tx_id_dest: Some(leg_id),
                    updated_at: db::raw!("CURRENT_TIMESTAMP")
                })
                .await?
        }
    };

    Ok(changed > 0)
}

/// A row as a domain transfer. A timestamp this version cannot read is refused instead of
/// served, so a hand-edited database cannot answer with an unreadable entry.
fn stored(
    row: Stored,
    source_leg: Option<Transaction>,
    dest_leg: Option<Transaction>,
) -> Result<Transfer> {
    let (
        id,
        occurred_at,
        source_account_id,
        dest_account_id,
        source_amount_minor,
        dest_amount_minor,
        _,
        _,
        rate,
        fee_minor,
    ) = row;

    for (field, amount) in [
        ("source_amount_minor", source_amount_minor),
        ("dest_amount_minor", dest_amount_minor),
    ] {
        if amount <= 0 {
            return Err(Violation::new(
                field,
                "A transfer amount is positive minor units; the side gives its direction.",
            )
            .into());
        }
    }

    Ok(Transfer {
        id,
        occurred_at: day_from_unix(occurred_at, "occurred_at")?,
        source_account_id,
        dest_account_id,
        source_amount_minor,
        dest_amount_minor,
        source_leg,
        dest_leg,
        rate,
        fee_minor,
    })
}
