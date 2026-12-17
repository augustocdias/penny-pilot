//! The category repository: live rows as `core::categories::Category` (ADR-0013).

use laravel::db::{self, col, values};
use penny_pilot_core::categories::Category;

pub struct Categories;

impl Categories {
    /// Every live category, in creation order so seeds come before user additions.
    pub async fn list(&self) -> laravel::Result<Vec<Category>> {
        let rows = db::table("category")
            .select(["id", "name", "parent_id"])
            .filter(col("deleted_at").is_null())
            .order_by("id")
            .get::<(i64, String, Option<i64>)>()
            .await?;

        Ok(rows
            .into_iter()
            .map(|(id, name, parent_id)| Category::new(id, name, parent_id))
            .collect())
    }

    pub async fn find(&self, id: i64) -> laravel::Result<Option<Category>> {
        let row = db::table("category")
            .select(["id", "name", "parent_id"])
            .filter(col("id").eq(id))
            .filter(col("deleted_at").is_null())
            .first::<(i64, String, Option<i64>)>()
            .await?;

        Ok(row.map(|(id, name, parent_id)| Category::new(id, name, parent_id)))
    }

    pub async fn create(&self, name: &str, parent_id: Option<i64>) -> laravel::Result<i64> {
        db::table("category")
            .insert_get_id(
                values! {
                    name: name,
                    parent_id: parent_id,
                    created_at: db::raw!("CURRENT_TIMESTAMP"),
                    updated_at: db::raw!("CURRENT_TIMESTAMP")
                },
                "id",
            )
            .await
    }

    /// Renames or re-parents a live row. A soft-deleted row is left alone.
    pub async fn update(&self, id: i64, name: &str, parent_id: Option<i64>) -> laravel::Result<()> {
        db::table("category")
            .filter(col("id").eq(id))
            .filter(col("deleted_at").is_null())
            .update(values! {
                name: name,
                parent_id: parent_id,
                updated_at: db::raw!("CURRENT_TIMESTAMP")
            })
            .await?;

        Ok(())
    }

    /// Marks the row instead of removing it, so history that points at the category keeps
    /// resolving (spec #25).
    pub async fn soft_delete(&self, id: i64) -> laravel::Result<()> {
        db::query!(
            "UPDATE category SET deleted_at = CURRENT_TIMESTAMP, updated_at = CURRENT_TIMESTAMP \
             WHERE id = {id} AND deleted_at IS NULL"
        )
        .statement()
        .await?;

        Ok(())
    }
}
