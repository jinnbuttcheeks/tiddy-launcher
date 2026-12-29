//! JSON files in the launcher's data folder.
//!
//! Every file is human-readable JSON. Loading never fails: a missing file
//! yields the type's default. A file that does not fit is kept beside the
//! original with a `.bad` suffix, and whatever in it does fit is still used,
//! so one bad entry never costs the rest. A file that is there but cannot be
//! read is never written over.

use std::cell::RefCell;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, PoisonError};

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::diagnostics::{self, Kind};

/// The folder that holds all launcher data: `%LOCALAPPDATA%\Tiddy`.
pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("Tiddy")
}

/// Loads `file` from `dir`, falling back to `T::default()`.
pub fn load<T: DeserializeOwned + Default>(dir: &Path, file: &str) -> T {
    let path = dir.join(file);
    let bytes = match read(&path) {
        Ok(bytes) => bytes,
        Err(error) => {
            let missing = error.kind() == io::ErrorKind::NotFound;
            note_unreadable(&path, !missing);
            if !missing {
                diagnostics::unexpected(Kind::Error, || format!("{file} could not be read: {error}"));
            }
            return T::default();
        }
    };
    note_unreadable(&path, false);
    let error = match serde_json::from_slice(&bytes) {
        Ok(value) => return value,
        Err(error) => error,
    };
    // Only its place is noted: the file's own words are the owner's.
    let (line, column) = (error.line(), error.column());
    diagnostics::unexpected(Kind::Error, || format!("{file} did not fit at {line}:{column}"));
    let _ = fs::copy(&path, dir.join(format!("{file}.bad")));
    serde_json::from_slice(&bytes)
        .ok()
        .and_then(|value| salvage(value, &|value| T::deserialize(value).is_ok()))
        .and_then(|value| T::deserialize(value).ok())
        .unwrap_or_default()
}

/// The parts of `value` with which it is still `ok`, or `None` if even
/// nothing of it is. Goes into what does not fit as a whole, so that of a
/// list of games only the damaged one is left out.
fn salvage(value: Value, ok: &dyn Fn(&Value) -> bool) -> Option<Value> {
    if ok(&value) {
        return Some(value);
    }
    match value {
        Value::Object(entries) => {
            let kept = RefCell::new(Value::Object(Default::default()));
            ok(&kept.borrow()).then_some(())?;
            for (key, value) in entries {
                let fits = |value: &Value| {
                    let mut with = kept.borrow().clone();
                    with[&key] = value.clone();
                    ok(&with)
                };
                if let Some(value) = salvage(value, &fits) {
                    kept.borrow_mut()[&key] = value;
                }
            }
            Some(kept.into_inner())
        }
        Value::Array(items) => {
            let kept = RefCell::new(Vec::new());
            ok(&Value::Array(Vec::new())).then_some(())?;
            for item in items {
                // Whether one fits has nothing to do with the others.
                if let Some(item) = salvage(item, &|item| ok(&Value::Array(vec![item.clone()]))) {
                    kept.borrow_mut().push(item);
                }
            }
            Some(Value::Array(kept.into_inner()))
        }
        _ => None,
    }
}

/// The files that were there but could not be read when last tried. Saving
/// one would replace what is in it with next to nothing.
static UNREADABLE: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

fn note_unreadable(path: &Path, unreadable: bool) {
    let mut files = UNREADABLE.lock().unwrap_or_else(PoisonError::into_inner);
    files.retain(|known| known != path);
    if unreadable {
        files.push(path.to_path_buf());
    }
}

fn is_unreadable(path: &Path) -> bool {
    UNREADABLE.lock().unwrap_or_else(PoisonError::into_inner).iter().any(|known| known == path)
}

/// What is in a file. A file that is there but cannot be read this moment
/// (a backup or virus scanner has it open) is tried again.
fn read(path: &Path) -> io::Result<Vec<u8>> {
    patiently(|| fs::read(path))
}

