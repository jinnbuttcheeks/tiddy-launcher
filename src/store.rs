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
    let Ok(text) = fs::read_to_string(&path) else {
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

/// Saves `value` as `file` in `dir`, replacing any existing file atomically.
pub fn save<T: Serialize>(dir: &Path, file: &str, value: &T) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let text = serde_json::to_string_pretty(value).map_err(io::Error::other)?;
    let tmp = dir.join(format!("{file}.tmp"));
    fs::write(&tmp, text)?;
    fs::rename(&tmp, dir.join(file))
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
