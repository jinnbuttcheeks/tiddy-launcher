//! The record of every change the trimmer has made.
//!
//! One JSON object per line, only ever appended to. Turning something off
//! is written here, with the value before and the value after, before it is
//! done, so that a crash at any moment leaves a record undo can work from.
//! The file is kept in two of the owner's folders; whichever copy holds more
//! is the one read.
//!
//! Any program of the owner's can change those two. What is done with admin
//! rights is therefore recorded in a third file, in a folder only
//! administrators can write to, and only what is in that one is believed
//! when something is put back with those rights. Everyone can read it. The
//! launcher copies its records to the owner's files too, so that they hold
//! the whole story in the order it happened.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::windows::fs::OpenOptionsExt;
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
    /// The owner's copies, and what is in them.
    files: Vec<PathBuf>,
    own: Vec<Record>,
    /// The copy only administrators can write to, if there is one.
    protected: Option<Protected>,
    /// The records of both together.
    records: Vec<Record>,
}

#[derive(Debug)]
struct Protected {
    file: PathBuf,
    records: Vec<Record>,
    /// Whether every record goes in this copy. The helper writes nothing
    /// into the owner's folders: with its rights, a link another program put
    /// there would lead it to any file on the PC.
    only: bool,
}

/// The most that is read of one of the owner's copies. No journal comes near
/// it; it keeps a file another program made huge from filling the memory.
const LARGEST: u64 = 16 * 1024 * 1024;

/// The records in `file`. Lines that cannot be read, such as one cut short
/// by a crash, are skipped.
fn read(file: &Path) -> Vec<Record> {
    /// `SECURITY_IDENTIFICATION`: should another program have put a pipe in
    /// the file's place, it learns who reads but cannot act as them.
    const IDENTIFICATION: u32 = 0x0001_0000;
    let mut bytes = Vec::new();
    let read = OpenOptions::new()
        .read(true)
        .security_qos_flags(IDENTIFICATION)
        .open(file)
        .and_then(|file| file.take(LARGEST).read_to_end(&mut bytes));
    if read.is_err() {
        return Vec::new();
    }
    bytes
        .split(|byte| *byte == b'\n')
        .filter_map(|line| serde_json::from_slice(line).ok())
        .collect()
}

/// Adds `lines` to the end of `file`, making it and its folder if need be.
fn write(file: &Path, lines: &str) -> io::Result<()> {
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    let mut out = OpenOptions::new()
        .create(true)
        .read(true)
        .append(true)
        .open(file)?;
    // A line cut short by a crash must not swallow the next one.
    if ends_mid_line(&mut out)? {
        out.write_all(b"\n")?;
    }
    out.write_all(lines.as_bytes())?;
    out.sync_all()
}

fn ends_mid_line(file: &mut File) -> io::Result<bool> {
    if file.metadata()?.len() == 0 {
        return Ok(false);
    }
    let mut last = [0];
    file.seek(SeekFrom::End(-1))?;
    file.read_exact(&mut last)?;
    Ok(last != *b"\n")
}

fn line(record: &Record) -> io::Result<String> {
    serde_json::to_string(record)
        .map(|line| line + "\n")
        .map_err(io::Error::other)
}

/// The records of `protected` that are not among `own` yet.
fn missing(own: &[Record], protected: &[Record]) -> Vec<Record> {
    let mut copied: Vec<&Record> = own.iter().collect();
    protected
        .iter()
        .filter(|record| match copied.iter().position(|own| own == record) {
            Some(at) => {
                copied.swap_remove(at);
                false
            }
            None => true,
        })
        .cloned()
        .collect()
}

/// The items turned off and not put back according to `records`.
fn outstanding(records: &[Record]) -> Vec<(&str, &Value)> {
    let mut open: Vec<(&str, &Value)> = Vec::new();
    for record in records {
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

fn original<'a>(records: &'a [Record], item: &str) -> Option<&'a Value> {
    outstanding(records)
        .into_iter()
        .find(|(id, _)| *id == item)
        .map(|(_, value)| value)
}

fn has_restore_point(records: &[Record]) -> bool {
    records
        .iter()
        .any(|record| matches!(record, Record::RestorePoint { .. }))
}

/// The owner's folders that hold the journal: the launcher's own folder and
/// a second one under roaming app data.
fn data_folders(data_dir: &Path) -> Vec<PathBuf> {
    let mut folders = vec![data_dir.to_path_buf()];
    if let Some(roaming) = std::env::var_os("APPDATA") {
        folders.push(PathBuf::from(roaming).join("Tiddy"));
    }
    folders
}

impl Journal {
    /// Opens the journal kept in `folders`, reading the fullest copy.
    pub fn open(folders: &[PathBuf]) -> Journal {
        let files: Vec<PathBuf> = folders.iter().map(|folder| folder.join(FILE)).collect();
        let own = files
            .iter()
            .map(|file| read(file))
            .max_by_key(Vec::len)
            .unwrap_or_default();
        Journal {
            files,
            records: own.clone(),
            own,
            protected: None,
        }
    }

    /// Opens the journal kept in `folders` together with the copy in the
    /// folder `protected`, which only administrators can write to. With
    /// `only`, nothing is ever written to `folders`.
    pub fn with_protected(folders: &[PathBuf], protected: &Path, only: bool) -> Journal {
        let mut journal = Journal::open(folders);
        let file = protected.join(FILE);
        journal.protected = Some(Protected {
            records: read(&file),
            file,
            only,
        });
        journal.put_together();
        journal
    }