/// Does `what`, again for a little while if another program is in the way.
fn patiently<T>(what: impl Fn() -> io::Result<T>) -> io::Result<T> {
    let mut last = what();
    for _ in 0..9 {
        match &last {
            Err(error) if is_in_the_way(error) => {}
            _ => return last,
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        last = what();
    }
    last
}

/// Whether another program has the file open for itself, or part of it.
fn is_in_the_way(error: &io::Error) -> bool {
    const SHARING_VIOLATION: i32 = 32;
    const LOCK_VIOLATION: i32 = 33;
    error.kind() == io::ErrorKind::PermissionDenied
        || matches!(error.raw_os_error(), Some(SHARING_VIOLATION | LOCK_VIOLATION))
}

/// Saves `value` as `file` in `dir`, replacing any existing file atomically:
/// whatever happens, the power going out included, there is either the old
/// file or the new one.
pub fn save<T: Serialize>(dir: &Path, file: &str, value: &T) -> io::Result<()> {
    static NUMBER: AtomicU32 = AtomicU32::new(0);
    let path = dir.join(file);
    if is_unreadable(&path) && path.exists() {
        // `value` was made without knowing what is in the file.
        return Err(io::Error::other("what is in it could not be read"));
    }
    fs::create_dir_all(dir)?;
    let text = serde_json::to_string_pretty(value).map_err(io::Error::other)?;
    // A name of its own, since two threads may save at once.
    let number = NUMBER.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!("{file}.{}-{number}.tmp", std::process::id()));
    let written = (|| {
        let mut new = fs::File::create(&tmp)?;
        new.write_all(text.as_bytes())?;
        new.sync_all()?;
        drop(new);
        patiently(|| fs::rename(&tmp, &path))
    })();
    if let Err(error) = &written {
        let _ = fs::remove_file(&tmp);
        diagnostics::unexpected(Kind::Error, || format!("{file} could not be saved: {error}"));
    }
    written
}

/// Saves `value`, which is kept in memory from the start on, as `file`. If
/// the file could not be read then, what is in it counts wherever `value` is
/// still as a new one, so that neither the file nor a change made since is
/// lost.
pub fn save_kept<T: Serialize + DeserializeOwned + Default>(
    dir: &Path,
    file: &str,
    value: &mut T,
) -> io::Result<()> {
    if is_unreadable(&dir.join(file)) {
        let found: T = load(dir, file);
        if !is_unreadable(&dir.join(file)) {
            let json = |value: &T| serde_json::to_value(value).map_err(io::Error::other);
            let (new, mut merged) = (json(&T::default())?, json(&found)?);
            if let (Value::Object(merged), Value::Object(now)) = (&mut merged, json(value)?) {
                merged.extend(now.into_iter().filter(|(key, now)| new.get(key) != Some(now)));
            }
            *value = T::deserialize(merged).map_err(io::Error::other)?;
        }
    }
    save(dir, file, value)
}

/// Loads `file`, has `change` change it, and saves it if that says so. One
/// change at a time, so that two threads never undo each other's.
pub fn change<T: Serialize + DeserializeOwned + Default>(
    dir: &Path,
    file: &str,
    change: impl FnOnce(&mut T) -> bool,
) -> io::Result<()> {
    static CHANGING: Mutex<()> = Mutex::new(());
    let _one_at_a_time = CHANGING.lock();
    let mut value: T = load(dir, file);
    if change(&mut value) { save(dir, file, &value) } else { Ok(()) }
}

/// A fingerprint of files and folders: the same as before means that none
/// of them has changed since.
#[derive(Default)]
pub struct Stamp(std::collections::hash_map::DefaultHasher);

impl Stamp {
    /// Mixes in any value.
    pub fn add(&mut self, value: impl std::hash::Hash) {
        value.hash(&mut self.0);
    }

    /// Mixes in the size and time of last change of a file, or of a folder,
    /// or that it is not there.
    pub fn file(&mut self, path: &Path) {
        self.add(path);
        self.add(fs::metadata(path).ok().map(|meta| (meta.len(), meta.modified().ok())));
    }

    /// Mixes in the entries of a folder whose names `wanted` accepts. Names,
    /// sizes and times all come with the listing, so no file is opened.
    pub fn folder(&mut self, path: &Path, wanted: impl Fn(&str) -> bool) {
        self.add(path);
        for entry in fs::read_dir(path).into_iter().flatten().flatten() {
            let name = entry.file_name();
            if !wanted(&name.to_string_lossy()) {
                continue;
            }
            self.add(name);
            self.add(entry.metadata().ok().map(|meta| (meta.len(), meta.modified().ok())));
        }
    }

