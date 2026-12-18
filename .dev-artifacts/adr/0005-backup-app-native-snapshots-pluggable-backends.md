# Backup: app-native snapshots to pluggable backends

**Status:** accepted

Penny Pilot backs up with an app-native `backup` command that runs SQLite `VACUUM INTO` to produce one consistent snapshot of the whole database, then writes it to every configured backup backend. A backend is a pluggable destination; v1 ships only `local` (a directory), while Google Drive, S3 and iCloud are designed for and shipped later. Snapshots are not encrypted — cloud-storage security is the user's responsibility. Restore is a documented manual process against a snapshot file. Retention is configurable (default 30 days), and the backup runs daily on the Laravel Rust scheduler.

## Considered Options

- **Copy the `.sqlite` file (+ WAL checkpoint)** — rejected: copying a live WAL-mode file can silently drop recent committed transactions that have not been checkpointed.
- **One fixed local destination** — rejected: the user wants multiple backends (local, Google Drive, S3, iCloud).
- **Encrypt before upload** — deferred: keeps v1 simple and matches ADR-0003's "privacy is the user's choice" posture.
- **App-native `VACUUM INTO` + pluggable backends** — chosen.

## Consequences

- A backend interface with two shapes — filesystem sinks (local, iCloud) and upload sinks (S3, Google Drive) — so cloud backends drop in without rework.
- The schedule lives in source control (`#[schedule::tasks]`, `.daily()`); one launchd agent runs `schedule:run` on the minute to fire it. A `tick` is the zero-cron alternative but only fires while the server process is alive.
- No encryption in v1; adding it later would touch every upload backend.
