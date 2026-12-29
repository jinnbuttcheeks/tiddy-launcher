//! Installing Tiddy into a folder the owner chooses, and removing it again.
//!
//! An installed Tiddy is two programs in one folder, a way to start at
//! sign-in, up to two shortcuts, and an entry in Windows' own list of apps,
//! which also remembers the folder. All of it belongs to this account, so
//! none of it needs administrator rights. Only a Tiddy that starts as
//! administrator has more: a copy under Program Files.
//!
//! `TiddySetup.exe` is `tiddy.exe` itself with the admin helper and a short
//! trailer put after its end. What it installs is the part before that,
//! byte for byte the `tiddy.exe` of the release.

use std::os::windows::process::CommandExt;
use std::path::{Component, Path, PathBuf, Prefix};

use winreg::RegKey;
use winreg::enums::HKEY_CURRENT_USER;

use crate::autostart;
use crate::trimmer::helper;

const PROGRAM: &str = "tiddy.exe";
/// Marks the end of a setup program, after the lengths of its two parts.
const MARK: &[u8; 16] = b"TIDDY-SETUP-0001";
/// The two lengths and the mark.
const TRAILER: usize = 8 + 8 + MARK.len();
/// Windows' own list of installed apps, for this account.
const APPS: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";
/// Keeps a console window from flashing up when a command-line tool is run.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// The flag that opens the window for removing Tiddy.
pub const REMOVE_FLAG: &str = "--remove";
/// The flag of the step of it that needs administrator rights.
pub const REMOVE_ELEVATED_FLAG: &str = "--remove-elevated";

// ----- the programs ------------------------------------------------------------

/// One setup program out of the two programs.
pub fn pack(program: &[u8], helper: &[u8]) -> Vec<u8> {
    let mut whole = Vec::with_capacity(program.len() + helper.len() + TRAILER);
    whole.extend_from_slice(program);
    whole.extend_from_slice(helper);
    whole.extend_from_slice(&(program.len() as u64).to_le_bytes());
    whole.extend_from_slice(&(helper.len() as u64).to_le_bytes());
    whole.extend_from_slice(MARK);
    whole
}

/// The lengths of the two programs in a setup program of `length` bytes that
/// ends in `end`. `None` if it is not one.
fn lengths(length: u64, end: &[u8]) -> Option<(usize, usize)> {
    let trailer = end.get(end.len().checked_sub(TRAILER)?..)?;
    if &trailer[16..] != MARK {
        return None;
    }
    let number = |at: usize| trailer[at..at + 8].try_into().ok().map(u64::from_le_bytes);
    let (program, helper) = (number(0)?, number(8)?);
    let whole = program.checked_add(helper)?.checked_add(TRAILER as u64)?;
    (whole == length).then_some((program as usize, helper as usize))
}

/// The two programs in a setup program, or `None` if `whole` is not one.
fn unpack(whole: &[u8]) -> Option<(&[u8], &[u8])> {
    let (program, helper) = lengths(whole.len() as u64, whole)?;
    Some((&whole[..program], &whole[program..program + helper]))
}

/// Whether the running program is a setup program. Reads only its end.
pub fn is_setup() -> bool {
    use std::io::{Read, Seek, SeekFrom};
    let read = || -> std::io::Result<(u64, [u8; TRAILER])> {
        let mut file = std::fs::File::open(std::env::current_exe()?)?;
        let length = file.metadata()?.len();
        file.seek(SeekFrom::End(-(TRAILER as i64)))?;
        let mut end = [0; TRAILER];
        file.read_exact(&mut end)?;
        Ok((length, end))
    };
    read().is_ok_and(|(length, end)| lengths(length, &end).is_some())
}

