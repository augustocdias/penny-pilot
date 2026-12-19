//! The `backup` command: one `VACUUM INTO` snapshot of the whole database, written into
//! the local backup directory (ADR-0005).

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use laravel::console::{Console, clap};
use laravel::container::Inject;
use laravel::db;
use laravel::time::Dates;
use penny_pilot_adapters::backup::LocalBackend;
use penny_pilot_core::backup;

use crate::bootstrap::AppConfig;

/// The UTC stamp a snapshot is named after.
const STAMP: &str = "%Y%m%dT%H%M%SZ";

/// Snapshot the database into the local backup directory.
#[derive(clap::Parser)]
#[command(name = "backup")]
pub struct Backup;

#[laravel::console::command]
impl Backup {
    async fn handle(self, console: &mut Console, config: Inject<AppConfig>) -> laravel::Result<()> {
        let written = run(&config).await?;

        console.success(format!("Snapshot written to {}", written.display()));

        Ok(())
    }
}

/// Writes one snapshot and returns the file the backend published. The daily schedule and
/// the end-to-end suite both run this.
pub async fn run(config: &AppConfig) -> laravel::Result<PathBuf> {
    let name = backup::snapshot_name(&laravel::now().format(STAMP).to_string());
    let backend = LocalBackend::new(config.backup_dir());
    let staged = backend.stage(&name)?;
    let staged = staged.display().to_string();

    // `VACUUM INTO` writes a complete database without the WAL, so the snapshot is one
    // consistent file even while the server keeps writing.
    if let Err(error) = db::query!("VACUUM INTO {staged}").statement().await {
        // A failed snapshot leaves a partial file behind; remove it rather than keep a
        // copy of the database around until pruning reaches it.
        let _ = std::fs::remove_file(&staged);
        return Err(error);
    }

    let written = backend.publish(Path::new(&staged), &name)?;
    backend.prune(SystemTime::now(), config.app.backup_retention_days)?;

    Ok(written)
}
