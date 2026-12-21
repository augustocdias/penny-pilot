//! The approval queue: `pending_approval` rows as `core::approvals::Approval` (ADR-0011). A row is
//! written when a `confirm`-level agent operation arrives, decided by a human, and filled with the
//! result of the run so a retry replays it.
//!
//! The spec's columns are `entity_type`, `entity_id` and `proposed`; the domain calls the first
//! the operation and the last its parameters (GLOSSARY.md), so the mapping lives here.

use laravel::db::{self, col, values};
use penny_pilot_core::approvals::{Approval, Decision, expires_at};

const COLUMNS: [&str; 8] = [
    "id",
    "entity_type",
    "proposed",
    "idempotency_key",
    "decision",
    "result",
    "created_at",
    "expires_at",
];

type Stored = (
    i64,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    i64,
    i64,
);

pub struct Approvals;

impl Approvals {
    /// Stores the operation an agent proposed and returns its id.
    pub async fn insert(
        &self,
        operation: &str,
        entity_id: Option<i64>,
        parameters: &str,
        idempotency_key: Option<&str>,
        created_at: i64,
        expires_at: i64,
    ) -> laravel::Result<i64> {
        let id = db::table("pending_approval")
            .insert_get_id(
                values! {
                    entity_type: operation,
                    entity_id: entity_id,
                    proposed: parameters,
                    idempotency_key: idempotency_key,
                    created_at: created_at,
                    expires_at: expires_at
                },
                "id",
            )
            .await?;

        Ok(id)
    }

    pub async fn find(&self, id: i64) -> laravel::Result<Option<Approval>> {
        let row = db::table("pending_approval")
            .select(COLUMNS)
            .filter(col("id").eq(id))
            .first::<Stored>()
            .await?;

        Ok(row.map(stored))
    }

    /// The approval one operation already queued under a client key, whether it still waits or
    /// was decided, so a repeated request reuses it.
    pub async fn find_by_key(
        &self,
        operation: &str,
        idempotency_key: &str,
    ) -> laravel::Result<Option<Approval>> {
        let row = db::table("pending_approval")
            .select(COLUMNS)
            .filter(col("entity_type").eq(operation))
            .filter(col("idempotency_key").eq(idempotency_key))
            .first::<Stored>()
            .await?;

        Ok(row.map(stored))
    }

    /// Every approval, newest first, so the review queue shows what waits and what was decided.
    pub async fn list(&self) -> laravel::Result<Vec<Approval>> {
        let rows = db::table("pending_approval")
            .select(COLUMNS)
            .order_by(col("id").desc())
            .get::<Stored>()
            .await?;

        Ok(rows.into_iter().map(stored).collect())
    }

    /// Records a human's decision and reports whether this call made it, so two clicks cannot
    /// decide one approval twice.
    pub async fn decide(&self, id: i64, decision: Decision) -> laravel::Result<bool> {
        let decided = db::table("pending_approval")
            .filter(col("id").eq(id))
            .filter(col("decision").is_null())
            .update(values! { decision: decision.as_str() })
            .await?;

        Ok(decided > 0)
    }

    /// Stores what the run answered, so the agent's next retry reads it instead of running again.
    pub async fn save_result(&self, id: i64, result: &str) -> laravel::Result<()> {
        db::table("pending_approval")
            .filter(col("id").eq(id))
            .update(values! { result: result })
            .await?;

        Ok(())
    }

    /// Puts an approval whose window closed back in the queue under its client key, so the same
    /// source event can be proposed again instead of being stuck behind a dead approval. A row
    /// somebody already decided is left alone, and the report says whether this call reopened it.
    pub async fn reopen(
        &self,
        id: i64,
        entity_id: Option<i64>,
        parameters: &str,
        now: i64,
    ) -> laravel::Result<bool> {
        let closes_at = expires_at(now);
        let reopened = db::table("pending_approval")
            .filter(col("id").eq(id))
            .filter(col("decision").is_null())
            .filter(col("expires_at").le(now))
            .update(values! {
                entity_id: entity_id,
                proposed: parameters,
                result: None::<String>,
                created_at: now,
                expires_at: closes_at
            })
            .await?;

        Ok(reopened > 0)
    }
}

fn stored(row: Stored) -> Approval {
    let (id, operation, parameters, idempotency_key, decision, result, created_at, expires_at) =
        row;

    Approval {
        id,
        operation,
        parameters,
        idempotency_key,
        decision: decision.as_deref().and_then(Decision::parse),
        result,
        created_at,
        expires_at,
    }
}