/// A program's file name and what is in it.
pub type Program = (&'static str, Vec<u8>);

/// The programs the running one can install: Tiddy itself, always first,
/// and the admin helper if it is packed in or lies beside it.
pub fn own_programs() -> Result<Vec<Program>, String> {
    let running = std::env::current_exe().map_err(|error| error.to_string())?;
    let whole = std::fs::read(&running)
        .map_err(|error| format!("{} could not be read: {error}", running.display()))?;
    if let Some((program, helper)) = unpack(&whole) {
        return Ok(vec![
            (PROGRAM, program.to_vec()),
            (helper::EXE, helper.to_vec()),
        ]);
    }
    let mut programs = vec![(PROGRAM, whole)];
    if let Some(helper) = running
        .parent()
        .and_then(|folder| std::fs::read(folder.join(helper::EXE)).ok())
    {
        programs.push((helper::EXE, helper));
    }
    Ok(programs)
}

fn beside(name: &str, mark: &str) -> String {
    format!("{}.{mark}.exe", name.trim_end_matches(".exe"))
}

/// Writes `programs` into `folder`, replacing the ones there. Everything is
/// written out before anything is replaced, so a full disk changes nothing.
pub fn place(folder: &Path, programs: &[Program]) -> Result<(), String> {
    use std::io::Write;
    let failed = |error: std::io::Error| {
        for (name, _) in programs {
            let _ = std::fs::remove_file(folder.join(beside(name, "new")));
        }
        format!("Tiddy could not be put in {}: {error}", folder.display())
    };
    for (name, bytes) in programs {
        std::fs::File::create(folder.join(beside(name, "new")))
            .and_then(|mut file| file.write_all(bytes).and_then(|()| file.sync_all()))
            .map_err(failed)?;
    }
    for (at, (name, _)) in programs.iter().enumerate() {
        let (current, fresh, old) = (
            folder.join(name),
            folder.join(beside(name, "new")),
            folder.join(beside(name, "old")),
        );
        // A program that is running can be moved, though not replaced.
        let moved = current.is_file();
        let swapped = if moved {
            std::fs::rename(&current, &old)
        } else {
            Ok(())
        }
        .and_then(|()| {
            std::fs::rename(&fresh, &current).inspect_err(|_| {
                if moved {
                    let _ = std::fs::rename(&old, &current);
                }
            })
        });
        if let Err(error) = swapped {
            // Those before it go back too: the programs belong together.
            for (done, _) in &programs[..at] {
                let _ = std::fs::rename(folder.join(beside(done, "old")), folder.join(done));
            }
            return Err(failed(error));
        }
    }
    for (name, _) in programs {
        // Still there if it is running, and replaced the next time.
        let _ = std::fs::remove_file(folder.join(beside(name, "old")));
    }
    Ok(())
}

// ----- the folder --------------------------------------------------------------

/// The folder to install to when the owner picks `picked`: one of Tiddy's
/// own inside it, unless it is that already.
pub fn folder_in(picked: &Path) -> PathBuf {
    let own = picked
        .file_name()
        .is_some_and(|last| last.eq_ignore_ascii_case(autostart::name()));
    if own {
        picked.to_path_buf()
    } else {
        picked.join(autostart::name())
    }
}

/// Whether `path` is `folder` or inside it, whatever the case.
fn is_within(path: &Path, folder: &Path) -> bool {
    let mut path = path.components();
    folder.components().all(|part| {
        path.next()
            .is_some_and(|own| own.as_os_str().eq_ignore_ascii_case(part.as_os_str()))
    })
}

/// Whether Tiddy can be installed to `folder`; if not, the reason, for the
/// owner. Looks at what is there and leaves nothing behind.
pub fn check_folder(folder: &Path) -> Result<(), String> {
    let drive = match folder.components().next() {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Prefix::Disk(letter) => letter,
            _ => return Err("Choose a folder on one of this PC's own drives.".to_owned()),
        },
        _ => return Err("Choose a folder on one of this PC's own drives.".to_owned()),
    };
    if !folder.is_absolute() || folder.components().any(|part| part == Component::ParentDir) {
        return Err("Choose a folder on one of this PC's own drives.".to_owned());
    }
    if is_network_drive(drive) {
        return Err(
            "Choose a drive in this PC. A network drive may be away at sign-in.".to_owned(),
        );
    }
    if folder.to_string_lossy().contains(['%', '"']) {
        return Err("Choose a folder without % in its name.".to_owned());
    }
    for name in [
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramW6432",
        "SystemRoot",
    ] {
        if std::env::var_os(name).is_some_and(|base| is_within(folder, Path::new(&base))) {
            return Err(
                "Only administrators can change that folder, so Tiddy could not update itself there."
                    .to_owned(),
            );
        }
    }
    if is_within(folder, &crate::store::data_dir()) {
        return Err("Tiddy keeps its settings there. Choose another folder.".to_owned());
    }
    if folder.exists() && !folder.is_dir() {
        return Err("There is a file of that name. Choose another folder.".to_owned());
    }
    if let Ok(mut inside) = std::fs::read_dir(folder)
        && inside.next().is_some()
        && !folder.join(PROGRAM).is_file()
    {
        return Err("That folder already holds other files. Choose another.".to_owned());
    }
    // The nearest folder there is has to let a folder be made in it.
    let near = folder
        .ancestors()
        .find(|part| part.is_dir())
        .ok_or("That drive is not there.")?;
    let probe = near.join(format!("tiddy-{}.tmp", std::process::id()));
    std::fs::create_dir(&probe)
        .map_err(|_| "Windows does not let this account write there. Choose another.".to_owned())?;
    let _ = std::fs::remove_dir(probe);
    Ok(())
}

