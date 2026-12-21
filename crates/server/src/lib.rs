//! The Penny Pilot server: one binary whose `serve`, `queue:work`, `schedule:run` and
//! `backup` subcommands share the bootstrap (ADR-0013).

pub mod accounts;
pub mod alerts;
pub mod approvals;
pub mod ask;
pub mod auth;
pub mod backup;
pub mod bootstrap;
pub mod budgets;
pub mod categories;
pub mod config;
pub mod error;
pub mod insights;
pub mod mcp;
pub mod merchants;
pub mod onboarding;
pub mod routes;
pub mod scheduled;
pub mod transactions;
pub mod transfers;
pub mod webhooks;

laravel::db::migrations!(fn migrations = "database/migrations");

/// Boot from `config.toml` and the OS keychain.
pub fn configure() -> anyhow::Result<laravel::foundation::ApplicationBuilder> {
    bootstrap::configure()
}
