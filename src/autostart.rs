//! Starting Tiddy when the owner signs in.
//!
//! The preferred way is a Task Scheduler task with a logon trigger, which
//! starts sooner after sign-in than the registry's Run list. If Windows will
//! not let this account create such a task, the Run list is used instead.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::trimmer::windows::{is_elevated, run_tool, system_dir};

/// The name of the scheduled task, the Run list entry, the entry in Windows'
/// list of apps, the shortcuts and the program folders.
pub fn name() -> &'static str {
    if is_pretend() { "Tiddy Test" } else { "Tiddy" }
}

/// Whether this Tiddy only pretends to be installed, for testing: it goes by
/// another name everywhere, so the owner's own copy is left alone, and it
/// never asks for administrator rights.
pub fn is_pretend() -> bool {
    std::env::var_os("TIDDY_PRETEND_INSTALL").is_some()
}

/// Keeps a console window from flashing up when a command-line tool is run.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// How start-at-sign-in is registered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    /// A Task Scheduler task with a logon trigger.
    Task,
    /// An entry in the registry's Run list for this user.
    RunKey,
}

/// The run level of a task that starts its program with administrator rights.
const ADMIN_LEVEL: &str = "HighestAvailable";

fn escape_xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The Task Scheduler definition that starts `exe` when `user` signs in.
/// `user` is the account as `DOMAIN\name`. With `admin`, the task starts
/// it with administrator rights, without asking each time.
pub fn task_xml(exe: &Path, user: &str, admin: bool) -> String {
    let level = if admin { ADMIN_LEVEL } else { "LeastPrivilege" };
    let user = escape_xml(user);
    let exe = escape_xml(&exe.to_string_lossy());
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>Starts the Tiddy pill when you sign in.</Description>
  </RegistrationInfo>
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
      <UserId>{user}</UserId>
    </LogonTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <UserId>{user}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>{level}</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>4</Priority>
    <Enabled>true</Enabled>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>"{exe}"</Command>
    </Exec>
  </Actions>
</Task>
"#
    )
}

/// The signed-in account as `DOMAIN\name`.
pub fn current_user() -> Option<String> {
    let name = std::env::var("USERNAME").ok()?;
    Some(match std::env::var("USERDOMAIN") {
        Ok(domain) if !domain.is_empty() => format!("{domain}\\{name}"),
        _ => name,
    })
}

// Windows' own tools are named by their full path throughout: by name alone,
// a program of that name beside Tiddy would be run in their place.

fn schtasks(arguments: &[&str]) -> bool {
    run_tool("schtasks.exe", arguments).is_ok_and(|output| output.status.success())
}

fn reg(arguments: &[&str]) -> bool {
    run_tool("reg.exe", arguments).is_ok_and(|output| output.status.success())
}

const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

fn create_task(exe: &Path, admin: bool) -> bool {
    let Some(user) = current_user() else {
        return false;
    };
    // The definition declares UTF-16, so it is written as UTF-16 with a
    // byte-order mark, which is what Task Scheduler expects.
    let xml = task_xml(exe, &user, admin);
    let mut bytes = vec![0xFF, 0xFE];
    bytes.extend(xml.encode_utf16().flat_map(u16::to_le_bytes));
    let Some(folder) = definition_folder(is_elevated(), admin_install_path().as_deref()) else {
        return false;
    };
    let made = !folder.exists() && std::fs::create_dir_all(&folder).is_ok();
    let file = folder.join("tiddy-task.xml");
    if std::fs::write(&file, bytes).is_err() {
        return false;
    }
    let created = schtasks(&[
        "/Create",
        "/TN",
        name(),
        "/XML",
        &file.to_string_lossy(),
        "/F",
    ]);
    let _ = std::fs::remove_file(file);
    if made {
        let _ = std::fs::remove_dir(folder);
    }
    created
}

/// Where the task's definition is written for Windows to read. With
/// administrator rights that is a folder only administrators can write to,
/// whatever the task: in the temporary folder another program could swap the
/// file before Windows reads it, and have a task of its own made with those
/// rights. `None` if there is no such folder.
fn definition_folder(elevated: bool, admin_program: Option<&Path>) -> Option<PathBuf> {
    if elevated {
        admin_program?.parent().map(Path::to_path_buf)
    } else {
        Some(std::env::temp_dir())
    }
}

