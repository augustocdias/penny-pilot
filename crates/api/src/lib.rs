//! Transport data-transfer objects shared by the server and the typed client.
//!
//! A DTO appears here only where the wire shape differs from a `core` type; otherwise the
//! core type is derived or re-exported (ADR-0013). `/health` answers with the framework's
//! own response and needs no DTO.

use penny_pilot_core::ask::{Data, Query};
use serde::{Deserialize, Serialize};

/// `GET /api/discovery`: what a client must expect from this server (ADR-0009).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Discovery {
    /// The auth mode: `none`, `single` or `multi`. v1 only serves `none`.
    pub auth_mode: String,
}

/// `POST /api/ask`: the query the reasoning model wrote, its wording, and the data the app
/// counted for it (spec #25).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AskReply {
    pub query: Query,
    pub answer: String,
    pub data: Data,
}
