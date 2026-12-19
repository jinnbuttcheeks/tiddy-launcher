//! Keeping the MSI Afterburner on-screen display off Tiddy.
//!
//! The display is drawn by RivaTuner Statistics Server, which hooks every
//! program that draws with the graphics card, Tiddy included. It leaves a
//! program alone when its `Profiles` folder holds a profile for that
//! program with hooking switched off, which is how it skips browsers and
//! the like. Tiddy writes such a profile for itself.

use std::path::{Path, PathBuf};

/// What an "ignore this program" profile holds.
const NO_HOOKING: &str = "[Hooking]\r\nEnableHooking=0\r\n";

/// Where the statistics server is installed when the registry does not say.
const USUAL_FOLDER: &str = r"C:\Program Files (x86)\RivaTuner Statistics Server";

/// The statistics server's `Profiles` folder, if it is installed.
fn profiles_folder() -> Option<PathBuf> {
    use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;

    let recorded = crate::steam::registry_text(
        HKEY_LOCAL_MACHINE,
        r"SOFTWARE\WOW6432Node\Unwinder\RTSS",
        "InstallPath",
    )
    .map(PathBuf::from)
    // The registry names the program; older versions named its folder.
    .map(|path| match path.extension() {
        Some(_) => path.parent().map(Path::to_path_buf).unwrap_or(path),
        None => path,
    });
    recorded
        .into_iter()
        .chain([PathBuf::from(USUAL_FOLDER)])
        .map(|folder| folder.join("Profiles"))
        .find(|profiles| profiles.is_dir())
}

/// Writes a profile that keeps the display off `program` (a file name such
/// as `tiddy.exe`). A profile that is already there is the owner's and is
/// left as it is. Returns whether a profile was written.
pub fn exclude_in(profiles: &Path, program: &str) -> std::io::Result<bool> {
    let profile = profiles.join(format!("{program}.cfg"));
    if profile.exists() {
        return Ok(false);
    }
    std::fs::write(profile, NO_HOOKING).map(|()| true)
}

/// Keeps the Afterburner display off this program. Does nothing when the
/// statistics server is not installed. Its folder can only be written
/// with administrator rights, so without them this fails quietly.
pub fn exclude_this_program() -> Option<bool> {
    let program = std::env::current_exe().ok()?;
    let name = program.file_name()?.to_str()?;
    exclude_in(&profiles_folder()?, name).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_profile_is_written_once_and_never_replaced() {
        let folder = tempfile::tempdir().unwrap();
        assert!(exclude_in(folder.path(), "tiddy.exe").unwrap());
        let profile = folder.path().join("tiddy.exe.cfg");
        assert!(std::fs::read_to_string(&profile).unwrap().contains("EnableHooking=0"));

        std::fs::write(&profile, "the owner's own").unwrap();
        assert!(!exclude_in(folder.path(), "tiddy.exe").unwrap());
        assert_eq!(std::fs::read_to_string(&profile).unwrap(), "the owner's own");
    }
}
