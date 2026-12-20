//! SQLite persistence: the connection settings every connection opens with, and later
//! the repositories that implement `core`'s ports.
//!
//! The schema and repositories land with the domain tickets. This crate owns the SQLite
//! URL so the pragmas are set in exactly one place.

use std::path::Path;

pub mod accounts;
pub mod budgets;
pub mod categories;
pub mod config;
pub mod merchants;
pub mod transactions;
pub mod transfers;
pub mod webhooks;

/// The pragmas every connection opens with: WAL so reads continue during a write, a 5 s
/// busy timeout, and `synchronous=FULL` so a crash loses no committed transaction.
pub const PRAGMAS: &str = "journal_mode=wal&busy_timeout=5000&synchronous=full";

/// The `DATABASE_URL` the `sqlite` driver reads. The path comes from `config.toml`
/// (ADR-0010); `mode=rwc` creates the file on first use. The end-to-end suite asserts the
/// resulting pragmas on a real connection.
pub fn database_url(path: &Path) -> String {
    format!("sqlite://{}?mode=rwc&{PRAGMAS}", path.display())
}
