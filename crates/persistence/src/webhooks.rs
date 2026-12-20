//! The webhook repository: stored rows as `core::webhooks::Webhook` (ADR-0010). A webhook is its
//! URL alone; nothing secret is stored with it.

use laravel::db::{self, col, values};
use penny_pilot_core::webhooks::{NewWebhook, Webhook};

pub struct Webhooks;

impl Webhooks {
    /// Every stored webhook, in creation order.
    pub async fn list(&self) -> laravel::Result<Vec<Webhook>> {
        let rows = db::table("webhook")
            .select(["id", "url"])
            .order_by("id")
            .get::<(i64, String)>()
            .await?;

        Ok(rows
            .into_iter()
            .map(|(id, url)| Webhook { id, url })
            .collect())
    }

    pub async fn create(&self, webhook: &NewWebhook) -> laravel::Result<Webhook> {
        let id = db::table("webhook")
            .insert_get_id(
                values! {
                    url: webhook.url.as_str(),
                    created_at: db::raw!("CURRENT_TIMESTAMP"),
                    updated_at: db::raw!("CURRENT_TIMESTAMP")
                },
                "id",
            )
            .await?;

        Ok(webhook.clone().into_webhook(id))
    }

    /// Removes the webhook and reports whether one was stored, so the caller can answer 404.
    pub async fn delete(&self, id: i64) -> laravel::Result<bool> {
        let deleted = db::table("webhook")
            .filter(col("id").eq(id))
            .delete()
            .await?;

        Ok(deleted > 0)
    }
}
