//! SQLite persistence: the connection settings every connection opens with, and later
//! the repositories that implement `core`'s ports.
//!
//! The schema and repositories land with the domain tickets. This crate owns the SQLite
//! URL so the pragmas are set in exactly one place.

use std::path::Path;

use chrono::{DateTime, NaiveDate};
use penny_pilot_core::Violation;

pub mod accounts;
pub mod alerts;
pub mod approvals;
pub mod budgets;
pub mod categories;
pub mod config;
pub mod idempotency;
pub mod merchants;
pub mod scheduled;
pub mod transactions;
pub mod transfers;
pub mod webhooks;

/// The pragmas every connection opens with: WAL so reads continue during a write, a 5 s
/// busy timeout, and `synchronous=FULL` so a crash loses no committed transaction.
pub const PRAGMAS: &str = "journal_mode=wal&busy_timeout=5000&synchronous=full";

/// A calendar day as the Unix timestamp of its UTC midnight, so the date columns compare as
/// integers (spec #25).
pub(crate) fn day_to_unix(day: NaiveDate) -> i64 {
    day.and_hms_opt(0, 0, 0)
        .expect("every date has a midnight")
        .and_utc()
        .timestamp()
}

/// The day a stored Unix timestamp names, keyed by the field the column belongs to. A timestamp
/// this version cannot read is refused instead of served, so a hand-edited database cannot
/// answer with an unreadable date.
pub(crate) fn day_from_unix(seconds: i64, field: &'static str) -> Result<NaiveDate, Violation> {
    DateTime::<chrono::Utc>::from_timestamp(seconds, 0)
        .map(|at| at.date_naive())
        .ok_or_else(|| Violation::new(field, format!("`{seconds}` is not a Unix timestamp.")))
}

/// The `DATABASE_URL` the `sqlite` driver reads. The path comes from `config.toml`
/// (ADR-0010); `mode=rwc` creates the file on first use. The end-to-end suite asserts the
/// resulting pragmas on a real connection.
pub fn database_url(path: &Path) -> String {
    format!("sqlite://{}?mode=rwc&{PRAGMAS}", path.display())
}
