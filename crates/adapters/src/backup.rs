//! The local backup backend: a directory that receives every snapshot (ADR-0005).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use penny_pilot_core::backup::{self, Stored};

/// A backup directory. A snapshot is staged beside its final name and published with a
/// rename, so a reader never sees a half-written file.
pub struct LocalBackend {
    dir: PathBuf,
}

impl LocalBackend {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// The path to run `VACUUM INTO` at for `name`. A crash leaves the staged file for
    /// pruning to remove.
    ///
    /// limit: the staged name carries the process id, so two runs inside one process in
    /// the same second would share it; every scheduled run starts its own process.
    pub fn stage(&self, name: &str) -> io::Result<PathBuf> {
        fs::create_dir_all(&self.dir)?;

        Ok(self
            .dir
            .join(backup::staging_name(name, std::process::id())))
    }

    /// Publishes a staged snapshot under `name` and returns its path.
    pub fn publish(&self, staged: &Path, name: &str) -> io::Result<PathBuf> {
        let target = self.dir.join(name);
        fs::rename(staged, &target)?;

        Ok(target)
    }

    /// Removes the snapshots older than `retention_days` and returns their names.
    pub fn prune(&self, now: SystemTime, retention_days: u32) -> io::Result<Vec<String>> {
        let mut stored = Vec::new();

        for entry in fs::read_dir(&self.dir)? {
            let entry = entry?;

            // A directory or a link in the backup directory is not ours to remove.
            if !entry.file_type()?.is_file() {
                continue;
            }

            stored.push(Stored {
                name: entry.file_name().to_string_lossy().into_owned(),
                modified: entry.metadata()?.modified()?,
            });
        }

        let mut removed = Vec::new();
        for name in backup::expired(&stored, now, retention_days) {
            // Another run may have removed the file since the listing.
            match fs::remove_file(self.dir.join(&name)) {
                Ok(()) => removed.push(name),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }

        Ok(removed)
    }
}