fn is_network_drive(letter: u8) -> bool {
    use windows::Win32::Storage::FileSystem::GetDriveTypeW;
    use windows::core::HSTRING;
    /// What Windows calls a drive on another computer.
    const REMOTE: u32 = 4;
    let root = HSTRING::from(format!("{}:\\", char::from(letter)));
    // SAFETY: the string is null-terminated and outlives the call.
    unsafe { GetDriveTypeW(&root) == REMOTE }
}

/// Makes `folder` if it is not there. Outside this account's own files,
/// where other accounts could otherwise change what is in it, only this
/// account, administrators and Windows get to.
fn make_folder(folder: &Path) -> Result<(), String> {
    if folder.is_dir() {
        return Ok(());
    }
    let failed = |error: String| format!("{} could not be made: {error}", folder.display());
    let own =
        std::env::var_os("USERPROFILE").is_some_and(|home| is_within(folder, Path::new(&home)));
    if own {
        return std::fs::create_dir_all(folder).map_err(|error| failed(error.to_string()));
    }
    if let Some(parent) = folder.parent() {
        std::fs::create_dir_all(parent).map_err(|error| failed(error.to_string()))?;
    }
    make_private_folder(folder).map_err(failed)
}

fn make_private_folder(folder: &Path) -> Result<(), String> {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
    use windows::Win32::Storage::FileSystem::CreateDirectoryW;
    use windows::core::HSTRING;

    let access = HSTRING::from(format!(
        "D:P(A;OICI;FA;;;{})(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)",
        helper::own_sid()?
    ));
    // SAFETY: the descriptor is allocated by Windows, used only for the one
    // call and then freed; the strings outlive the calls.
    unsafe {
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            &access,
            SDDL_REVISION_1,
            &mut descriptor,
            None,
        )
        .map_err(|error| error.to_string())?;
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: false.into(),
        };
        let made = CreateDirectoryW(&HSTRING::from(folder.as_os_str()), Some(&attributes));
        let _ = LocalFree(Some(HLOCAL(descriptor.0)));
        made.map_err(|error| error.to_string())
    }
}

// ----- Windows' list of apps -----------------------------------------------------

/// What Windows' list of apps says about an installed Tiddy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub folder: PathBuf,
    pub version: String,
}

fn entry() -> Option<Entry> {
    let key = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(format!(r"{APPS}\{}", autostart::name()))
        .ok()?;
    let folder = PathBuf::from(key.get_value::<String, _>("InstallLocation").ok()?);
    folder.is_absolute().then(|| Entry {
        folder,
        version: key.get_value("DisplayVersion").unwrap_or_default(),
    })
}

/// The folder Tiddy was installed to, as Windows' list of apps has it.
pub fn recorded_folder() -> Option<PathBuf> {
    entry().map(|entry| entry.folder)
}

/// Puts Tiddy in Windows' list of apps, with `program` as the copy that
/// removes it. The folder stays the one the ordinary copy is in.
pub fn record(program: &Path) -> std::io::Result<()> {
    let folder = autostart::install_path()
        .and_then(|path| path.parent().map(Path::to_path_buf))
        .unwrap_or_default();
    record_in(&folder, program)
}

fn record_in(folder: &Path, program: &Path) -> std::io::Result<()> {
    let (key, _) = RegKey::predef(HKEY_CURRENT_USER)
        .create_subkey(format!(r"{APPS}\{}", autostart::name()))?;
    let shown = program.display();
    key.set_value("DisplayName", &autostart::name())?;
    key.set_value("DisplayVersion", &env!("CARGO_PKG_VERSION"))?;
    key.set_value("Publisher", &"Tiddy")?;
    key.set_value("DisplayIcon", &format!("{shown},0"))?;
    key.set_value("InstallLocation", &folder.to_string_lossy().as_ref())?;
    key.set_value("UninstallString", &format!("\"{shown}\" {REMOVE_FLAG}"))?;
    key.set_value("URLInfoAbout", &env!("CARGO_PKG_REPOSITORY"))?;
    key.set_value("NoModify", &1_u32)?;
    key.set_value("NoRepair", &1_u32)?;
    let size = std::fs::metadata(program).map_or(0, |data| data.len() / 1024);
    key.set_value("EstimatedSize", &(size as u32))
}

/// Brings Windows' list of apps up to date after Tiddy updated itself, and
/// adds a Tiddy installed before there was an entry. Does nothing for a copy
/// that is not the installed one.
pub fn refresh_record() {
    let Ok(running) = std::env::current_exe() else {
        return;
    };
    let installed = [autostart::install_path(), autostart::admin_install_path()]
        .into_iter()
        .flatten()
        .any(|path| autostart::same_file(&path, &running));
    if installed && entry().is_none_or(|entry| entry.version != env!("CARGO_PKG_VERSION")) {
        let _ = record(&running);
    }
}

