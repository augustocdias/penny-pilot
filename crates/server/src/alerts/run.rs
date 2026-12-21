//! The `alerts:run` command: the conditions no request can trigger (spec #25). `schedule:run` fires
//! it daily beside the backup.

use laravel::console::{Console, clap};

use crate::alerts::service;

/// Fires the alerts a request does not: scheduled transactions due within the lead time.
#[derive(clap::Parser)]
#[command(name = "alerts:run")]
pub struct AlertsRun;

#[laravel::console::command]
impl AlertsRun {
    async fn handle(self, console: &mut Console) -> laravel::Result<()> {
        let fired = service::run(service::today()).await?;

        console.success(format!("{} alert(s) fired", fired.len()));

        Ok(())
    }
}
