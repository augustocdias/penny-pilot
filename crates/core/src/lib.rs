//! Penny Pilot's domain: entities, rules, and the ports that external I/O implements.
//!
//! `core` performs no I/O and depends on no other crate in the workspace (ADR-0013).

pub mod accounts;
pub mod actor;
pub mod agent;
pub mod alerts;
pub mod approvals;
pub mod ask;
pub mod backup;
pub mod budgets;
pub mod categories;
pub mod config;
pub mod insights;
pub mod merchants;
pub(crate) mod name;
pub mod onboarding;
pub mod ports;
pub mod scheduled;
pub mod secret;
pub mod spend;
pub mod transactions;
pub mod transfers;
pub mod webhooks;

pub use actor::Actor;
pub use secret::Secret;

/// A domain failure. Transport layers map it to their own error type.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Nothing is configured to answer, so the caller parks its work (ADR-0007).
    #[error("no model provider is configured")]
    ModelNotConfigured,
    /// An external system could not be reached.
    #[error("{0}")]
    Backend(String),
    /// The input breaks a domain rule.
    #[error("{0}")]
    Invalid(String),
}

/// A rule a request breaks, named by the request field it belongs to, so the transport can
/// answer 422 with that field keyed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct Violation {
    pub field: &'static str,
    pub message: String,
}

impl Violation {
    pub fn new(field: &'static str, message: impl Into<String>) -> Self {
        Self {
            field,
            message: message.into(),
        }
    }
}

impl From<Violation> for Error {
    fn from(violation: Violation) -> Self {
        Self::Invalid(violation.message)
    }
}

pub type Result<T> = std::result::Result<T, Error>;