/// The Tiddy that is installed for this account, if there is one.
pub fn installed() -> Option<Entry> {
    let there = |entry: &Entry| entry.folder.join(PROGRAM).is_file();
    entry().filter(there).or_else(|| {
        let earlier = Entry {
            folder: autostart::default_folder()?,
            version: String::new(),
        };
        there(&earlier).then_some(earlier)
    })
}

// ----- shortcuts -----------------------------------------------------------------

fn start_menu_link() -> Option<PathBuf> {
    use windows::Win32::UI::Shell::FOLDERID_Programs;
    crate::apps::known_folder(&FOLDERID_Programs).map(|folder| folder.join(link_name()))
}

fn desktop_link() -> Option<PathBuf> {
    crate::apps::desktop_dir().map(|folder| folder.join(link_name()))
}

fn link_name() -> String {
    format!("{}.lnk", autostart::name())
}

/// The flag Tiddy's own shortcuts start it with.
pub const START_FLAG: &str = "--start";

/// Writes the shortcut `link`, which starts Tiddy at `program`.
fn write_link(link: &Path, program: &Path) -> windows::core::Result<()> {
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        IPersistFile,
    };
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    use windows::core::{HSTRING, Interface, w};

    // SAFETY: COM is initialised on this thread before use, which may be
    // done more than once; every string outlives the call it is passed to.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let shortcut: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let program_name = HSTRING::from(program.as_os_str());
        shortcut.SetPath(&program_name)?;
        shortcut.SetArguments(&HSTRING::from(START_FLAG))?;
        shortcut.SetDescription(w!("The launcher at the top of your screen"))?;
        shortcut.SetIconLocation(&program_name, 0)?;
        if let Some(folder) = program.parent() {
            shortcut.SetWorkingDirectory(&HSTRING::from(folder.as_os_str()))?;
        }
        let file: IPersistFile = shortcut.cast()?;
        file.Save(&HSTRING::from(link.as_os_str()), true)
    }
}

/// Whether `link` is a shortcut to a Tiddy, so it may be replaced or removed.
fn is_own_link(link: &Path) -> bool {
    crate::admin::read_link(link)
        .and_then(|link| link.path)
        .and_then(|path| {
            path.file_name()
                .map(|name| name.eq_ignore_ascii_case(PROGRAM))
        })
        .unwrap_or(false)
}

/// Makes the shortcut `link` to `program`, or takes it away.
fn set_link(link: Option<PathBuf>, program: &Path, wanted: bool) -> Result<(), String> {
    let Some(link) = link else {
        return Ok(());
    };
    if link.exists() && !is_own_link(&link) {
        return Ok(());
    }
    if wanted {
        write_link(&link, program)
            .map_err(|error| format!("The shortcut {} was not made: {error}", link.display()))
    } else {
        let _ = std::fs::remove_file(link);
        Ok(())
    }
}

/// Which shortcuts there are now: Start menu, Desktop.
pub fn links() -> (bool, bool) {
    let own = |link: Option<PathBuf>| link.is_some_and(|link| is_own_link(&link));
    (own(start_menu_link()), own(desktop_link()))
}

// ----- a running Tiddy -------------------------------------------------------------

