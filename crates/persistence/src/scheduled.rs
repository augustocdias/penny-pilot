//! The scheduled transaction repository: live recurring rules as `core::scheduled::Rule`
//! (ADR-0013). A rule is only read to project upcoming spend; nothing here writes a
//! transaction, because a rule never posts (GLOSSARY: scheduled transaction).

use chrono::{Datelike, NaiveDate};
use laravel::db::{self, col, values};
use laravel_currency::Currency;
use penny_pilot_core::Violation;
use penny_pilot_core::scheduled::{Cadence, NewRule, Rule};

use crate::{day_from_unix, day_to_unix};

/// The columns every read names, in the order [`stored`] decodes them.
const COLUMNS: [&str; 8] = [
    "id",
    "category_id",
    "amount_minor",
    "currency",
    "cadence",
    "interval",
    "day_of_month",
    "next_date",
];

type Stored = (i64, i64, i64, String, String, i64, Option<i64>, i64);

pub struct ScheduledTransactions;

impl ScheduledTransactions {
    /// Every live rule, oldest first.
    pub async fn list(&self) -> laravel::Result<Vec<Rule>> {
        let rows = db::table("scheduled_tx")
            .select(COLUMNS)
            .filter(col("deleted_at").is_null())
            .order_by("id")
            .get::<Stored>()
            .await?;

        rows.into_iter().map(stored).collect()
    }

    pub async fn find(&self, id: i64) -> laravel::Result<Option<Rule>> {
        let row = db::table("scheduled_tx")
            .select(COLUMNS)
            .filter(col("id").eq(id))
            .filter(col("deleted_at").is_null())
            .first::<Stored>()
            .await?;

        row.map(stored).transpose()
    }

    /// Writes the rule and answers with the row it stored.
    pub async fn create(&self, rule: &NewRule) -> laravel::Result<Rule> {
        let id = db::table("scheduled_tx")
            .insert_get_id(
                values! {
                    category_id: rule.category_id,
                    amount_minor: rule.amount_minor,
                    currency: rule.currency.code(),
                    cadence: rule.cadence.as_str(),
                    interval: rule.interval,
                    day_of_month: rule.day_of_month.map(i64::from),
                    next_date: day_to_unix(rule.next_date),
                    created_at: db::raw!("CURRENT_TIMESTAMP"),
                    updated_at: db::raw!("CURRENT_TIMESTAMP")
                },
                "id",
            )
            .await?;

        Ok(rule.clone().into_rule(id))
    }

    /// Replaces the fields of a live rule and reports whether one changed, so the caller can
    /// answer 404. Advancing `next_date` here is how a logged payment stops being projected.
    pub async fn replace(&self, id: i64, rule: &NewRule) -> laravel::Result<bool> {
        let changed = db::table("scheduled_tx")
            .filter(col("id").eq(id))
            .filter(col("deleted_at").is_null())
            .update(values! {
                category_id: rule.category_id,
                amount_minor: rule.amount_minor,
                currency: rule.currency.code(),
                cadence: rule.cadence.as_str(),
                interval: rule.interval,
                day_of_month: rule.day_of_month.map(i64::from),
                next_date: day_to_unix(rule.next_date),
                updated_at: db::raw!("CURRENT_TIMESTAMP")
            })
            .await?;

        Ok(changed > 0)
    }

    /// Marks the rule instead of removing it, so a report that read it keeps resolving
    /// (spec #25).
    pub async fn soft_delete(&self, id: i64) -> laravel::Result<()> {
        db::query!(
            "UPDATE scheduled_tx SET deleted_at = CURRENT_TIMESTAMP, updated_at = CURRENT_TIMESTAMP \
             WHERE id = {id} AND deleted_at IS NULL"
        )
        .statement()
        .await?;

        Ok(())
    }
}

/// A row as a domain rule. A stored cadence, currency, day or date this version cannot read is
/// refused instead of served, so a hand-edited database cannot project on a rule nobody made.
/// A weekly rule's weekday comes from its next date, the column that holds it.
fn stored(row: Stored) -> laravel::Result<Rule> {
    let (id, category_id, amount_minor, currency, cadence, interval, day_of_month, next_date) = row;

    let next_date: NaiveDate = day_from_unix(next_date, "next_date")?;
    let cadence = Cadence::parse(&cadence)?;
    let day_of_month = day_of_month
        .map(|day| {
            u32::try_from(day).map_err(|_| {
                Violation::new(
                    "day_of_month",
                    "A stored day of the month is a day from 1 to 31.",
                )
            })
        })
        .transpose()?;

    Ok(NewRule {
        amount_minor,
        currency: Currency::of(&currency)
            .map_err(|error| Violation::new("currency", error.to_string()))?,
        category_id,
        cadence,
        interval,
        day_of_week: (cadence == Cadence::Weekly).then(|| next_date.weekday()),
        day_of_month,
        next_date,
    }
    .validate()?
    .into_rule(id))
}