    /// The journal on this PC, as the launcher uses it.
    pub fn in_data_folders(data_dir: &Path) -> Journal {
        let folders = data_folders(data_dir);
        match super::helper::records_folder() {
            Some(protected) => Journal::with_protected(&folders, &protected, false),
            None => Journal::open(&folders),
        }
    }

    /// The journal on this PC, as the helper uses it: it only reads what is
    /// in the owner's folders.
    pub fn for_helper(data_dir: &Path) -> Result<Journal, String> {
        let protected =
            super::helper::records_folder().ok_or("Program Files could not be found")?;
        Ok(Journal::with_protected(
            &data_folders(data_dir),
            &protected,
            true,
        ))
    }

    /// The owner's copies hold the protected records in the place they
    /// belong; those not copied yet are the latest.
    fn put_together(&mut self) {
        self.records = self.own.clone();
        if let Some(protected) = &self.protected {
            self.records.extend(missing(&self.own, &protected.records));
        }
    }

    pub fn records(&self) -> &[Record] {
        &self.records
    }

    /// Adds `record` to every one of the owner's copies. Fails only if no
    /// copy could be written.
    pub fn append(&mut self, record: Record) -> io::Result<()> {
        if self.protected.as_ref().is_some_and(|copy| copy.only) {
            return self.append_protected(record);
        }
        self.write_own(Some(record))
    }

    /// Copies what is only in the protected copy to the owner's.
    pub fn copy_protected(&mut self) -> io::Result<()> {
        self.write_own(None)
    }

    fn write_own(&mut self, record: Option<Record>) -> io::Result<()> {
        // What is in the protected copy came first, and goes in first.
        let mut new = match &self.protected {
            Some(protected) => missing(&self.own, &protected.records),
            None => Vec::new(),
        };
        new.extend(record);
        if new.is_empty() {
            return Ok(());
        }
        let lines = new.iter().map(line).collect::<io::Result<String>>()?;
        let mut written = false;
        let mut last_error = None;
        for file in &self.files {
            match write(file, &lines) {
                Ok(()) => written = true,
                Err(error) => last_error = Some(error),
            }
        }
        if written {
            self.own.extend(new);
            self.put_together();
            Ok(())
        } else {
            Err(last_error.unwrap_or_else(|| io::Error::other("the journal has no file")))
        }
    }

    /// Adds `record` to the copy only administrators can write to, or to
    /// the owner's where there is no such copy.
    pub fn append_protected(&mut self, record: Record) -> io::Result<()> {
        let Some(protected) = &mut self.protected else {
            return self.append(record);
        };
        write(&protected.file, &line(&record)?)?;
        protected.records.push(record);
        self.put_together();
        Ok(())
    }

    /// The items the trimmer has turned off and not put back, each with the
    /// value it had before the trimmer first touched it, in the order they
    /// were first changed.
    pub fn outstanding(&self) -> Vec<(&str, &Value)> {
        outstanding(&self.records)
    }

    /// The value `item` had before the trimmer changed it, if a change is
    /// still in force.
    pub fn original(&self, item: &str) -> Option<&Value> {
        original(&self.records, item)
    }

    /// As [`Self::original`], going only by what administrators wrote.
    pub fn trusted_original(&self, item: &str) -> Option<&Value> {
        self.protected
            .as_ref()
            .and_then(|protected| original(&protected.records, item))
    }

    /// Whether a restore point has been recorded.
    pub fn has_restore_point(&self) -> bool {
        has_restore_point(&self.records)
    }

    /// As [`Self::has_restore_point`], going only by what administrators
    /// wrote where there is such a copy.
    pub fn has_trusted_restore_point(&self) -> bool {
        has_restore_point(match &self.protected {
            Some(protected) => &protected.records,
            None => &self.records,
        })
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
    fn a_line_cut_short_does_not_swallow_the_next_one() {
        let dir = tempfile::tempdir().unwrap();
        let folders = [dir.path().to_path_buf()];
        fs::write(dir.path().join(FILE), "{\"record\":\"change\",\"item\":\"y").unwrap();
        Journal::open(&folders)
            .append(change("x", Action::Apply, true, false))
            .unwrap();
        assert_eq!(
            Journal::open(&folders).original("x"),
            Some(&Value::Task { enabled: true })
        );
    }

    #[test]
    fn the_owners_copies_take_in_the_protected_records_in_order() {
        let own = tempfile::tempdir().unwrap();
        let protected = tempfile::tempdir().unwrap();
        let folders = [own.path().to_path_buf()];
        let open = |only| Journal::with_protected(&folders, protected.path(), only);
        // The helper turns an item off; nothing appears in the owner's folder.
        open(true)
            .append(change("x", Action::Apply, true, false))
            .unwrap();
        assert!(!own.path().join(FILE).exists());
        assert!(open(false).original("x").is_some());
        // The launcher puts it back itself. Its record comes after the
        // helper's although the helper's was not copied yet.
        open(false)
            .append(change("x", Action::Revert, false, true))
            .unwrap();
        assert!(open(false).outstanding().is_empty());
        assert_eq!(open(false).records().len(), 2);
        // An earlier version, which knows only the owner's folder, agrees.
        assert!(Journal::open(&folders).outstanding().is_empty());
        // The same change made once more is not taken for the first.
        open(true)
            .append(change("x", Action::Apply, true, false))
            .unwrap();
        assert!(open(false).original("x").is_some());
        open(false).copy_protected().unwrap();
        open(false).copy_protected().unwrap();
        assert_eq!(Journal::open(&folders).records().len(), 3);
        // Losing the owner's copies loses none of them.
        fs::remove_file(own.path().join(FILE)).unwrap();
        assert!(open(false).original("x").is_some());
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