/// Registers `exe` to start at sign-in. Tries a scheduled task first and
/// falls back to the Run list. With `admin` only the task will do, since
/// the Run list cannot give administrator rights, and making that task
/// itself needs administrator rights.
pub fn enable(exe: &Path, admin: bool) -> Result<Method, String> {
    if create_task(exe, admin) {
        // Only one of the two should be in force.
        reg(&["delete", RUN_KEY, "/v", name(), "/f"]);
        return Ok(Method::Task);
    }
    if admin {
        return Err("Windows would not register Tiddy to start as administrator.".to_owned());
    }
    let command = format!("\"{}\"", exe.display());
    if reg(&[
        "add", RUN_KEY, "/v", name(), "/t", "REG_SZ", "/d", &command, "/f",
    ]) {
        // One that is still there would start another copy.
        schtasks(&["/Delete", "/TN", name(), "/F"]);
        Ok(Method::RunKey)
    } else {
        Err("Windows would not register Tiddy to start at sign-in.".to_owned())
    }
}

/// Removes both ways of starting at sign-in.
pub fn disable() {
    schtasks(&["/Delete", "/TN", name(), "/F"]);
    reg(&["delete", RUN_KEY, "/v", name(), "/f"]);
}

/// How start-at-sign-in is registered now, if at all.
pub fn method() -> Option<Method> {
    if schtasks(&["/Query", "/TN", name()]) {
        Some(Method::Task)
    } else if reg(&["query", RUN_KEY, "/v", name()]) {
        Some(Method::RunKey)
    } else {
        None
    }
}

/// Where the installed copy of Tiddy lives: in the folder the owner chose,
/// or else in this account's programs folder.
pub fn install_path() -> Option<PathBuf> {
    crate::installer::recorded_folder()
        .or_else(default_folder)
        .map(|folder| folder.join("tiddy.exe"))
}

/// The folder Tiddy is installed to when no other is chosen: in this
/// account's programs folder, which needs no administrator rights.
pub fn default_folder() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|base| PathBuf::from(base).join("Programs").join(name()))
}

/// Where the copy that starts with administrator rights lives: under
/// Program Files, which only administrators can change. A program started
/// with those rights must not sit where any other program could replace it.
pub fn admin_install_path() -> Option<PathBuf> {
    // From Windows itself: the environment can be changed by any program.
    crate::apps::known_folder(&windows::Win32::UI::Shell::FOLDERID_ProgramFiles)
        .map(|base| base.join(name()).join("tiddy.exe"))
}

