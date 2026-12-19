//! Backup snapshots (ADR-0005): every run writes one `VACUUM INTO` file, and a backup
//! directory keeps the last `backup_retention_days` worth of them.

use std::time::{Duration, SystemTime};

/// The name every snapshot this app writes starts with.
const PREFIX: &str = "penny-pilot-";
/// The name every snapshot this app writes ends with.
const SUFFIX: &str = ".sqlite";
/// A snapshot being written carries this after its name.
const STAGING: &str = ".part";

/// A file already in a backup directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stored {
    pub name: String,
    pub modified: SystemTime,
}

/// The snapshot a run at the UTC `stamp` (`YYYYMMDDTHHMMSSZ`) writes.
pub fn snapshot_name(stamp: &str) -> String {
    format!("{PREFIX}{stamp}{SUFFIX}")
}

/// The name a snapshot is staged under before it is published. The run id keeps two
/// runs started in the same second from writing one file.
pub fn staging_name(name: &str, run: u32) -> String {
    format!("{name}.{run}{STAGING}")
}

/// Whether `name` is a snapshot this app wrote. A file another program put in the
/// directory is never pruned.
pub fn is_snapshot(name: &str) -> bool {
    let Some(stamp) = name
        .strip_prefix(PREFIX)
        .and_then(|rest| rest.strip_suffix(SUFFIX))
    else {
        return false;
    };

    // `YYYYMMDDTHHMMSSZ`: 8 digits, `T`, 6 digits, `Z`.
    let bytes = stamp.as_bytes();
    bytes.len() == 16
        && bytes[8] == b'T'
        && bytes[15] == b'Z'
        && bytes[..8].iter().all(u8::is_ascii_digit)
        && bytes[9..15].iter().all(u8::is_ascii_digit)
}

/// Whether `name` is a snapshot that was being written when the run stopped. A crash
/// leaves one behind, so pruning removes it too.
pub fn is_staging(name: &str) -> bool {
    let Some(staged) = name.strip_suffix(STAGING) else {
        return false;
    };

    if is_snapshot(staged) {
        return true;
    }

    staged.rsplit_once('.').is_some_and(|(snapshot, run)| {
        !run.is_empty() && run.bytes().all(|byte| byte.is_ascii_digit()) && is_snapshot(snapshot)
    })
}

/// The files in `stored` that are older than `retention_days` and may be removed. Files
/// this app did not write are never included.
pub fn expired(stored: &[Stored], now: SystemTime, retention_days: u32) -> Vec<String> {
    let retention = Duration::from_secs(u64::from(retention_days) * 24 * 60 * 60);

    // limit: the age is the file's mtime, so a copy that keeps mtimes (`cp -p`, `rsync -a`)
    // restarts retention; revisit once snapshots move between machines.
    stored
        .iter()
        .filter(|entry| is_snapshot(&entry.name) || is_staging(&entry.name))
        .filter(|entry| {
            now.duration_since(entry.modified)
                .is_ok_and(|age| age > retention)
        })
        .map(|entry| entry.name.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An instant `seconds` away from a fixed point, so a test never depends on the
    /// machine's clock.
    fn at(seconds: i64) -> SystemTime {
        let offset = seconds.unsigned_abs();

        if seconds < 0 {
            SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000 - offset)
        } else {
            SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000 + offset)
        }
    }

    fn stored(name: &str, modified: SystemTime) -> Stored {
        Stored {
            name: name.to_owned(),
            modified,
        }
    }

    #[test]
    fn a_snapshot_is_named_after_its_utc_stamp() {
        assert_eq!(
            snapshot_name("20261219T145008Z"),
            "penny-pilot-20261219T145008Z.sqlite"
        );
        assert!(is_snapshot("penny-pilot-20261219T145008Z.sqlite"));
    }

    #[test]
    fn a_foreign_file_is_not_a_snapshot() {
        for name in [
            "penny-pilot.sqlite",
            "penny-pilot-20261219.sqlite",
            "penny-pilot-20261219T145008Z.sqlite.part",
            "penny-pilot-20261219T14500XZ.sqlite",
            "notes.sqlite",
            "",
        ] {
            assert!(!is_snapshot(name), "{name}");
        }
    }

    #[test]
    fn a_staged_snapshot_is_recognized_as_ours() {
        assert_eq!(
            staging_name("penny-pilot-20261219T145008Z.sqlite", 42),
            "penny-pilot-20261219T145008Z.sqlite.42.part"
        );
        assert!(is_staging("penny-pilot-20261219T145008Z.sqlite.42.part"));
        assert!(is_staging("penny-pilot-20261219T145008Z.sqlite.part"));
        assert!(!is_staging("penny-pilot-20261219T145008Z.sqlite"));
        assert!(!is_staging("penny-pilot-20261219T145008Z.sqlite.x.part"));
        assert!(!is_staging("notes.txt.42.part"));
    }

    #[test]
    fn a_snapshot_older_than_the_retention_expires() {
        let now = at(0);
        let stored = [
            stored("penny-pilot-20261118T000000Z.sqlite", at(-31 * 86_400)),
            stored("penny-pilot-20261120T000000Z.sqlite", at(-29 * 86_400)),
        ];

        assert_eq!(
            expired(&stored, now, 30),
            ["penny-pilot-20261118T000000Z.sqlite"]
        );
    }

    #[test]
    fn pruning_leaves_foreign_files_and_fresh_partial_copies_alone() {
        let now = at(0);
        let stored = [
            stored("notes.txt", at(-90 * 86_400)),
            stored(
                "penny-pilot-20261118T000000Z.sqlite.42.part",
                at(-90 * 86_400),
            ),
            stored("penny-pilot-20261219T000000Z.sqlite.42.part", at(-60)),
        ];

        assert_eq!(
            expired(&stored, now, 30),
            ["penny-pilot-20261118T000000Z.sqlite.42.part"]
        );
    }

    #[test]
    fn a_file_with_a_future_modification_time_is_kept() {
        let stored = [stored("penny-pilot-20261220T000000Z.sqlite", at(60))];

        assert!(expired(&stored, at(0), 30).is_empty());
    }
}
