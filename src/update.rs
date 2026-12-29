//! Newer versions of Tiddy: finding out about them, and putting them in
//! place when the owner says so.
//!
//! The public releases on GitHub are asked which version is the latest.
//! Nothing about the owner or the PC is sent. An update is downloaded into
//! memory, compared with the checksums published beside it, and only then
//! written into the folder Tiddy runs from. For a Tiddy that runs as
//! administrator that folder is under Program Files, so no other program can
//! change the files between the check and their use. The version it replaces
//! stays beside it, to go back to.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The file the state is kept in, in the data folder.
pub const FILE: &str = "update.json";
/// The flag a Tiddy started by an update gets, followed by the number of the
/// process it waits for.
pub const AFTER_FLAG: &str = "--after-update";
/// How long an answer about the latest version is good for, in seconds.
const DAY: u64 = 24 * 60 * 60;

const LATEST: &str = "https://api.github.com/repos/jinnbuttcheeks/tiddy-launcher/releases/latest";
const DOWNLOADS: &str = "https://github.com/jinnbuttcheeks/tiddy-launcher/releases/download";

const PROGRAM: &str = "tiddy.exe";
const HELPER: &str = crate::trimmer::helper::EXE;
const SUMS: &str = "SHA256SUMS";

/// The largest answer and the largest program that are accepted.
const MOST_TEXT: usize = 1_000_000;
const MOST_PROGRAM: usize = 100_000_000;

/// A version of Tiddy, such as 0.5.0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Version(u32, u32, u32);

impl Version {
    /// Reads `0.5.0`, or `v0.5.0` as releases are tagged. Anything else,
    /// a trial version included, is not a version.
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text
            .strip_prefix('v')
            .unwrap_or(text)
            .split('.')
            .map(|part| {
                let digits = !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
                digits.then(|| part.parse().ok()).flatten()
            });
        let version = Self(parts.next()??, parts.next()??, parts.next()??);
        parts.next().is_none().then_some(version)
    }

    /// The version of the running program.
    pub fn running() -> Self {
        Self::parse(env!("CARGO_PKG_VERSION")).unwrap_or(Self(0, 0, 0))
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

impl TryFrom<String> for Version {
    type Error = String;
    fn try_from(text: String) -> Result<Self, String> {
        Self::parse(&text).ok_or_else(|| format!("{text} is not a version"))
    }
}

impl From<Version> for String {
    fn from(version: Version) -> Self {
        version.to_string()
    }
}

/// What is remembered between runs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    /// When the latest version was last asked for, in seconds since 1970.
    pub checked: u64,
    /// The latest version, as of then.
    pub latest: Option<Version>,
    /// The version the last update replaced, which is still there.
    pub previous: Option<Version>,
    /// A version the owner went back from. It stays in Settings but is no
    /// longer pointed out.
    pub declined: Option<Version>,
}

impl State {
    /// Whether it is time to ask again. A time ahead of the clock's, as
    /// after the clock was set back, does not count.
    pub fn is_due(&self, now: u64) -> bool {
        self.checked > now || now - self.checked >= DAY
    }

    /// The version to offer to a Tiddy of version `running`.
    pub fn newer(&self, running: Version) -> Option<Version> {
        self.latest.filter(|latest| *latest > running)
    }

    /// The same, unless the owner has already gone back from it.
    pub fn worth_pointing_out(&self, running: Version) -> Option<Version> {
        self.newer(running)
            .filter(|latest| self.declined != Some(*latest))
    }

    /// The version that can be gone back to from `running`.
    pub fn older(&self, running: Version) -> Option<Version> {
        self.previous.filter(|previous| *previous < running)
    }
}

/// Where releases come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    GitHub,
    /// A folder that stands in for a release, for testing. Only a test copy
    /// is ever given one.
    Folder(PathBuf),
}

impl Source {
    /// The latest version there is.
    pub fn latest(&self) -> Result<Version, String> {
        let answer = match self {
            Source::GitHub => crate::fetch::get(LATEST, MOST_TEXT, 20),
            Source::Folder(folder) => std::fs::read(folder.join("latest.json")).ok(),
        }
        .ok_or("GitHub could not be reached to look for an update.")?;
        parse_latest(&answer)
            .ok_or_else(|| "GitHub's answer about updates was not understood.".to_owned())
    }

