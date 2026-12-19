//! Penny Pilot's domain: entities, rules, and the ports that external I/O implements.
//!
//! `core` performs no I/O and depends on no other crate in the workspace (ADR-0013).

pub mod accounts;
pub mod actor;
pub mod backup;
pub mod categories;
pub mod ports;
pub mod secret;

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

pub type Result<T> = std::result::Result<T, Error>;