/// The processes, other than this one, whose program is `program`.
fn running_from(program: &Path) -> Vec<u32> {
    let name = program
        .file_name()
        .map(|name| name.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    crate::router::open::processes()
        .into_iter()
        .filter(|process| process.program == name && process.id != std::process::id())
        .filter(|process| {
            let path = crate::peek::window::program_of(process.id);
            autostart::same_file(Path::new(&path), program)
        })
        .map(|process| process.id)
        .collect()
}

/// Closes the Tiddy that runs from `program`: asks its windows to close, so
/// it can put back what it changed for as long as it runs, and ends it only
/// if it does not. True if none is left. Never touches any other program.
pub fn stop(program: &Path) -> bool {
    use std::time::{Duration, Instant};
    use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WPARAM};
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WM_CLOSE,
    };
    use windows::core::BOOL;

    unsafe extern "system" fn close(window: HWND, wanted: LPARAM) -> BOOL {
        // SAFETY: `wanted` is the list `stop` passes, which outlives the
        // enumeration; the messages carry nothing.
        unsafe {
            let wanted = &*(wanted.0 as *const Vec<u32>);
            let mut id = 0;
            GetWindowThreadProcessId(window, Some(&mut id));
            if wanted.contains(&id) && IsWindowVisible(window).as_bool() {
                let _ = PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
        true.into()
    }

    let left = running_from(program);
    if left.is_empty() {
        return true;
    }
    // SAFETY: the callback only reads the list, which outlives the call.
    unsafe {
        let _ = EnumWindows(Some(close), LPARAM(std::ptr::from_ref(&left) as isize));
    }
    let gone = |within: Duration| {
        let since = Instant::now();
        while since.elapsed() < within {
            if running_from(program).is_empty() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        false
    };
    if gone(Duration::from_secs(5)) {
        return true;
    }
    for id in running_from(program) {
        // SAFETY: the handle is used for the one call and closed. Windows
        // refuses one for a Tiddy with more rights than this one.
        unsafe {
            if let Ok(process) = OpenProcess(PROCESS_TERMINATE, false, id) {
                let _ = TerminateProcess(process, 0);
                let _ = CloseHandle(process);
            }
        }
    }
    gone(Duration::from_secs(3))
}

// ----- installing --------------------------------------------------------------------

/// What the owner chose in the setup window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choices {
    pub folder: PathBuf,
    pub sign_in: bool,
    pub start_menu: bool,
    pub desktop: bool,
}

/// What came of installing: Tiddy is in place, with anything that did not
/// work out beside that.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Installed {
    pub notes: Vec<String>,
}

/// Installs Tiddy as `choices` say. An error means that it is not
/// installed. Where another folder held it before, its programs go from
/// there.
pub fn install(choices: &Choices) -> Result<Installed, String> {
    let folder = &choices.folder;
    check_folder(folder)?;
    let programs = own_programs()?;
    let running = std::env::current_exe().map_err(|error| error.to_string())?;
    let program = folder.join(PROGRAM);
    let before = installed().map(|entry| entry.folder);

    make_folder(folder)?;
    if !autostart::same_file(&running, &program) {
        if !stop(&program) {
            return Err(
                "The Tiddy that is running did not close. Close it and try again.".to_owned(),
            );
        }
        place(folder, &programs)?;
    }
    record_in(folder, &program)
        .map_err(|error| format!("Windows did not note where Tiddy is: {error}"))?;

    let data_dir = crate::store::data_dir();
    if crate::setup::is_first_run(&data_dir) {
        crate::setup::write_settings(&data_dir);
    }
    let mut done = Installed::default();
    let mut note = |result: Result<(), String>| done.notes.extend(result.err());
    note(set_link(start_menu_link(), &program, choices.start_menu));
    note(set_link(desktop_link(), &program, choices.desktop));
    note(if choices.sign_in {
        sign_in_from(&program)
    } else {
        autostart::disable();
        match autostart::method() {
            None => Ok(()),
            Some(_) => {
                Err("Tiddy still starts at sign-in: Windows would not change that.".to_owned())
            }
        }
    });

    if let Some(before) = before.filter(|before| !autostart::same_file(before, folder)) {
        let earlier = before.join(PROGRAM);
        if !autostart::same_file(&running, &earlier) && stop(&earlier) {
            clear_folder(&before);
        }
    }
    Ok(done)
}

/// Has the installed copy at `program` start at sign-in. A Tiddy that starts
/// as administrator is brought up to date under Program Files, for which
/// Windows asks the owner. The installed copy does that itself, so that what
/// ends up there is Tiddy alone and not the setup program.
fn sign_in_from(program: &Path) -> Result<(), String> {
    if autostart::wants_admin() {
        autostart::run_elevated(program, "--register-admin-task")?;
        let current =
            autostart::admin_install_path().is_some_and(|admin| same_contents(&admin, program));
        return if autostart::is_admin_task() && current {
            Ok(())
        } else {
            Err("The copy that starts as administrator was not updated.".to_owned())
        };
    }
    autostart::register().map(|_| ())
}

fn same_contents(a: &Path, b: &Path) -> bool {
    matches!((std::fs::read(a), std::fs::read(b)), (Ok(a), Ok(b)) if a == b)
}

/// Starts the installed Tiddy with the rights it is meant to have.
pub fn start(welcome: bool) -> Result<(), String> {
    if autostart::wants_admin() && autostart::is_admin_task() && autostart::start_task() {
        return Ok(());
    }
    let program = autostart::install_path().ok_or("Tiddy was not found.")?;
    let folder = program.parent().unwrap_or(Path::new("")).to_path_buf();
    let arguments: Vec<String> = welcome
        .then(|| "--welcome".to_owned())
        .into_iter()
        .collect();
    crate::launch::start_program_as_user(&program, &arguments, &folder)
}