    fn file(&self, version: Version, name: &str, most: usize) -> Option<Vec<u8>> {
        match self {
            // The address is put together here rather than taken from the
            // answer, so it cannot lead anywhere else.
            Source::GitHub => {
                crate::fetch::get(&format!("{DOWNLOADS}/v{version}/{name}"), most, 600)
            }
            Source::Folder(folder) => std::fs::read(folder.join(name)).ok(),
        }
    }
}

fn parse_latest(answer: &[u8]) -> Option<Version> {
    #[derive(Deserialize)]
    struct Release {
        tag_name: String,
        #[serde(default)]
        draft: bool,
        #[serde(default)]
        prerelease: bool,
    }
    let release: Release = serde_json::from_slice(answer).ok()?;
    (!release.draft && !release.prerelease)
        .then(|| Version::parse(&release.tag_name))
        .flatten()
}

/// The checksum that the list `sums` gives for `name`, in lower case.
fn sum_for(sums: &str, name: &str) -> Option<String> {
    sums.trim_start_matches('\u{feff}')
        .lines()
        .find_map(|line| {
            let (sum, file) = line.trim().split_once(char::is_whitespace)?;
            let file = file.trim_start().trim_start_matches('*');
            let whole = sum.len() == 64 && sum.bytes().all(|byte| byte.is_ascii_hexdigit());
            (whole && file == name).then(|| sum.to_ascii_lowercase())
        })
}

