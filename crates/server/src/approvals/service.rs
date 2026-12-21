//! Approval queue use-cases shared by the HTTP endpoints and the MCP tools (ADR-0011). A decision
//! is only taken on an approval that is still waiting: a closed window or a second opinion is a
//! request error, so an operation somebody already refused never runs.

use chrono::Utc;
use penny_pilot_core::Violation;
use penny_pilot_core::approvals::{Approval, ApprovalState, Decision};
use penny_pilot_persistence::approvals::Approvals;
use serde_json::{Value, json};

use crate::error::ApiError;

/// Every approval with the state the current time gives it, newest first.
pub async fn list() -> laravel::Result<Vec<Value>> {
    let now = now();

    Ok(Approvals
        .list()
        .await?
        .iter()
        .map(|approval| view(approval, now))
        .collect())
}

/// Approves or denies a waiting operation and answers the stored approval.
pub async fn decide(id: i64, decision: Decision) -> Result<Value, ApiError> {
    let approval = Approvals.find(id).await?.ok_or(ApiError::Missing)?;

    match approval.state(now()) {
        ApprovalState::Pending => {}
        ApprovalState::Expired => {
            return Err(ApiError::invalid(Violation::new(
                "status",
                format!(
                    "Approval {id} expired at {} before anybody decided it; the agent must ask again.",
                    approval.expires_at
                ),
            )));
        }
        state => {
            return Err(ApiError::invalid(Violation::new(
                "status",
                format!(
                    "Approval {id} was already {}.",
                    match state {
                        ApprovalState::Approved => "approved",
                        ApprovalState::Denied => "denied",
                        ApprovalState::Pending | ApprovalState::Expired => unreachable!(),
                    }
                ),
            )));
        }
    }

    if !Approvals.decide(id, decision).await? {
        return Err(ApiError::invalid(Violation::new(
            "status",
            format!("Approval {id} was decided by another request."),
        )));
    }

    let decided = Approvals.find(id).await?.ok_or(ApiError::Missing)?;

    Ok(view(&decided, now()))
}

/// What a client reads about one approval: what the agent proposed, where it stands and what it
/// answered once it ran.
pub fn view(approval: &Approval, now: i64) -> Value {
    json!({
        "id": approval.id,
        "operation": approval.operation,
        "state": approval.state(now).as_str(),
        "parameters": parse(&approval.parameters),
        "result": approval.result.as_deref().map(parse),
        "created_at": approval.created_at,
        "expires_at": approval.expires_at,
    })
}

/// Reads a stored JSON payload, falling back to its text so a hand-edited row still answers.
pub fn parse(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.to_owned()))
}

/// The current time as Unix epoch seconds, the unit the approval table stores (ADR-0012).
pub fn now() -> i64 {
    Utc::now().timestamp()
}
