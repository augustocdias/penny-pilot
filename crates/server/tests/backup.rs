//! End-to-end backup: the snapshot command, retention and the documented manual restore,
//! through the booted application and a real temporary SQLite file (ADR-0005, ADR-0014).

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use laravel::Application;
use laravel::db;
use laravel::testing::prelude::*;
use penny_pilot_adapters::fake::FakeSecretStore;
use penny_pilot_adapters::model::Models;
use penny_pilot_core::ports::SecretStore;
use penny_pilot_server::backup;
use penny_pilot_server::bootstrap::{AppConfig, configure_with};

const CONFIG: &str = r#"
[app]
bind = "127.0.0.1:8787"
database_path = "DATABASE_PATH"
backup_dir = "BACKUP_DIR"

[model]
provider = "none"
"#;

fn boot() -> Application {
    // Leaked on purpose: the application and its SQLite file outlive this call.
    let dir = tempfile::tempdir().expect("a temp dir").keep();
    let database = dir.join("penny-pilot.sqlite");
    let config_path = dir.join("config.toml");
    let toml = CONFIG
        .replace("DATABASE_PATH", &database.display().to_string())
        .replace("BACKUP_DIR", &dir.join("backups").display().to_string());
    std::fs::write(&config_path, toml).expect("the config file");

    let config = AppConfig::load(Some(&config_path)).expect("the configuration loads");
    let secrets: Arc<dyn SecretStore> = FakeSecretStore::with("unused_api_key", "unused");

    // No `refresh_database`: its per-test transaction forbids `VACUUM`, and the temp file
    // already isolates each test.
    configure_with(config, Models::default(), secrets, &dir)
        .expect("the application builds")
        .for_testing(&dir)
        .create()
}

/// The files in a backup directory, sorted.
fn files(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .expect("a backup directory")
        .map(|entry| {
            entry
                .expect("a directory entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();

    names.sort();
    names
}

/// Writes a file that was last modified `age` ago.
fn write_aged(path: &Path, age: Duration) {
    std::fs::write(path, b"not a database").expect("a file");
    let file = std::fs::File::options()
        .append(true)
        .open(path)
        .expect("the file");
    file.set_modified(SystemTime::now() - age)
        .expect("an old modification time");
}

#[laravel::test(app = boot)]
async fn backup_writes_one_consistent_snapshot(app: Application) -> laravel::Result<()> {
    db::migrate().await?;

    let config = app.resolve::<AppConfig>().await;

    app.command("backup")
        .await
        .assert_successful()
        .assert_error_output_contains("Snapshot written to");

    let names = files(&config.backup_dir());
    assert_eq!(names.len(), 1, "{names:?}");

    let written = config.backup_dir().join(&names[0]);
    let header = std::fs::read(&written).expect("the snapshot");

    assert!(
        header.starts_with(b"SQLite format 3\0"),
        "a snapshot is a whole SQLite database"
    );

    Ok(())
}

#[laravel::test(app = boot)]
async fn retention_keeps_thirty_days_and_leaves_foreign_files_alone(
    app: Application,
) -> laravel::Result<()> {
    db::migrate().await?;

    let config = app.resolve::<AppConfig>().await;
    let dir = config.backup_dir();
    std::fs::create_dir_all(&dir).expect("the backup directory");

    write_aged(
        &dir.join("penny-pilot-20200101T000000Z.sqlite"),
        Duration::from_secs(31 * 24 * 60 * 60),
    );
    write_aged(
        &dir.join("penny-pilot-20200102T000000Z.sqlite"),
        Duration::from_secs(29 * 24 * 60 * 60),
    );
    write_aged(
        &dir.join("penny-pilot-20200103T000000Z.sqlite.part"),
        Duration::from_secs(31 * 24 * 60 * 60),
    );
    write_aged(
        &dir.join("notes.txt"),
        Duration::from_secs(400 * 24 * 60 * 60),
    );

    backup::run(&config).await?;

    let names = files(&dir);
    let kept = |name: &str| names.iter().any(|entry| entry == name);

    assert!(!kept("penny-pilot-20200101T000000Z.sqlite"), "{names:?}");
    assert!(
        kept("penny-pilot-20200102T000000Z.sqlite"),
        "a snapshot inside the retention stays: {names:?}"
    );
    assert!(
        !kept("penny-pilot-20200103T000000Z.sqlite.part"),
        "a stale partial copy is removed: {names:?}"
    );
    assert!(
        kept("notes.txt"),
        "a file this app did not write stays: {names:?}"
    );

    let snapshots = names
        .iter()
        .filter(|name| name.starts_with("penny-pilot-") && name.ends_with(".sqlite"))
        .count();
    assert_eq!(snapshots, 2, "the kept snapshot and this run's: {names:?}");

    Ok(())
}

#[laravel::test(app = boot)]
async fn the_scheduler_runs_the_backup_daily(app: Application) {
    let listed = app.command("schedule:list --json").await;
    listed.assert_successful();
    listed.assert_output_contains("app backup");
    listed.assert_output_contains("0 0 * * *");
}

#[laravel::test(app = boot)]
async fn restoring_a_snapshot_round_trips_the_data(app: Application) -> laravel::Result<()> {
    db::migrate().await?;

    let config = app.resolve::<AppConfig>().await;
    let before = db::query!("SELECT COUNT(*) FROM category")
        .scalar::<i64>()
        .await?
        .expect("a row count");

    let snapshot = backup::run(&config).await?;

    // The restore steps copy a snapshot over the database path while the server is
    // stopped. A second application on that copy stands in for the restarted server.
    let restored_dir = tempfile::tempdir().expect("a temp dir").keep();
    let restored_database = restored_dir.join("penny-pilot.sqlite");
    std::fs::copy(&snapshot, &restored_database).expect("the restored database");

    let mut restored_config = (*config).clone();
    restored_config.app.database_path = Some(restored_database);
    let secrets: Arc<dyn SecretStore> = FakeSecretStore::with("unused_api_key", "unused");
    let restored = configure_with(restored_config, Models::default(), secrets, &restored_dir)
        .expect("the application builds")
        .for_testing(&restored_dir)
        .create();

    let after = restored
        .scope(async || {
            db::query!("SELECT COUNT(*) FROM category")
                .scalar::<i64>()
                .await
        })
        .await?
        .expect("a row count");

    assert_eq!(after, before, "the restored database holds the same rows");
    assert_eq!(before, 9, "the seed categories the snapshot carries");

    Ok(())
}
