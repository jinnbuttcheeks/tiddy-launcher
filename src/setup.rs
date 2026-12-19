//! Setting Tiddy up the first time it runs on a PC.
//!
//! Nothing has to be configured by hand: the first run writes the settings
//! with what it finds on this PC, installs Tiddy for this account and has
//! it start at sign-in.

use std::path::{Path, PathBuf};

use crate::settings::Settings;

/// True until the settings have been written once.
pub fn is_first_run(data_dir: &Path) -> bool {
    !data_dir.join("settings.json").exists()
}

/// Folder names, at the top of a drive, that launchers install games into.
const GAME_FOLDER_NAMES: [&str; 5] = ["XboxGames", "Games", "Epic Games", "GOG Games", "Riot Games"];

/// The game folders among `roots` (drive roots such as `D:\`): every one of
/// the usual names that exists as a folder there.
pub fn game_folders_in(roots: &[PathBuf]) -> Vec<String> {
    roots
        .iter()
        .flat_map(|root| GAME_FOLDER_NAMES.iter().map(move |name| root.join(name)))
        .filter(|folder| folder.is_dir())
        .map(|folder| folder.to_string_lossy().into_owned())
        .collect()
}

/// The roots of this PC's built-in drives. Removable and network drives
/// are left out: they can be slow to answer or not there next time.
fn fixed_drives() -> Vec<PathBuf> {
    use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
    use windows::core::HSTRING;

    /// What Windows calls a drive that is built in.
    const FIXED: u32 = 3;
    // SAFETY: GetLogicalDrives takes no arguments; GetDriveTypeW is given a
    // null-terminated string that outlives the call.
    let present = unsafe { GetLogicalDrives() };
    (0..26_u8)
        .filter(|letter| present & (1 << letter) != 0)
        .map(|letter| format!("{}:\\", char::from(b'A' + letter)))
        .filter(|root| unsafe { GetDriveTypeW(&HSTRING::from(root.as_str())) } == FIXED)
        .map(PathBuf::from)
        .collect()
}

/// The game folders found on this PC's built-in drives.
pub fn detected_game_folders() -> Vec<String> {
    game_folders_in(&fixed_drives())
}

/// Writes the first settings for this PC and returns them. The built-in
/// ones, with the game folders found on its drives.
pub fn write_settings(data_dir: &Path) -> Settings {
    let mut settings = Settings::default();
    let found = detected_game_folders();
    if !found.is_empty() {
        settings.game_folders = found;
    }
    let _ = crate::store::save(data_dir, "settings.json", &settings);
    settings
}

/// What the panel says the first time it opens.
pub const WELCOME: &str =
    "Tiddy is set up and starts when you sign in. Rest the pointer on the bar at the top to open it.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_the_first_run_until_settings_exist() {
        let dir = tempfile::tempdir().unwrap();
        assert!(is_first_run(dir.path()));
        let settings = write_settings(dir.path());
        assert!(!is_first_run(dir.path()));
        let loaded: Settings = crate::store::load(dir.path(), "settings.json");
        assert_eq!(loaded, settings);
    }

    #[test]
    fn game_folders_are_the_usual_names_that_exist_on_a_drive() {
        let drive = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        std::fs::create_dir(drive.path().join("XboxGames")).unwrap();
        std::fs::create_dir(drive.path().join("Epic Games")).unwrap();
        std::fs::create_dir(drive.path().join("Photos")).unwrap();
        // A file with a game folder's name is not a game folder.
        std::fs::write(other.path().join("Games"), "").unwrap();
        let found = game_folders_in(&[drive.path().to_path_buf(), other.path().to_path_buf()]);
        assert_eq!(found.len(), 2);
        assert!(found[0].ends_with("XboxGames"));
        assert!(found[1].ends_with("Epic Games"));
    }
}