// ----- removing ----------------------------------------------------------------------

/// What Tiddy leaves in its folders, by name. Nothing else is ever deleted
/// from a folder the owner chose.
fn own_files() -> Vec<String> {
    let mut names = vec!["tiddy-task.xml".to_owned()];
    for name in [PROGRAM, helper::EXE] {
        names.push(name.to_owned());
        names.push(beside(name, "old"));
        names.push(beside(name, "new"));
    }
    names
}

/// Deletes Tiddy's own files from `folder`, and the folder if that leaves it
/// empty. True if none of them is left.
fn clear_folder(folder: &Path) -> bool {
    let mut clear = true;
    for name in own_files() {
        let file = folder.join(name);
        if file.exists() {
            clear &= std::fs::remove_file(file).is_ok();
        }
    }
    let _ = std::fs::remove_dir(folder);
    clear
}

/// What the owner chose in the window for removing Tiddy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Removal {
    /// Put back what the Optimize tab changed first.
    pub undo_changes: bool,
    /// Delete the settings, notes and covers too.
    pub delete_settings: bool,
}

/// How many of the Optimize tab's changes are still in force.
pub fn changes_in_force() -> usize {
    crate::trimmer::journal::Journal::in_data_folders(&crate::store::data_dir())
        .outstanding()
        .len()
}

/// Whether removing Tiddy has a part that needs administrator rights.
fn has_admin_part() -> bool {
    !autostart::is_pretend()
        && (autostart::admin_install_path().is_some_and(|path| path.is_file())
            || helper::installed_path().is_file()
            || autostart::is_admin_task())
}

/// Removes Tiddy as `choices` say. An error says what was left; the steps
/// that ask the owner for something come first, so refusing one leaves
/// everything as it was.
pub fn remove(choices: Removal) -> Result<(), String> {
    let running = std::env::current_exe().map_err(|error| error.to_string())?;
    if choices.undo_changes && changes_in_force() > 0 {
        let done = crate::trimmer::run::carry_out(
            &crate::store::data_dir(),
            &[helper::Request::RestoreAll],
        );
        if changes_in_force() > 0 && !autostart::is_pretend() {
            // Without the admin helper the rest needs Windows to ask.
            autostart::run_elevated(&running, "--trimmer-revert-all")?;
        }
        if changes_in_force() > 0 {
            return Err(format!(
                "Tiddy was not removed. Some of Optimize's changes could not be put back. {}",
                done.failures.join(" ")
            ));
        }
    }
    // The record of what to put back is among the settings.
    if choices.delete_settings && changes_in_force() > 0 {
        return Err(
            "Tiddy was not removed. Put Optimize's changes back first, or keep the settings."
                .to_owned(),
        );
    }
    if has_admin_part() {
        autostart::run_elevated(&running, REMOVE_ELEVATED_FLAG)
            .map_err(|_| "Tiddy was not removed: Windows did not get permission.".to_owned())?;
        if has_admin_part() {
            return Err("The part of Tiddy under Program Files could not be removed.".to_owned());
        }
    }

    let program = autostart::install_path().ok_or("Tiddy's folder was not found.")?;
    if !stop(&program) {
        return Err("The Tiddy that is running did not close. Close it and try again.".to_owned());
    }
    autostart::disable();
    if autostart::method().is_some() {
        return Err("Windows would not stop Tiddy from starting at sign-in.".to_owned());
    }
    let _ = set_link(start_menu_link(), &program, false);
    let _ = set_link(desktop_link(), &program, false);
    if let Some(folder) = program.parent()
        && !clear_folder(folder)
    {
        return Err(format!(
            "Some of Tiddy's files in {} are in use. Try again in a moment.",
            folder.display()
        ));
    }
    if choices.delete_settings {
        delete_settings()?;
    }
    // Last, so that anything that went wrong can be tried again from there.
    RegKey::predef(HKEY_CURRENT_USER)
        .delete_subkey_all(format!(r"{APPS}\{}", autostart::name()))
        .or_else(|error| match error.kind() {
            std::io::ErrorKind::NotFound => Ok(()),
            _ => Err(format!("Windows still lists Tiddy among its apps: {error}")),
        })
}

fn delete_settings() -> Result<(), String> {
    let mut folders = vec![crate::store::data_dir()];
    // The second copy of the Optimize tab's record.
    folders.extend(std::env::var_os("APPDATA").map(|base| PathBuf::from(base).join("Tiddy")));
    for folder in folders.iter().filter(|folder| folder.is_dir()) {
        std::fs::remove_dir_all(folder)
            .map_err(|error| format!("Tiddy is gone, but not all of its settings: {error}"))?;
    }
    Ok(())
}

