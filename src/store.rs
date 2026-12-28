//! JSON files in the launcher's data folder.
//!
//! Every file is human-readable JSON. Loading never fails: a missing or
//! unreadable file yields the type's default, and an unreadable file is kept
//! beside the original with a `.bad` suffix so nothing is silently lost.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde::de::DeserializeOwned;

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
    let Some(text) = read(&path) else {
        return T::default();
    };
    match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(_) => {
            let _ = fs::copy(&path, dir.join(format!("{file}.bad")));
            T::default()
        }
    }
}

/// The text of a file, or `None` if there is none. A file that is there but
/// cannot be read this moment (a backup or virus scanner has it open) is
/// tried again: taking it for missing would lose what is in it at the next
/// save.
fn read(path: &Path) -> Option<String> {
    for _ in 0..10 {
        match fs::read_to_string(path) {
            Ok(text) => return Some(text),
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied || error.raw_os_error() == Some(SHARING_VIOLATION) => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Err(_) => return None,
        }
    }
    None
}

/// What Windows answers when another program has a file open for itself.
const SHARING_VIOLATION: i32 = 32;

/// Saves `value` as `file` in `dir`, replacing any existing file atomically.
pub fn save<T: Serialize>(dir: &Path, file: &str, value: &T) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let text = serde_json::to_string_pretty(value).map_err(io::Error::other)?;
    let tmp = dir.join(format!("{file}.tmp"));
    fs::write(&tmp, text)?;
    fs::rename(&tmp, dir.join(file))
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
