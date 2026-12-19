//! The gpui desktop shell: it connects to the server and navigates the app's screens
//! (ADR-0004, ADR-0013). Every screen is a stub until its own ticket fills it in.

pub mod config;
pub mod screens;
pub mod shell;
pub mod ui;

pub use config::ConnectionConfig;
pub use screens::Screen;
pub use shell::{Connection, Shell};