/// The part of removing Tiddy that needs administrator rights: the copy and
/// the helper under Program Files, and their tasks. Everything it touches
/// has a fixed place; nothing is taken from the command line.
pub fn remove_elevated() -> Result<(), String> {
    if autostart::is_pretend() {
        return Err("A test copy has no part under Program Files.".to_owned());
    }
    let program = autostart::admin_install_path().ok_or("Program Files could not be found.")?;
    if autostart::is_admin_task() {
        autostart::disable();
    }
    stop(&program);
    helper::uninstall_elevated()?;
    match program.parent() {
        Some(folder) if !clear_folder(folder) => Err("Some files are in use.".to_owned()),
        _ => Ok(()),
    }
}

/// Carries on from a copy in the temporary folder, so that the installed
/// programs are not in use while they are removed. True if that copy has
/// taken over and this one should end.
pub fn move_aside() -> bool {
    let Ok(running) = std::env::current_exe() else {
        return false;
    };
    let folder = aside_folder(std::process::id());
    if is_aside(&running) || std::fs::create_dir(&folder).is_err() {
        return false;
    }
    let copy = folder.join(PROGRAM);
    let started = std::fs::copy(&running, &copy).is_ok()
        && std::process::Command::new(&copy)
            .args(std::env::args_os().skip(1))
            .current_dir(std::env::temp_dir())
            .spawn()
            .is_ok();
    if !started {
        let _ = std::fs::remove_dir_all(folder);
    }
    started
}

const ASIDE: &str = "tiddy-remove-";

fn aside_folder(id: u32) -> PathBuf {
    std::env::temp_dir().join(format!("{ASIDE}{id}"))
}

fn is_aside(program: &Path) -> bool {
    program
        .parent()
        .and_then(Path::file_name)
        .is_some_and(|name| name.to_string_lossy().starts_with(ASIDE))
}