    pub fn finish(self) -> u64 {
        std::hash::Hasher::finish(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;

    #[test]
    fn load_missing_file_returns_default() {
        let dir = tempfile::tempdir().unwrap();
        let loaded: Settings = load(dir.path(), "settings.json");
        assert_eq!(loaded, Settings::default());
        assert_eq!(Settings::default().home_hotkey, "Ctrl+Alt+Home");
    }

    #[test]
    fn one_word_this_version_does_not_know_costs_only_itself() {
        let dir = tempfile::tempdir().unwrap();
        let text = r#"{"name":"x","look":"neon","hover_open_ms":"400","keep_tidy":true,"game_folders":["a",7,"b"]}"#;
        fs::write(dir.path().join("settings.json"), text).unwrap();
        let loaded: Settings = load(dir.path(), "settings.json");
        assert_eq!((loaded.name.as_str(), loaded.keep_tidy), ("x", true));
        assert_eq!(loaded.look, Settings::default().look);
        assert_eq!(loaded.hover_open_ms, Settings::default().hover_open_ms);
        assert_eq!(loaded.game_folders, ["a", "b"]);
        assert_eq!(fs::read_to_string(dir.path().join("settings.json.bad")).unwrap(), text);
    }

    #[test]
    fn a_file_that_is_not_text_is_kept_aside() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("usage.json"), [0xFF; 40]).unwrap();
        crate::usage::set_pin(dir.path(), "a", true);
        assert_eq!(crate::usage::load(dir.path()).pins, ["a"]);
        assert_eq!(fs::read(dir.path().join("usage.json.bad")).unwrap(), [0xFF; 40]);
    }

    /// As when a backup has it open for longer than Tiddy waits.
    #[test]
    fn a_file_that_cannot_be_read_is_not_written_over() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        crate::usage::set_pin(dir.path(), "a", true);
        let path = dir.path().join("usage.json");
        // Others may delete or replace it, but not read it.
        const FILE_SHARE_DELETE: u32 = 4;
        let held = fs::OpenOptions::new().read(true).share_mode(FILE_SHARE_DELETE).open(&path).unwrap();
        crate::usage::set_pin(dir.path(), "b", true);
        drop(held);
        assert_eq!(crate::usage::load(dir.path()).pins, ["a"]);
        crate::usage::set_pin(dir.path(), "b", true);
        assert_eq!(crate::usage::load(dir.path()).pins, ["a", "b"]);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1, "nothing is left behind");
    }

    #[test]
    fn settings_that_could_not_be_read_at_first_are_kept_with_later_changes() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let mine = Settings { name: "x".into(), keep_tidy: true, ..Settings::default() };
        save(dir.path(), "settings.json", &mine).unwrap();
        let path = dir.path().join("settings.json");
        let held = fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
        let mut kept: Settings = load(dir.path(), "settings.json");
        kept.hover_open_ms = Some(777);
        assert!(save_kept(dir.path(), "settings.json", &mut kept).is_err());
        drop(held);
        save_kept(dir.path(), "settings.json", &mut kept).unwrap();
        assert_eq!(kept, Settings { hover_open_ms: Some(777), ..mine });
        assert_eq!(load::<Settings>(dir.path(), "settings.json"), kept);
    }

    #[test]
    fn threads_that_change_a_file_at_once_lose_nothing() {
        let dir = tempfile::tempdir().unwrap();
        std::thread::scope(|scope| {
            for app in ["a", "b", "c", "d"] {
                let dir = dir.path();
                scope.spawn(move || (0..50).for_each(|_| crate::usage::record_app(dir, app)));
            }
        });
        let usage = crate::usage::load(dir.path());
        for app in ["a", "b", "c", "d"] {
            assert_eq!(usage.app_launches[app], 50);
        }
    }

    #[test]
    fn a_stamp_changes_with_the_files_it_covers_and_only_then() {
        let dir = tempfile::tempdir().unwrap();
        let stamp = || {
            let mut stamp = Stamp::default();
            stamp.file(&dir.path().join("one"));
            stamp.folder(dir.path(), |name| name.ends_with(".acf"));
            stamp.finish()
        };
        let empty = stamp();
        assert_eq!(empty, stamp());
        fs::write(dir.path().join("a.acf"), "x").unwrap();
        let with_a = stamp();
        assert_ne!(empty, with_a);
        // A file neither named nor accepted makes no difference.
        fs::write(dir.path().join("b.txt"), "x").unwrap();
        assert_eq!(with_a, stamp());
        fs::write(dir.path().join("a.acf"), "xy").unwrap();
        assert_ne!(with_a, stamp());
        let before = stamp();
        fs::write(dir.path().join("one"), "x").unwrap();
        assert_ne!(before, stamp());
    }

    #[test]
    fn save_then_load_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let settings = Settings {
            name: "x".to_owned(),
            ..Settings::default()
        };
        save(dir.path(), "settings.json", &settings).unwrap();
        let loaded: Settings = load(dir.path(), "settings.json");
        assert_eq!(loaded.name, "x");
    }

    #[test]
    fn load_corrupt_file_returns_default() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("settings.json"), "{oops").unwrap();
        let loaded: Settings = load(dir.path(), "settings.json");
        assert_eq!(loaded, Settings::default());
        assert!(dir.path().join("settings.json.bad").exists());
    }
}