/// True if both files exist and hold the same bytes.
fn same_contents(a: &Path, b: &Path) -> bool {
    match (std::fs::read(a), std::fs::read(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Whether the sign-in task starts the program at `exe`.
fn task_starts(exe: &Path) -> bool {
    run_tool("schtasks.exe", &["/Query", "/TN", name(), "/XML"])
        .is_ok_and(|out| {
            // The definition comes back as UTF-16 or as the console's own
            // encoding, depending on the Windows version.
            let narrow = String::from_utf8_lossy(&out.stdout).to_lowercase();
            let wide: Vec<u16> = out
                .stdout
                .chunks_exact(2)
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .collect();
            let wide = String::from_utf16_lossy(&wide).to_lowercase();
            let wanted = exe.to_string_lossy().to_lowercase();
            narrow.contains(&wanted) || wide.contains(&wanted)
        })
}

/// Copies the running program to its install path (unless it is already
/// running from there) and registers that copy to start at sign-in.
/// Returns the installed path and how it was registered.
pub fn install() -> Result<(PathBuf, Method), String> {
    let running = std::env::current_exe().map_err(|error| error.to_string())?;
    let target = install_path().ok_or("The programs folder could not be found.")?;
    let admin_target = admin_install_path().ok_or("Program Files could not be found.")?;
    if !same_file(&running, &target) && !same_file(&running, &admin_target) {
        // The trimmer's admin helper travels with the launcher, so that it
        // can be set up later from the installed copy. It is only a file
        // here; nothing runs it until the owner sets the helper up.
        let folder = target.parent().ok_or("The install path has no folder.")?;
        std::fs::create_dir_all(folder).map_err(|error| error.to_string())?;
        crate::installer::place(folder, &crate::installer::own_programs()?)?;
    }
    // Windows' list of apps is not needed for Tiddy to work.
    // The administrator's copy may be newer than the ordinary one.
    let program = if same_file(&running, &admin_target) { &running } else { &target };
    let _ = crate::installer::record(program);
    register()
}

/// Registers the installed copy to start at sign-in, with administrator
/// rights if the owner asked for that. Returns the copy that will start and
/// how it was registered.
pub fn register() -> Result<(PathBuf, Method), String> {
    let running = std::env::current_exe().map_err(|error| error.to_string())?;
    let target = install_path().ok_or("The programs folder could not be found.")?;
    let admin_target = admin_install_path().ok_or("Program Files could not be found.")?;
    let admin = wants_admin();
    let is_admin = is_admin_task();
    if admin {
        // The copy that starts with administrator rights lives under
        // Program Files. It is up to date when the task starts that copy
        // and that copy is this very program.
        let source = if running.is_file() { &running } else { &target };
        if is_admin && task_starts(&admin_target) && same_contents(source, &admin_target) {
            return Ok((admin_target, Method::Task));
        }
        if is_elevated() {
            register_installed(true)?;
        } else {
            // Writing under Program Files and making a task that runs as
            // administrator both need those rights: Windows asks the owner.
            run_elevated(&running, "--register-admin-task")?;
        }
        return if is_admin_task() && task_starts(&admin_target) {
            Ok((admin_target, Method::Task))
        } else {
            Err("Windows did not change how Tiddy starts.".to_owned())
        };
    }
    if is_admin && !is_elevated() {
        // Replacing a task that runs as administrator needs those rights.
        run_elevated(&running, "--register-user-task")?;
        return if is_admin_task() {
            Err("Windows did not change how Tiddy starts.".to_owned())
        } else {
            Ok((target, Method::Task))
        };
    }
    if same_file(&running, &admin_target) {
        // Going back to ordinary rights from the administrator copy: the
        // per-user copy is what starts from now on, so bring it up to date.
        bring_up_to_date(&target)?;
    }
    let method = enable(&target, false)?;
    Ok((target, method))
}

/// Puts the running program in place of the copy at `target`, unless that is
/// the same already.
pub fn bring_up_to_date(target: &Path) -> Result<(), String> {
    let running = std::env::current_exe().map_err(|error| error.to_string())?;
    if same_contents(&running, target) {
        return Ok(());
    }
    let folder = target.parent().ok_or("The install path has no folder.")?;
    std::fs::create_dir_all(folder).map_err(|error| error.to_string())?;
    crate::installer::place(folder, &crate::installer::own_programs()?[..1])
}

/// Whether the owner asked for Tiddy to start with administrator rights.
pub fn wants_admin() -> bool {
    let settings: crate::settings::Settings =
        crate::store::load(&crate::store::data_dir(), "settings.json");
    settings.run_as_admin && !is_pretend()
}

/// Whether the sign-in task starts Tiddy with administrator rights.
pub fn is_admin_task() -> bool {
    run_tool("schtasks.exe", &["/Query", "/TN", name(), "/XML"])
        .is_ok_and(|out| String::from_utf8_lossy(&out.stdout).contains(ADMIN_LEVEL))
}

/// The step that needs administrator rights: registers the installed copy
/// to start at sign-in, with or without those rights.
pub fn register_installed(admin: bool) -> Result<Method, String> {
    if !admin {
        let target = install_path().ok_or("The programs folder could not be found.")?;
        // It takes the place of the one there, which stays if it fails.
        return enable(&target, false);
    }
    // With administrator rights the program is started from Program Files,
    // so this copies the running program there first.
    let running = std::env::current_exe().map_err(|error| error.to_string())?;
    let target = admin_install_path().ok_or("Program Files could not be found.")?;
    let folder = target.parent().ok_or("The install path has no folder.")?;
    if !same_file(&running, &target) {
        std::fs::create_dir_all(folder).map_err(|error| error.to_string())?;
        let programs = crate::installer::own_programs()?;
        crate::installer::stop(&target);
        // The helper stays with the ordinary copy, or where it was set up.
        crate::installer::place(folder, &programs[..1])?;
    }
    enable(&target, true)
}

/// Runs the Tiddy at `exe` with administrator rights and `flag`, and waits
/// for it. Windows asks the owner for permission.
pub fn run_elevated(exe: &Path, flag: &str) -> Result<(), String> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{INFINITE, WaitForSingleObject};
    use windows::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
    use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
    use windows::core::{HSTRING, PCWSTR, w};

    let exe = HSTRING::from(exe.as_os_str());
    let flag = HSTRING::from(flag);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(exe.as_ptr()),
        lpParameters: PCWSTR(flag.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    // SAFETY: `info` carries its own size and the strings it points to
    // outlive the call. The process handle is waited on and closed here.
    unsafe {
        ShellExecuteExW(&mut info)
            .map_err(|_| "Windows did not get permission to change how Tiddy starts.".to_owned())?;
        if !info.hProcess.is_invalid() {
            WaitForSingleObject(info.hProcess, INFINITE);
            let _ = CloseHandle(info.hProcess);
        }
    }
    Ok(())
}

/// Starts Tiddy through its sign-in task now, with the rights that gives.
pub fn start_task() -> bool {
    schtasks(&["/Run", "/TN", name()])
}

/// Starts Tiddy again through its sign-in task a moment from now, so that
/// a change of rights takes effect. The caller exits straight after.
pub fn restart_through_task() -> bool {
    let tools = system_dir();
    let line = format!(
        r#"/S /C "{0}\timeout.exe /t 2 /nobreak >nul & {0}\schtasks.exe /Run /TN "{1}"""#,
        tools.display(),
        name()
    );
    let _ = std::fs::write(crate::store::data_dir().join(RESTART), b"");
    Command::new(tools.join("cmd.exe"))
        .raw_arg(line)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .is_ok()
}

/// Left behind by a Tiddy that has itself started again, for the next one to
/// know that this is no start at sign-in.
const RESTART: &str = "restarting";
/// How long that note counts.
const RESTART_COUNTS: std::time::Duration = std::time::Duration::from_secs(60);

/// Whether the Tiddy before this one asked for this start a moment ago.
pub fn take_restart(data_dir: &Path) -> bool {
    let note = data_dir.join(RESTART);
    let since = std::fs::metadata(&note)
        .and_then(|note| note.modified())
        .ok()
        .and_then(|at| at.elapsed().ok());
    let _ = std::fs::remove_file(note);
    since.is_some_and(|since| since < RESTART_COUNTS)
}

pub fn same_file(a: &Path, b: &Path) -> bool {
    let clean = |path: &Path| {
        path.to_string_lossy()
            .replace('/', "\\")
            .trim_start_matches(r"\\?\")
            .to_lowercase()
    };
    clean(a) == clean(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn xml() -> String {
        task_xml(
            Path::new(r"C:\Users\Jo Smith\AppData\Local\Programs\Tiddy\tiddy.exe"),
            r"HOME-PC\jo",
            false,
        )
    }

    #[test]
    fn task_has_a_logon_trigger_for_that_user_only_and_no_delay() {
        let xml = xml();
        assert!(xml.contains("<LogonTrigger>"));
        assert_eq!(xml.matches(r"<UserId>HOME-PC\jo</UserId>").count(), 2);
        assert!(!xml.contains("<Delay>"));
    }

    #[test]
    fn task_runs_without_admin_rights() {
        assert!(xml().contains("<RunLevel>LeastPrivilege</RunLevel>"));
    }

    #[test]
    fn admin_task_asks_for_the_highest_rights() {
        let xml = task_xml(Path::new(r"C:\Tiddy\tiddy.exe"), r"HOME-PC\jo", true);
        assert!(xml.contains("<RunLevel>HighestAvailable</RunLevel>"));
        assert!(!xml.contains("LeastPrivilege"));
    }

    #[test]
    fn task_runs_at_the_ordinary_priority() {
        // Without this Windows uses 7, below the ordinary, and every game
        // started from Tiddy would inherit it.
        assert!(xml().contains("<Priority>4</Priority>"));
    }

    #[test]
    fn with_admin_rights_the_definition_is_never_where_others_can_write() {
        let program = Path::new(r"C:\Program Files\Tiddy\tiddy.exe");
        assert_eq!(
            definition_folder(true, Some(program)).as_deref(),
            Some(Path::new(r"C:\Program Files\Tiddy"))
        );
        assert_eq!(definition_folder(true, None), None);
        assert_eq!(definition_folder(false, Some(program)), Some(std::env::temp_dir()));
    }

    #[test]
    fn a_restart_is_known_once_and_only_for_a_moment() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!take_restart(dir.path()));
        std::fs::write(dir.path().join(RESTART), b"").unwrap();
        assert!(take_restart(dir.path()));
        assert!(!take_restart(dir.path()));
        let old = std::fs::File::create(dir.path().join(RESTART)).unwrap();
        old.set_modified(std::time::SystemTime::now() - 2 * RESTART_COUNTS).unwrap();
        drop(old);
        assert!(!take_restart(dir.path()));
    }

    #[test]
    fn task_quotes_a_path_with_spaces() {
        assert!(xml().contains(
            r#"<Command>"C:\Users\Jo Smith\AppData\Local\Programs\Tiddy\tiddy.exe"</Command>"#
        ));
    }

    #[test]
    fn task_runs_on_battery_with_no_time_limit_and_never_twice() {
        let xml = xml();
        assert!(xml.contains("<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>"));
        assert!(xml.contains("<StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>"));
        assert!(xml.contains("<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>"));
        assert!(xml.contains("<MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>"));
    }

    #[test]
    fn task_escapes_characters_that_would_break_the_xml() {
        let xml = task_xml(Path::new(r"C:\R&D\<x>\tiddy.exe"), r"PC\a&b", false);
        assert!(xml.contains(r"C:\R&amp;D\&lt;x&gt;\tiddy.exe"));
        assert!(xml.contains(r"<UserId>PC\a&amp;b</UserId>"));
        assert!(!xml.contains("R&D"));
    }

    #[test]
    fn same_file_ignores_case_slashes_and_the_long_path_prefix() {
        assert!(same_file(
            Path::new(r"\\?\C:\Users\Jo\Tiddy\TIDDY.exe"),
            Path::new("c:/users/jo/tiddy/tiddy.exe")
        ));
        assert!(!same_file(
            Path::new(r"C:\a\tiddy.exe"),
            Path::new(r"C:\b\tiddy.exe")
        ));
    }
}
