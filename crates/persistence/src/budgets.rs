//! The budget repository: stored rows as `core::budgets::Budget` (ADR-0013). A category holds
//! one target per month, so writing the same category and month again replaces it.

use laravel::db::{self, col};
use laravel_currency::Currency;
use penny_pilot_core::Violation;
use penny_pilot_core::budgets::{Budget, NewBudget, Period};

pub struct Budgets;

impl Budgets {
    /// Every target of `currency`, in creation order.
    pub async fn list(&self, currency: &str) -> laravel::Result<Vec<Budget>> {
        let rows = db::table("budget")
            .select(["category_id", "period", "amount_minor", "currency"])
            .filter(col("currency").eq(currency))
            .order_by("id")
            .get::<Stored>()
            .await?;

        rows.into_iter().map(stored).collect()
    }

    pub async fn find(&self, category_id: i64, period: &str) -> laravel::Result<Option<Budget>> {
        let row = db::table("budget")
            .select(["category_id", "period", "amount_minor", "currency"])
            .filter(col("category_id").eq(category_id))
            .filter(col("period").eq(period))
            .first::<Stored>()
            .await?;

        row.map(stored).transpose()
    }

    /// Writes the target, replacing the one stored for the same category and month, so the
    /// unique key never turns a second set into a failed write.
    pub async fn save(&self, budget: &NewBudget) -> laravel::Result<()> {
        let category_id = budget.category_id;
        let period = budget.period.as_key();
        let amount_minor = budget.amount_minor;
        let currency = budget.currency.code();

        db::query!(
            "INSERT INTO budget (category_id, period, amount_minor, currency, created_at, updated_at) \
             VALUES ({category_id}, {period}, {amount_minor}, {currency}, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP) \
             ON CONFLICT (category_id, period) DO UPDATE SET \
             amount_minor = excluded.amount_minor, currency = excluded.currency, \
             updated_at = CURRENT_TIMESTAMP"
        )
        .statement()
        .await?;

        Ok(())
    }

    /// Removes the target and reports whether one was stored, so the caller can answer 404.
    pub async fn delete(&self, category_id: i64, period: &str) -> laravel::Result<bool> {
        let deleted = db::table("budget")
            .filter(col("category_id").eq(category_id))
            .filter(col("period").eq(period))
            .delete()
            .await?;

        Ok(deleted > 0)
    }
}

type Stored = (i64, String, i64, String);

/// A row as a domain budget. A stored period or currency this version cannot read is refused
/// instead of served, so a hand-edited database cannot answer with an unusable target.
fn stored(row: Stored) -> laravel::Result<Budget> {
    let (category_id, period, amount_minor, currency) = row;

    Ok(NewBudget {
        category_id,
        period: Period::parse(&period)?,
        amount_minor,
        currency: Currency::of(&currency)
            .map_err(|error| Violation::new("currency", error.to_string()))?,
    }
    .validate()?
    .into_budget())
}
