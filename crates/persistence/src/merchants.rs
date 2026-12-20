//! The merchant repository: rows as `core::merchants` types (ADR-0013).

use laravel::db::{self, col, values};
use penny_pilot_core::merchants::{Merchant, Pattern, Rule};

pub struct Merchants;

impl Merchants {
    /// Every merchant, oldest first.
    pub async fn list(&self) -> laravel::Result<Vec<Merchant>> {
        let rows = db::table("merchant")
            .select(["id", "name"])
            .order_by("id")
            .get::<(i64, String)>()
            .await?;

        Ok(rows
            .into_iter()
            .map(|(id, name)| Merchant::new(id, name))
            .collect())
    }

    pub async fn find(&self, id: i64) -> laravel::Result<Option<Merchant>> {
        let row = db::table("merchant")
            .select(["id", "name"])
            .filter(col("id").eq(id))
            .first::<(i64, String)>()
            .await?;

        Ok(row.map(|(id, name)| Merchant::new(id, name)))
    }

    pub async fn create(&self, name: &str) -> laravel::Result<i64> {
        db::table("merchant")
            .insert_get_id(
                values! {
                    name: name,
                    created_at: db::raw!("CURRENT_TIMESTAMP"),
                    updated_at: db::raw!("CURRENT_TIMESTAMP")
                },
                "id",
            )
            .await
    }

    /// Every pattern, so one resolution reads the whole table.
    pub async fn all_patterns(&self) -> laravel::Result<Vec<Pattern>> {
        let rows = db::table("merchant_pattern")
            .select(["id", "merchant_id", "pattern"])
            .order_by("id")
            .get::<(i64, i64, String)>()
            .await?;

        Ok(rows
            .into_iter()
            .map(|(id, merchant_id, pattern)| Pattern::new(id, merchant_id, pattern))
            .collect())
    }

    pub async fn patterns(&self, merchant_id: i64) -> laravel::Result<Vec<Pattern>> {
        let rows = db::table("merchant_pattern")
            .select(["id", "merchant_id", "pattern"])
            .filter(col("merchant_id").eq(merchant_id))
            .order_by("id")
            .get::<(i64, i64, String)>()
            .await?;

        Ok(rows
            .into_iter()
            .map(|(id, merchant_id, pattern)| Pattern::new(id, merchant_id, pattern))
            .collect())
    }

    pub async fn create_pattern(&self, merchant_id: i64, pattern: &str) -> laravel::Result<i64> {
        db::table("merchant_pattern")
            .insert_get_id(
                values! {
                    merchant_id: merchant_id,
                    pattern: pattern,
                    created_at: db::raw!("CURRENT_TIMESTAMP"),
                    updated_at: db::raw!("CURRENT_TIMESTAMP")
                },
                "id",
            )
            .await
    }

    /// Rewrites one pattern in place and reports whether a row of this merchant changed.
    pub async fn update_pattern(
        &self,
        merchant_id: i64,
        id: i64,
        pattern: &str,
    ) -> laravel::Result<bool> {
        let changed = db::table("merchant_pattern")
            .filter(col("id").eq(id))
            .filter(col("merchant_id").eq(merchant_id))
            .update(values! {
                pattern: pattern,
                updated_at: db::raw!("CURRENT_TIMESTAMP")
            })
            .await?;

        Ok(changed > 0)
    }

    pub async fn rule(&self, merchant_id: i64) -> laravel::Result<Option<Rule>> {
        let row = db::table("merchant_rule")
            .select(["merchant_id", "category_id"])
            .filter(col("merchant_id").eq(merchant_id))
            .first::<(i64, i64)>()
            .await?;

        Ok(row.map(|(merchant_id, category_id)| Rule {
            merchant_id,
            category_id,
        }))
    }

    /// Stores the merchant's rule, replacing the category of an existing one.
    pub async fn save_rule(&self, merchant_id: i64, category_id: i64) -> laravel::Result<()> {
        db::transaction(async |_| {
            let changed = db::table("merchant_rule")
                .filter(col("merchant_id").eq(merchant_id))
                .update(values! {
                    category_id: category_id,
                    updated_at: db::raw!("CURRENT_TIMESTAMP")
                })
                .await?;

            if changed > 0 {
                return Ok(());
            }

            db::table("merchant_rule")
                .insert(values! {
                    merchant_id: merchant_id,
                    category_id: category_id,
                    created_at: db::raw!("CURRENT_TIMESTAMP"),
                    updated_at: db::raw!("CURRENT_TIMESTAMP")
                })
                .await?;

            Ok(())
        })
        .await
    }
}
