//! Transport data-transfer objects shared by the server and the typed client.
//!
//! A DTO appears here only where the wire shape differs from a `core` type; otherwise the
//! core type is derived or re-exported (ADR-0013). The first one lands with the accounts
//! API. `/health` answers with the framework's own response and needs no DTO.