/// The SHA-256 of `bytes`, in lower case.
fn sha256(bytes: &[u8]) -> Option<String> {
    use windows::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};
    let mut sum = [0u8; 32];
    // SAFETY: the algorithm is one Windows always has ready, and both
    // buffers are passed with their own lengths.
    let status = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, bytes, &mut sum) };
    status
        .is_ok()
        .then(|| sum.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Downloads the programs of `version` named in `names`, and checks each
/// against the release's checksums.
fn download(
    source: &Source,
    version: Version,
    names: &[&'static str],
) -> Result<Vec<(&'static str, Vec<u8>)>, String> {
    let unreachable = || format!("Tiddy {version} could not be downloaded. Nothing was changed.");
    let sums = source
        .file(version, SUMS, MOST_TEXT)
        .ok_or_else(unreachable)?;
    let sums = String::from_utf8_lossy(&sums).into_owned();
    names
        .iter()
        .map(|name| {
            let wrong = || format!("The download of Tiddy {version} does not match its checksum. Nothing was changed.");
            let wanted = sum_for(&sums, name).ok_or_else(wrong)?;
            let bytes = source.file(version, name, MOST_PROGRAM).ok_or_else(unreachable)?;
            let right = bytes.starts_with(b"MZ") && sha256(&bytes).is_some_and(|sum| sum == wanted);
            right.then_some((*name, bytes)).ok_or_else(wrong)
        })
        .collect()
}

/// `tiddy.exe` as `tiddy.old.exe`, for a `mark` of `old`.
fn marked(name: &str, mark: &str) -> String {
    format!("{}.{mark}.exe", name.trim_end_matches(".exe"))
}

/// What to say when Windows would not let a file be changed.
fn refused(error: &std::io::Error) -> String {
    if error.kind() == std::io::ErrorKind::PermissionDenied {
        "Windows did not let Tiddy change its own folder. Sign out and in again, then try once more.".to_owned()
    } else {
        format!("The update could not be put in place: {error}")
    }
}

/// Moves `from` to `to`, replacing what is there. A running program can be
/// moved within its folder, though not overwritten.
fn swap_in(folder: &Path, name: &str, fresh: &str) -> std::io::Result<()> {
    let (current, fresh, old) = (
        folder.join(name),
        folder.join(fresh),
        folder.join(marked(name, "old")),
    );
    std::fs::rename(&current, &old)?;
    std::fs::rename(&fresh, &current).inspect_err(|_| {
        let _ = std::fs::rename(&old, &current);
    })
}

/// Puts `files` in place in `folder`, each beside the one it replaces. If
/// one cannot be put in place, those before it are put back.
fn put_in_place(folder: &Path, files: &[(&'static str, Vec<u8>)]) -> Result<(), String> {
    use std::io::Write;
    let tidy = || {
        for (name, _) in files {
            let _ = std::fs::remove_file(folder.join(marked(name, "new")));
        }
    };
    // Everything is written out before anything is replaced, so a full disk
    // changes nothing.
    for (name, bytes) in files {
        let written = std::fs::File::create(folder.join(marked(name, "new")))
            .and_then(|mut file| file.write_all(bytes).and_then(|()| file.sync_all()));
        if let Err(error) = written {
            tidy();
            return Err(refused(&error));
        }
    }
    for (at, (name, _)) in files.iter().enumerate() {
        if let Err(error) = swap_in(folder, name, &marked(name, "new")) {
            for (done, _) in &files[..at] {
                let _ = std::fs::rename(folder.join(marked(done, "old")), folder.join(done));
            }
            tidy();
            return Err(refused(&error));
        }
    }
    Ok(())
}

/// The folder the running program is in.
fn own_folder() -> Result<PathBuf, String> {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
        .ok_or_else(|| "Tiddy's own folder could not be found.".to_owned())
}

/// Which of the programs are in `folder`: the admin helper only if it is
/// already there.
fn programs_in(folder: &Path) -> Vec<&'static str> {
    [PROGRAM, HELPER]
        .into_iter()
        .filter(|name| *name == PROGRAM || folder.join(name).is_file())
        .collect()
}

/// Downloads `version`, checks it and puts it in place of the running one.
/// It takes over at the next start.
pub fn install(source: &Source, version: Version, data_dir: &Path) -> Result<(), String> {
    let folder = own_folder()?;
    if !folder.join(PROGRAM).is_file() {
        return Err(format!(
            "This Tiddy is not called {PROGRAM}, so it cannot be updated."
        ));
    }
    let files = download(source, version, &programs_in(&folder))?;
    put_in_place(&folder, &files)?;
    // The copy that starts as administrator has an ordinary one beside it,
    // which the shortcuts name: the two stay the same version.
    let elevated = crate::autostart::admin_install_path()
        .is_some_and(|program| crate::autostart::same_file(&program, &folder.join(PROGRAM)));
    let ordinary = crate::autostart::install_path().filter(|program| elevated && program.is_file());
    if let Some(ordinary) = ordinary.as_deref().and_then(Path::parent) {
        let there = programs_in(ordinary);
        let files: Vec<_> = files
            .into_iter()
            .filter(|(name, _)| there.contains(name))
            .collect();
        let _ = crate::installer::place(ordinary, &files);
    }
    let mut state: State = crate::store::load(data_dir, FILE);
    state.previous = Some(Version::running());
    state.declined = None;
    let _ = crate::store::save(data_dir, FILE, &state);
    Ok(())
}

/// Whether the version before the last update is still there. Setting Tiddy
/// up again over an update takes it away.
pub fn has_older() -> bool {
    own_folder().is_ok_and(|folder| folder.join(marked(PROGRAM, "old")).is_file())
}

/// Puts the version before the last update back in place in `folder`.
fn put_back(folder: &Path) -> Result<(), String> {
    if !folder.join(marked(PROGRAM, "old")).is_file() {
        return Err("There is no earlier Tiddy to go back to.".to_owned());
    }
    for name in [PROGRAM, HELPER] {
        let old = folder.join(marked(name, "old"));
        if !old.is_file() {
            continue;
        }
        if !folder.join(name).exists() {
            // An update was cut short between its two steps.
            std::fs::rename(&old, folder.join(name)).map_err(|error| refused(&error))?;
            continue;
        }
        // The running program can be moved but not deleted, so the one
        // being replaced takes the place of the old one.
        let aside = folder.join(marked(name, "new"));
        std::fs::rename(&old, &aside).map_err(|error| refused(&error))?;
        if let Err(error) = swap_in(folder, name, &marked(name, "new")) {
            let _ = std::fs::rename(&aside, &old);
            return Err(refused(&error));
        }
    }
    Ok(())
}

/// Goes back to the version before the last update. It takes over at the
/// next start.
pub fn go_back(data_dir: &Path) -> Result<(), String> {
    put_back(&own_folder()?)?;
    let mut state: State = crate::store::load(data_dir, FILE);
    state.previous = None;
    state.declined = state.latest;
    let _ = crate::store::save(data_dir, FILE, &state);
    Ok(())
}

/// Starts the Tiddy that is now in place, with the rights and the arguments
/// of this one. It waits for this one to end, so the caller closes Tiddy
/// straight after.
pub fn start_new() -> bool {
    let Ok(folder) = own_folder() else {
        return false;
    };
    let mut arguments: Vec<_> = std::env::args_os().skip(1).collect();
    if let Some(at) = arguments.iter().position(|argument| argument == AFTER_FLAG) {
        arguments.drain(at..(at + 2).min(arguments.len()));
    }
    arguments.retain(|argument| argument != "--welcome");
    std::process::Command::new(folder.join(PROGRAM))
        .args(arguments)
        .arg(AFTER_FLAG)
        .arg(std::process::id().to_string())
        .spawn()
        .is_ok()
}

/// Waits for the Tiddy that started this one to end, for a while at most.
pub fn wait_for(process: u32) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };
    // SAFETY: the handle is only waited on and closed here. A process that
    // has already ended has none, which is just as well.
    unsafe {
        if let Ok(handle) = OpenProcess(PROCESS_SYNCHRONIZE, false, process) {
            WaitForSingleObject(handle, 15_000);
            let _ = CloseHandle(handle);
        }
    }
}

/// The time, in seconds since 1970.
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    #[test]
    fn versions_are_read_and_compared_by_number() {
        assert_eq!(version("v0.5.0"), version("0.5.0"));
        assert!(version("0.10.0") > version("0.9.9"));
        assert!(version("1.0.0") > version("0.99.99"));
        assert_eq!(version("0.6.1").to_string(), "0.6.1");
        for wrong in [
            "",
            "v",
            "1.2",
            "1.2.3.4",
            "1.2.3-beta",
            "1.2.+3",
            "../1.2.3",
            "1..2",
            "1.2.99999999999",
        ] {
            assert_eq!(Version::parse(wrong), None, "{wrong}");
        }
        assert_ne!(Version::running(), Version(0, 0, 0));
    }

    #[test]
    fn only_a_finished_release_counts() {
        assert_eq!(
            parse_latest(br#"{"tag_name":"v0.6.0","draft":false}"#),
            Some(version("0.6.0"))
        );
        assert_eq!(
            parse_latest(br#"{"tag_name":"v0.6.0","prerelease":true}"#),
            None
        );
        assert_eq!(parse_latest(br#"{"tag_name":"v0.6.0","draft":true}"#), None);
        assert_eq!(parse_latest(br#"{"tag_name":"nightly"}"#), None);
        assert_eq!(parse_latest(b"<html>"), None);
    }

    #[test]
    fn it_asks_once_a_day() {
        let state = State {
            checked: 1_000_000,
            ..State::default()
        };
        assert!(State::default().is_due(1_000_000));
        assert!(!state.is_due(1_000_000 + DAY - 1));
        assert!(state.is_due(1_000_000 + DAY));
        assert!(state.is_due(5));
    }

    #[test]
    fn only_a_newer_version_is_offered_and_one_gone_back_from_is_not_pointed_out() {
        let now = version("0.6.0");
        let with = |latest: &str| State {
            latest: Some(version(latest)),
            ..State::default()
        };
        assert_eq!(with("0.7.0").newer(now), Some(version("0.7.0")));
        assert_eq!(with("0.6.0").newer(now), None);
        assert_eq!(with("0.5.0").newer(now), None);
        let gone_back = State {
            declined: Some(version("0.7.0")),
            ..with("0.7.0")
        };
        assert_eq!(gone_back.newer(now), Some(version("0.7.0")));
        assert_eq!(gone_back.worth_pointing_out(now), None);
        let later = State {
            latest: Some(version("0.7.1")),
            ..gone_back
        };
        assert_eq!(later.worth_pointing_out(now), Some(version("0.7.1")));
    }

    #[test]
    fn the_state_survives_being_saved() {
        let dir = tempfile::tempdir().unwrap();
        let state = State {
            checked: 7,
            latest: Some(version("0.6.0")),
            previous: Some(version("0.5.0")),
            declined: None,
        };
        crate::store::save(dir.path(), FILE, &state).unwrap();
        assert_eq!(crate::store::load::<State>(dir.path(), FILE), state);
    }

    #[test]
    fn the_checksum_list_is_read_as_the_release_writes_it() {
        let sum = "AB".repeat(32);
        let list = format!(
            "{sum}  tiddy-helper.exe\r\n{}  tiddy.exe\r\n",
            "cd".repeat(32)
        );
        assert_eq!(sum_for(&list, "tiddy.exe"), Some("cd".repeat(32)));
        assert_eq!(sum_for(&list, "tiddy-helper.exe"), Some("ab".repeat(32)));
        assert_eq!(sum_for(&list, "other.exe"), None);
        assert_eq!(sum_for("abcd  tiddy.exe", "tiddy.exe"), None);
    }

    #[test]
    fn the_hash_is_sha_256() {
        assert_eq!(
            sha256(b"abc").unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    /// A folder that stands in for a release holding `program`.
    fn release(program: &[u8], sum_of: &[u8]) -> (tempfile::TempDir, Source) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("latest.json"), r#"{"tag_name":"v9.0.0"}"#).unwrap();
        std::fs::write(dir.path().join(PROGRAM), program).unwrap();
        std::fs::write(
            dir.path().join(SUMS),
            format!("{}  {PROGRAM}\r\n", sha256(sum_of).unwrap()),
        )
        .unwrap();
        let source = Source::Folder(dir.path().to_path_buf());
        (dir, source)
    }

    #[test]
    fn a_download_must_match_its_checksum() {
        let (_dir, good) = release(b"MZ new", b"MZ new");
        assert_eq!(good.latest(), Ok(version("9.0.0")));
        assert_eq!(
            download(&good, version("9.0.0"), &[PROGRAM]).unwrap(),
            [(PROGRAM, b"MZ new".to_vec())]
        );
        let (_dir, changed) = release(b"MZ bad", b"MZ new");
        assert!(
            download(&changed, version("9.0.0"), &[PROGRAM])
                .unwrap_err()
                .contains("checksum")
        );
        let (_dir, page) = release(b"<html>", b"<html>");
        assert!(download(&page, version("9.0.0"), &[PROGRAM]).is_err());
        // The helper is not in this release's list.
        assert!(download(&good, version("9.0.0"), &[PROGRAM, HELPER]).is_err());
    }

    #[test]
    fn an_update_keeps_the_old_version_and_can_be_undone() {
        let dir = tempfile::tempdir().unwrap();
        let read = |name: &str| std::fs::read(dir.path().join(name)).ok();
        std::fs::write(dir.path().join(PROGRAM), "one").unwrap();
        assert!(put_back(dir.path()).is_err());
        put_in_place(dir.path(), &[(PROGRAM, b"two".to_vec())]).unwrap();
        put_in_place(dir.path(), &[(PROGRAM, b"three".to_vec())]).unwrap();
        assert_eq!(read(PROGRAM).unwrap(), b"three");
        assert_eq!(read("tiddy.old.exe").unwrap(), b"two");
        assert_eq!(read("tiddy.new.exe"), None);
        put_back(dir.path()).unwrap();
        assert_eq!(read(PROGRAM).unwrap(), b"two");
        assert_eq!(read("tiddy.old.exe").unwrap(), b"three");
        assert_eq!(read("tiddy.new.exe"), None);
    }

    #[test]
    fn an_update_cut_short_between_its_two_steps_can_still_be_undone() {
        let dir = tempfile::tempdir().unwrap();
        // The program was moved away, and the new one never took its place.
        std::fs::write(dir.path().join(marked(PROGRAM, "old")), b"one").unwrap();
        put_back(dir.path()).unwrap();
        assert_eq!(std::fs::read(dir.path().join(PROGRAM)).unwrap(), b"one");
    }

    #[test]
    fn a_failed_update_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(PROGRAM), "one").unwrap();
        // The helper is not there to be replaced, so the second step fails.
        let files = [(PROGRAM, b"two".to_vec()), (HELPER, b"two".to_vec())];
        assert!(put_in_place(dir.path(), &files).is_err());
        assert_eq!(std::fs::read(dir.path().join(PROGRAM)).unwrap(), b"one");
        let left: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name())
            .collect();
        assert_eq!(left, [PROGRAM]);
    }

    #[test]
    fn the_helper_is_updated_only_where_it_is() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(programs_in(dir.path()), [PROGRAM]);
        std::fs::write(dir.path().join(HELPER), "one").unwrap();
        assert_eq!(programs_in(dir.path()), [PROGRAM, HELPER]);
    }

    /// Asks GitHub for real. Run by hand.
    #[test]
    #[ignore = "uses the network"]
    fn github_knows_the_latest_version_and_its_checksums() {
        let latest = Source::GitHub.latest().unwrap();
        println!("latest: {latest}");
        assert!(latest >= version("0.5.0"));
        let sums = Source::GitHub.file(latest, SUMS, MOST_TEXT).unwrap();
        let sums = String::from_utf8_lossy(&sums).into_owned();
        assert!(
            sum_for(&sums, PROGRAM).is_some() && sum_for(&sums, HELPER).is_some(),
            "{sums}"
        );
    }
}
