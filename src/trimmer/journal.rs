//! The record of every change the trimmer has made.
//!
//! One JSON object per line, only ever appended to. A change is written
//! here, with the value before and the value after, before it is made, so
//! that a crash at any moment leaves a record undo can work from. The file
//! is kept in two folders; whichever copy holds more is the one read.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::value::Value;

/// The journal's file name in each folder.
pub const FILE: &str = "trimmer-journal.jsonl";

/// Which way a change went.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    /// The trimmer turned the item off.
    Apply,
    /// The trimmer put the item back.
    Revert,
}

/// One line of the journal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "record", rename_all = "snake_case")]
pub enum Record {
    /// A change to one catalog item.
    Change {
        item: String,
        action: Action,
        /// When, in UTC.
        time: String,
        before: Value,
        after: Value,
    },
    /// A System Restore point was made, or one recent enough already existed.
    RestorePoint { time: String, detail: String },
}

/// The journal, in memory and on disk.
#[derive(Debug)]
pub struct Journal {
    files: Vec<PathBuf>,
    records: Vec<Record>,
}

/// The records in `file`. Lines that cannot be read, such as one cut short
/// by a crash, are skipped.
fn read(file: &Path) -> Vec<Record> {
    fs::read_to_string(file)
        .map(|text| {
            text.lines()
                .filter_map(|line| serde_json::from_str(line).ok())
                .collect()
        })
        .unwrap_or_default()
}

impl Journal {
    /// Opens the journal kept in `folders`, reading the fullest copy.
    pub fn open(folders: &[PathBuf]) -> Journal {
        let files: Vec<PathBuf> = folders.iter().map(|folder| folder.join(FILE)).collect();
        let records = files
            .iter()
            .map(|file| read(file))
            .max_by_key(Vec::len)
            .unwrap_or_default();
        Journal { files, records }
    }

    /// The journal in the owner's data folders: the launcher's own folder
    /// and a second one under roaming app data.
    pub fn in_data_folders(data_dir: &Path) -> Journal {
        let mut folders = vec![data_dir.to_path_buf()];
        if let Some(roaming) = std::env::var_os("APPDATA") {
            folders.push(PathBuf::from(roaming).join("Tiddy"));
        }
        Journal::open(&folders)
    }

    pub fn records(&self) -> &[Record] {
        &self.records
    }

    /// Adds `record` to every copy. Fails only if no copy could be written.
    pub fn append(&mut self, record: Record) -> io::Result<()> {
        let line = serde_json::to_string(&record).map_err(io::Error::other)?;
        let mut written = false;
        let mut last_error = None;
        for file in &self.files {
            let result = file
                .parent()
                .map_or(Ok(()), fs::create_dir_all)
                .and_then(|()| OpenOptions::new().create(true).append(true).open(file))
                .and_then(|mut out| {
                    writeln!(out, "{line}")?;
                    out.sync_all()
                });
            match result {
                Ok(()) => written = true,
                Err(error) => last_error = Some(error),
            }
        }
        if written {
            self.records.push(record);
            Ok(())
        } else {
            Err(last_error.unwrap_or_else(|| io::Error::other("the journal has no file")))
        }
    }

    /// The items the trimmer has turned off and not put back, each with the
    /// value it had before the trimmer first touched it, in the order they
    /// were first changed.
    pub fn outstanding(&self) -> Vec<(&str, &Value)> {
        let mut open: Vec<(&str, &Value)> = Vec::new();
        for record in &self.records {
            let Record::Change {
                item,
                action,
                before,
                ..
            } = record
            else {
                continue;
            };
            let at = open.iter().position(|(id, _)| *id == item.as_str());
            match (action, at) {
                // Only the first apply holds the original; a second apply
                // on top of it must not replace it.
                (Action::Apply, None) => open.push((item.as_str(), before)),
                (Action::Revert, Some(at)) => {
                    open.remove(at);
                }
                _ => {}
            }
        }
        open
    }

    /// The value `item` had before the trimmer changed it, if a change is
    /// still in force.
    pub fn original(&self, item: &str) -> Option<&Value> {
        self.outstanding()
            .into_iter()
            .find(|(id, _)| *id == item)
            .map(|(_, value)| value)
    }

