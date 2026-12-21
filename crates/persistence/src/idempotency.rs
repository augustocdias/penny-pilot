//! What a replay of one MCP tool call answered (ADR-0011): the client key an agent sent and the
//! result the first call returned, so a repeated request never writes twice.

use laravel::db::{self, col};

pub struct Idempotency;

impl Idempotency {
    /// The result the same tool answered for this client key, if it already ran.
    pub async fn find(&self, tool: &str, client_key: &str) -> laravel::Result<Option<String>> {
        let row = db::table("idempotency_key")
            .select(["result"])
            .filter(col("tool").eq(tool))
            .filter(col("client_key").eq(client_key))
            .first::<String>()
            .await?;

        Ok(row)
    }

    /// Stores the result under the key. A key already stored keeps its first result, so two
    /// concurrent replays cannot overwrite what the first call answered.
    ///
    /// limit: a client key is kept for the life of the database, so an agent must never reuse one
    /// for a different write; revisit when the table needs a retention window.
    pub async fn save(
        &self,
        tool: &str,
        client_key: &str,
        result: &str,
        created_at: i64,
    ) -> laravel::Result<()> {
        db::query!(
            "INSERT INTO idempotency_key (tool, client_key, result, created_at) \
             VALUES ({tool}, {client_key}, {result}, {created_at}) \
             ON CONFLICT (tool, client_key) DO NOTHING"
        )
        .statement()
        .await?;

        Ok(())
    }
}
