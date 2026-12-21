//! Pending approvals (ADR-0011): a `confirm`-level agent operation is stored with its operation,
//! its parameters, an id and a 24-hour expiry, and runs only after a human approves it. The agent
//! retries with the id; an approval nobody decided is cancelled once the window closes.

/// How long a `confirm` operation waits for a human before it is cancelled (ADR-0011).
pub const TTL_SECONDS: i64 = 24 * 60 * 60;

/// When an approval opened at `now` stops waiting.
pub fn expires_at(now: i64) -> i64 {
    now + TTL_SECONDS
}

/// What a human decided about a pending approval.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Approved,
    Denied,
}

impl Decision {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Approved => "approved",
            Self::Denied => "denied",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "approved" => Some(Self::Approved),
            "denied" => Some(Self::Denied),
            _ => None,
        }
    }
}

/// Where an approval stands at a given moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalState {
    /// Waiting for a human.
    Pending,
    /// A human approved it; the agent's retry runs it.
    Approved,
    /// A human denied it; it never runs.
    Denied,
    /// The window closed before anybody decided; it never runs.
    Expired,
}

impl ApprovalState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Approved => "approved",
            Self::Denied => "denied",
            Self::Expired => "expired",
        }
    }
}

/// A stored request for a human to approve one agent operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Approval {
    pub id: i64,
    pub operation: String,
    /// The JSON arguments the operation runs with, stored as they were proposed.
    pub parameters: String,
    /// The client key that proposed it, so a duplicate request reuses this approval.
    pub idempotency_key: Option<String>,
    pub decision: Option<Decision>,
    /// The JSON result of the run, so a retry answers what the first run answered.
    pub result: Option<String>,
    pub created_at: i64,
    pub expires_at: i64,
}

impl Approval {
    pub fn state(&self, now: i64) -> ApprovalState {
        match self.decision {
            Some(Decision::Approved) => ApprovalState::Approved,
            Some(Decision::Denied) => ApprovalState::Denied,
            None if now >= self.expires_at => ApprovalState::Expired,
            None => ApprovalState::Pending,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approval(expires_at: i64) -> Approval {
        Approval {
            id: 1,
            operation: "transfers.create".to_owned(),
            parameters: "{}".to_owned(),
            idempotency_key: None,
            decision: None,
            result: None,
            created_at: 1_000,
            expires_at,
        }
    }

    #[test]
    fn an_approval_waits_a_day_and_then_expires() {
        assert_eq!(expires_at(1_000), 1_000 + 86_400);
        assert_eq!(approval(87_400).state(87_399), ApprovalState::Pending);
        assert_eq!(approval(87_400).state(87_400), ApprovalState::Expired);
    }

    #[test]
    fn a_decision_outranks_the_window() {
        let mut decided = approval(87_400);
        decided.decision = Some(Decision::Approved);
        assert_eq!(decided.state(1_000_000), ApprovalState::Approved);

        decided.decision = Some(Decision::Denied);
        assert_eq!(decided.state(1_000_000), ApprovalState::Denied);
    }
}