/// Deletes the copy in the temporary folder once this process has ended. A
/// program cannot delete itself, so a Windows command waits for that.
pub fn clean_up_aside() {
    let Ok(running) = std::env::current_exe() else {
        return;
    };
    let Some(folder) = running.parent().filter(|_| is_aside(&running)) else {
        return;
    };
    let folder = folder.display();
    let _ = std::process::Command::new(crate::trimmer::windows::system_dir().join("cmd.exe"))
        .raw_arg(format!(
            "/d /c \"for /l %i in (1,1,20) do @if exist \"{folder}\" (ping -n 2 127.0.0.1 >nul & rd /s /q \"{folder}\")\""
        ))
        .current_dir(crate::trimmer::windows::system_dir())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_setup_program_gives_back_both_programs_as_they_were() {
        let whole = pack(b"MZ tiddy", b"MZ helper!");
        assert!(whole.starts_with(b"MZ tiddy"));
        assert_eq!(
            unpack(&whole),
            Some((b"MZ tiddy".as_slice(), b"MZ helper!".as_slice()))
        );
    }

    #[test]
    fn other_programs_and_cut_off_ones_are_not_setup_programs() {
        let whole = pack(b"MZ tiddy", b"MZ helper!");
        assert_eq!(unpack(b"MZ tiddy"), None);
        assert_eq!(unpack(b""), None);
        assert_eq!(unpack(&whole[1..]), None);
        assert_eq!(unpack(&whole[..whole.len() - 1]), None);
        let mut long = whole;
        let at = long.len() - TRAILER;
        long[at..at + 8].copy_from_slice(&u64::MAX.to_le_bytes());
        assert_eq!(unpack(&long), None);
    }

    #[test]
    fn a_picked_folder_gets_one_of_tiddys_own_inside() {
        assert_eq!(
            folder_in(Path::new(r"D:\Apps")),
            Path::new(r"D:\Apps\Tiddy")
        );
        assert_eq!(folder_in(Path::new(r"C:\")), Path::new(r"C:\Tiddy"));
        assert_eq!(folder_in(Path::new(r"D:\tiddy")), Path::new(r"D:\tiddy"));
    }

    #[test]
    fn being_within_a_folder_goes_by_whole_names() {
        assert!(is_within(
            Path::new(r"c:\program files\Tiddy"),
            Path::new(r"C:\Program Files")
        ));
        assert!(!is_within(
            Path::new(r"C:\Program Files 2\Tiddy"),
            Path::new(r"C:\Program Files")
        ));
        assert!(!is_within(
            Path::new(r"C:\"),
            Path::new(r"C:\Program Files")
        ));
    }

    #[test]
    fn folders_that_would_not_work_are_refused() {
        let files = std::env::var("ProgramFiles").unwrap();
        for folder in [
            r"Tiddy",
            r"\\server\share\Tiddy",
            r"C:\100%\Tiddy",
            r"C:\Users\..\Tiddy",
            &format!(r"{files}\Tiddy"),
        ] {
            assert!(check_folder(Path::new(folder)).is_err(), "{folder}");
        }
        assert!(check_folder(&crate::store::data_dir()).is_err());
    }

    #[test]
    fn a_folder_with_other_files_is_refused_and_one_with_tiddy_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("Tiddy");
        assert_eq!(check_folder(&folder), Ok(()));
        assert!(!folder.exists());
        std::fs::create_dir(&folder).unwrap();
        assert_eq!(check_folder(&folder), Ok(()));
        std::fs::write(folder.join("holiday.jpg"), b"x").unwrap();
        assert!(check_folder(&folder).is_err());
        std::fs::write(folder.join(PROGRAM), b"x").unwrap();
        assert_eq!(check_folder(&folder), Ok(()));
    }

    #[test]
    fn placing_replaces_the_programs_and_clearing_leaves_other_files() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("Tiddy");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join(PROGRAM), b"one").unwrap();
        std::fs::write(folder.join("mine.txt"), b"keep").unwrap();
        place(
            &folder,
            &[(PROGRAM, b"two".to_vec()), (helper::EXE, b"help".to_vec())],
        )
        .unwrap();
        assert_eq!(std::fs::read(folder.join(PROGRAM)).unwrap(), b"two");
        assert_eq!(std::fs::read(folder.join(helper::EXE)).unwrap(), b"help");
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 3);

        assert!(clear_folder(&folder));
        assert_eq!(std::fs::read(folder.join("mine.txt")).unwrap(), b"keep");
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);
        std::fs::remove_file(folder.join("mine.txt")).unwrap();
        assert!(clear_folder(&folder));
        assert!(!folder.exists());
    }

    #[test]
    fn a_program_that_cannot_be_replaced_stays_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(PROGRAM), b"one").unwrap();
        // A folder in the way of the second program's new file.
        std::fs::create_dir(dir.path().join(beside(helper::EXE, "new"))).unwrap();
        let programs = [(PROGRAM, b"two".to_vec()), (helper::EXE, b"help".to_vec())];
        assert!(place(dir.path(), &programs).is_err());
        assert_eq!(std::fs::read(dir.path().join(PROGRAM)).unwrap(), b"one");
        assert!(!dir.path().join(beside(PROGRAM, "new")).exists());
    }

    #[test]
    fn when_the_second_program_cannot_be_replaced_the_first_goes_back() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(PROGRAM), b"one").unwrap();
        // A folder with something in it where the second program goes.
        std::fs::create_dir(dir.path().join(helper::EXE)).unwrap();
        std::fs::write(dir.path().join(helper::EXE).join("x"), b"x").unwrap();
        let programs = [(PROGRAM, b"two".to_vec()), (helper::EXE, b"help".to_vec())];
        assert!(place(dir.path(), &programs).is_err());
        assert_eq!(std::fs::read(dir.path().join(PROGRAM)).unwrap(), b"one");
    }

    #[test]
    fn a_private_folder_can_be_written_to_by_this_account() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("Tiddy");
        make_private_folder(&folder).unwrap();
        std::fs::write(folder.join("a"), b"x").unwrap();
        assert!(make_private_folder(&folder).is_err());
    }

    #[test]
    fn a_shortcut_starts_the_program_it_was_made_for() {
        let dir = tempfile::tempdir().unwrap();
        let (program, link) = (dir.path().join(PROGRAM), dir.path().join("Tiddy.lnk"));
        std::fs::write(&program, b"x").unwrap();
        write_link(&link, &program).unwrap();
        let read = crate::admin::read_link(&link).unwrap();
        assert_eq!(read.arguments, START_FLAG);
        assert!(is_own_link(&link));
        set_link(Some(link.clone()), &program, false).unwrap();
        assert!(!link.exists());
    }

    #[test]
    fn another_programs_shortcut_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let (other, link) = (dir.path().join("other.exe"), dir.path().join("Tiddy.lnk"));
        std::fs::write(&other, b"x").unwrap();
        write_link(&link, &other).unwrap();
        for wanted in [true, false] {
            set_link(Some(link.clone()), &dir.path().join(PROGRAM), wanted).unwrap();
            assert!(link.exists() && !is_own_link(&link));
        }
    }

    #[test]
    fn only_the_copy_in_the_temporary_folder_cleans_itself_up() {
        assert!(is_aside(&aside_folder(7).join(PROGRAM)));
        assert!(!is_aside(Path::new(r"C:\Apps\Tiddy\tiddy.exe")));
    }
}