    /// Whether a restore point has been recorded.
    pub fn has_restore_point(&self) -> bool {
        self.records
            .iter()
            .any(|record| matches!(record, Record::RestorePoint { .. }))
    }
}

/// The date of day number `days` counted from 1970-01-01, as year, month
/// and day.
fn civil(days: i64) -> (i64, i64, i64) {
    // Howard Hinnant's days-to-civil algorithm.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let mp = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// `seconds` since 1970 as `2026-12-13T20:25:40Z`.
pub fn utc_text(seconds: u64) -> String {
    let (year, month, day) = civil((seconds / 86_400) as i64);
    let rest = seconds % 86_400;
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3_600,
        rest % 3_600 / 60,
        rest % 60
    )
}

/// The present time in UTC, as text.
pub fn now_text() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    utc_text(seconds)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(item: &str, action: Action, before: bool, after: bool) -> Record {
        Record::Change {
            item: item.to_owned(),
            action,
            time: "t".to_owned(),
            before: Value::Task { enabled: before },
            after: Value::Task { enabled: after },
        }
    }

    #[test]
    fn records_are_appended_to_both_copies_and_read_back() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let folders = [a.path().to_path_buf(), b.path().join("deeper")];
        let mut journal = Journal::open(&folders);
        journal
            .append(change("x", Action::Apply, true, false))
            .unwrap();
        journal
            .append(Record::RestorePoint {
                time: "t".into(),
                detail: "made".into(),
            })
            .unwrap();
        let first = fs::read_to_string(a.path().join(FILE)).unwrap();
        let second = fs::read_to_string(b.path().join("deeper").join(FILE)).unwrap();
        assert_eq!(first, second);
        assert_eq!(first.lines().count(), 2);
        let reopened = Journal::open(&folders);
        assert_eq!(reopened.records(), journal.records());
        assert!(reopened.has_restore_point());
    }

    #[test]
    fn the_fuller_copy_wins_and_a_torn_line_is_skipped() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let folders = [a.path().to_path_buf(), b.path().to_path_buf()];
        let mut journal = Journal::open(&folders);
        journal
            .append(change("x", Action::Apply, true, false))
            .unwrap();
        // The first copy is lost; the second ends in a line cut short.
        fs::remove_file(a.path().join(FILE)).unwrap();
        let mut torn = OpenOptions::new()
            .append(true)
            .open(b.path().join(FILE))
            .unwrap();
        write!(torn, "{{\"record\":\"change\",\"item\":\"y").unwrap();
        drop(torn);
        let reopened = Journal::open(&folders);
        assert_eq!(reopened.records().len(), 1);
        assert_eq!(reopened.original("x"), Some(&Value::Task { enabled: true }));
    }

    #[test]
    fn the_original_is_the_value_before_the_first_apply() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = Journal::open(&[dir.path().to_path_buf()]);
        assert_eq!(journal.original("x"), None);
        journal
            .append(change("x", Action::Apply, true, false))
            .unwrap();
        // A second apply, made after something else turned it off, must
        // not replace the original.
        journal
            .append(change("x", Action::Apply, false, false))
            .unwrap();
        assert_eq!(journal.original("x"), Some(&Value::Task { enabled: true }));
        journal
            .append(change("x", Action::Revert, false, true))
            .unwrap();
        assert_eq!(journal.original("x"), None);
        assert!(journal.outstanding().is_empty());
    }

    #[test]
    fn outstanding_lists_items_in_the_order_first_changed() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = Journal::open(&[dir.path().to_path_buf()]);
        for (item, action) in [
            ("a", Action::Apply),
            ("b", Action::Apply),
            ("c", Action::Apply),
            ("b", Action::Revert),
        ] {
            journal.append(change(item, action, true, false)).unwrap();
        }
        let ids: Vec<&str> = journal.outstanding().iter().map(|(id, _)| *id).collect();
        assert_eq!(ids, ["a", "c"]);
    }

    #[test]
    fn times_are_written_as_utc() {
        assert_eq!(utc_text(0), "1970-01-01T00:00:00Z");
        assert_eq!(utc_text(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(utc_text(1_797_193_540), "2026-12-13T20:25:40Z");
    }
}
