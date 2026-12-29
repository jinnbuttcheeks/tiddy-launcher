//! The real PC: reading and writing startup flags, packaged startup tasks,
//! services and scheduled tasks.
//!
//! Reading needs no admin rights. Writing a service, a scheduled task or a
//! machine-wide startup flag does, and is only ever done by the helper.

use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

use winreg::RegKey;
use winreg::enums::{
    HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE, REG_BINARY, REG_DWORD,
};

use super::catalog::{Hive, StartupList, Target};
use super::system::System;
use super::value::{START_AUTOMATIC, START_DISABLED, START_MANUAL, Value};

/// Keeps a console window from flashing up when a command-line tool is run.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN32: &str = r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Run";
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved";
const PACKAGED: &str = r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\SystemAppData";
const SERVICES: &str = r"SYSTEM\CurrentControlSet\Services";

/// The Windows system folder, asked of Windows itself so that an
/// environment variable cannot point the helper at another program.
pub(crate) fn system_dir() -> PathBuf {
    use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut buffer = [0_u16; 260];
    // SAFETY: the call writes at most `buffer.len()` characters into a
    // buffer of that size and returns how many it wrote.
    let length = unsafe { GetSystemDirectoryW(Some(&mut buffer)) } as usize;
    if length == 0 || length >= buffer.len() {
        return PathBuf::from(r"C:\Windows\System32");
    }
    PathBuf::from(String::from_utf16_lossy(&buffer[..length]))
}

/// Runs a tool from the Windows system folder without showing a window.
pub(crate) fn run_tool(tool: &str, arguments: &[&str]) -> Result<Output, String> {
    Command::new(system_dir().join(tool))
        .args(arguments)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|error| format!("{tool} could not be run: {error}"))
}

/// Runs a PowerShell script that uses nothing any program of the owner's
/// could have put in its way. The environment is one of them: it can name a
/// library for PowerShell to load, and folders of commands that come before
/// Windows' own, so none of it is handed on.
fn run_powershell(script: &str) -> Result<Output, String> {
    let system = system_dir();
    let windows = system.parent().unwrap_or(&system).to_path_buf();
    let mut command = Command::new(system.join(r"WindowsPowerShell\v1.0\powershell.exe"));
    command
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env_clear()
        .env("SystemRoot", &windows)
        .env("windir", &windows)
        .env("TEMP", windows.join("Temp"))
        .env("TMP", windows.join("Temp"))
        .env("PATH", &system)
        .current_dir(&system)
        .creation_flags(CREATE_NO_WINDOW);
    if let Some(files) =
        crate::apps::known_folder(&windows::Win32::UI::Shell::FOLDERID_ProgramFiles)
    {
        command.env("ProgramFiles", files);
    }
    command
        .output()
        .map_err(|error| format!("PowerShell could not be run: {error}"))
}

/// Loads the commands that come with Windows from Windows' own folder. By
/// name alone, PowerShell looks in the owner's documents first.
const OWN_COMMANDS: &str = "Import-Module -ErrorAction Stop \
    \"$PSHOME\\Modules\\Microsoft.PowerShell.Management\\Microsoft.PowerShell.Management.psd1\"; ";

/// What a tool printed, as one trimmed line, for an error message.
fn said(output: &Output) -> String {
    let text = if output.stderr.is_empty() {
        &output.stdout
    } else {
        &output.stderr
    };
    String::from_utf8_lossy(text)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether this process is running with admin rights.
pub fn is_elevated() -> bool {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{
        GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    // SAFETY: the token handle is opened, used and closed here; the buffer
    // passed to GetTokenInformation is a local of exactly the size given.
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut size = 0_u32;
        let read = GetTokenInformation(
            token,
            TokenElevation,
            Some(std::ptr::from_mut(&mut elevation).cast()),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut size,
        )
        .is_ok();
        let _ = CloseHandle(token);
        read && elevation.TokenIsElevated != 0
    }
}

/// How many processes are running, split by who they belong to.
///
/// The total moves by a hundred or more with what the owner has open, so
/// it says little about trimming and is never compared with anything. The
/// background count leaves out the owner's open apps and everything they
/// started, which is the part trimming can move, and is the one compared
/// with the baseline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessCount {
    pub total: usize,
    /// Processes of Windows itself and of services, which run in session 0.
    pub system: usize,
    /// Every process except the owner's open apps and their descendants.
    pub background: usize,
}

impl ProcessCount {
    /// Processes in the owner's own session: the desktop, and every app
    /// that is open or was started at sign-in.
    pub fn session(self) -> usize {
        self.total - self.system
    }
}

/// One running process, as much of it as the background count needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessInfo {
    pub id: u32,
    /// The process that started it. The id may since have been reused by
    /// another process, or belong to one that has ended.
    pub parent: u32,
    /// The program's file name, such as `claude.exe`.
    pub name: String,
}

/// How many of `processes` are background processes: neither one of the
/// owner's apps named in `owner_apps` nor started, directly or through
/// others, by one of them. Names are compared ignoring case.
///
/// The chain of parents is followed for at most 40 steps, and stops at a
/// parent that is not running and at a process that is its own parent, so
/// a cycle made by a reused process id cannot hang it. The measuring
/// script also refuses a parent that is younger than its child, which
/// catches more reused ids; Tiddy does not read creation times, because
/// reading them fails for protected processes, so the two counts can
/// differ by one or two.
pub fn background_count(processes: &[ProcessInfo], owner_apps: &[String]) -> usize {
    use std::collections::HashMap;
    let by_id: HashMap<u32, &ProcessInfo> = processes
        .iter()
        .map(|process| (process.id, process))
        .collect();
    let is_owners = |name: &str| owner_apps.iter().any(|app| app.eq_ignore_ascii_case(name));
    processes
        .iter()
        .filter(|process| {
            let mut current = *process;
            for _ in 0..40 {
                if is_owners(&current.name) {
                    return false;
                }
                if current.parent == current.id {
                    break;
                }
                match by_id.get(&current.parent) {
                    Some(parent) => current = parent,
                    None => break,
                }
            }
            true
        })
        .count()
}

/// Every running process with its parent and file name.
pub fn process_list() -> Option<Vec<ProcessInfo>> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    // SAFETY: the snapshot handle is opened, read and closed here. Each
    // entry is a local whose size field is set as the calls require, and
    // the name is read only up to its terminating zero within the array.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut list = Vec::new();
        let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
        while more {
            let length = entry
                .szExeFile
                .iter()
                .position(|unit| *unit == 0)
                .unwrap_or(entry.szExeFile.len());
            list.push(ProcessInfo {
                id: entry.th32ProcessID,
                parent: entry.th32ParentProcessID,
                name: String::from_utf16_lossy(&entry.szExeFile[..length]),
            });
            more = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
        (!list.is_empty()).then_some(list)
    }
}

/// The ids of the processes running in session 0: Windows itself and the
/// services. They are asked of the session manager, which knows every
/// process's session; asking for one process at a time needs that process
/// to be opened, which Windows refuses for most of them to a process
/// without admin rights. Empty if the list cannot be had.
fn session_0_ids() -> std::collections::HashSet<u32> {
    use windows::Win32::System::RemoteDesktop::{
        WTS_CURRENT_SERVER_HANDLE, WTS_PROCESS_INFOW, WTSEnumerateProcessesW, WTSFreeMemory,
    };
    let mut first: *mut WTS_PROCESS_INFOW = std::ptr::null_mut();
    let mut count = 0_u32;
    // SAFETY: on success the call points `first` at `count` entries that
    // it allocated. They are read only within that length and freed once,
    // here, with the matching call.
    unsafe {
        if WTSEnumerateProcessesW(
            Some(WTS_CURRENT_SERVER_HANDLE),
            0,
            1,
            &mut first,
            &mut count,
        )
        .is_err()
            || first.is_null()
        {
            return std::collections::HashSet::new();
        }
        let ids = std::slice::from_raw_parts(first, count as usize)
            .iter()
            .filter(|entry| entry.SessionId == 0)
            .map(|entry| entry.ProcessId)
            .collect();
        WTSFreeMemory(first.cast());
        ids
    }
}

/// How many processes are running, with `owner_apps` naming the owner's
/// apps for the background count.
pub fn process_count(owner_apps: &[String]) -> Option<ProcessCount> {
    let processes = process_list()?;
    let session_0 = session_0_ids();
    let system = processes
        .iter()
        .filter(|process| session_0.contains(&process.id))
        .count();
    Some(ProcessCount {
        total: processes.len(),
        system,
        background: background_count(&processes, owner_apps),
    })
}

/// Today's date on this PC's clock, as `YYYY-MM-DD`.
pub fn today() -> String {
    use windows::Win32::System::SystemInformation::GetLocalTime;
    // SAFETY: the call only returns the local time by value.
    let now = unsafe { GetLocalTime() };
    format!("{:04}-{:02}-{:02}", now.wYear, now.wMonth, now.wDay)
}

/// What was asked of the registry, or `None` if there is no such thing. That
/// it could not be read is something else: the item may well be there.
fn there<T>(asked: std::io::Result<T>) -> Result<Option<T>, String> {
    match asked {
        Ok(found) => Ok(Some(found)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("the registry could not be read: {error}")),
    }
}

fn hive(hive: Hive) -> RegKey {
    RegKey::predef(match hive {
        Hive::User => HKEY_CURRENT_USER,
        Hive::Machine => HKEY_LOCAL_MACHINE,
    })
}

/// The Startup folder for one user or for everyone.
fn startup_folder(hive: Hive) -> Option<PathBuf> {
    let (variable, rest) = match hive {
        Hive::User => ("APPDATA", r"Microsoft\Windows\Start Menu\Programs\Startup"),
        Hive::Machine => (
            "ProgramData",
            r"Microsoft\Windows\Start Menu\Programs\Startup",
        ),
    };
    std::env::var_os(variable).map(|base| PathBuf::from(base).join(rest))
}

/// Whether the startup entry itself exists: the Run list value or the
/// shortcut. A leftover flag with nothing behind it does not count.
fn startup_exists(from: Hive, list: StartupList, name: &str) -> bool {
    match list {
        StartupList::Run | StartupList::Run32 => {
            let path = if list == StartupList::Run { RUN } else { RUN32 };
            hive(from)
                .open_subkey_with_flags(path, KEY_READ)
                .is_ok_and(|key| key.get_raw_value(name).is_ok())
        }
        StartupList::StartupFolder => {
            startup_folder(from).is_some_and(|folder| folder.join(name).is_file())
        }
    }
}

fn approved_path(list: StartupList) -> String {
    format!(r"{APPROVED}\{}", list.approved_key())
}

fn packaged_path(family: &str, task: &str) -> String {
    format!(r"{PACKAGED}\{family}\{task}")
}

/// Whether a scheduled task's definition says it is enabled. A task is
/// enabled unless its settings say otherwise; the `Enabled` elements inside
/// its triggers are about the triggers, not the task.
pub fn task_enabled_from_xml(xml: &str) -> bool {
    let settings = xml
        .split_once("<Settings>")
        .and_then(|(_, rest)| rest.split_once("</Settings>"))
        .map_or("", |(settings, _)| settings);
    !settings
        .to_ascii_lowercase()
        .contains("<enabled>false</enabled>")
}

/// The word `sc config start=` takes for a service state.
pub fn service_start_word(start: u32, delayed: bool) -> Option<&'static str> {
    match (start, delayed) {
        (START_AUTOMATIC, true) => Some("delayed-auto"),
        (START_AUTOMATIC, false) => Some("auto"),
        (START_MANUAL, _) => Some("demand"),
        (START_DISABLED, _) => Some("disabled"),
        _ => None,
    }
}

/// The present time as Windows counts it.
fn filetime_now() -> u64 {
    // Seconds between 1601, where Windows starts counting, and 1970.
    const EPOCH_GAP: u64 = 11_644_473_600;
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    (since.as_secs() + EPOCH_GAP) * 10_000_000 + u64::from(since.subsec_nanos()) / 100
}

/// The real PC.
#[derive(Debug, Default, Clone, Copy)]
pub struct Windows;

impl System for Windows {
    fn read(&self, target: &Target) -> Result<Option<Value>, String> {
        match target {
            Target::Startup {
                hive: from,
                list,
                name,
            } => {
                if !startup_exists(*from, *list, name) {
                    return Ok(None);
                }
                let flag = hive(*from)
                    .open_subkey_with_flags(approved_path(*list), KEY_READ)
                    .ok()
                    .and_then(|key| key.get_raw_value(name).ok())
                    .map(|value| value.bytes.to_vec());
                Ok(Some(Value::Startup { flag }))
            }
            Target::Packaged { family, task } => {
                let key = hive(Hive::User)
                    .open_subkey_with_flags(packaged_path(family, task), KEY_READ);
                let Some(key) = there(key)? else {
                    return Ok(None);
                };
                let state = there(key.get_value::<u32, _>("State"))?;
                Ok(state.map(|state| Value::Packaged { state }))
            }
            Target::Service { name, .. } => {
                let key = hive(Hive::Machine)
                    .open_subkey_with_flags(format!(r"{SERVICES}\{name}"), KEY_READ);
                let Some(key) = there(key)? else {
                    return Ok(None);
                };
                let Some(start) = there(key.get_value::<u32, _>("Start"))? else {
                    return Ok(None);
                };
                let delayed = start == START_AUTOMATIC
                    && key.get_value::<u32, _>("DelayedAutostart").unwrap_or(0) == 1;
                Ok(Some(Value::Service { start, delayed }))
            }
            Target::Setting {
                hive: from,
                key,
                value,
                ..
            } => {
                // A setting is always "there": with no value, the feature
                // is at its default. A value of another type is not one
                // Tiddy understands, and is reported rather than replaced.
                let Ok(key) = hive(*from).open_subkey_with_flags(key, KEY_READ) else {
                    return Ok(Some(Value::Setting { data: None }));
                };
                match key.get_raw_value(value) {
                    Err(_) => Ok(Some(Value::Setting { data: None })),
                    Ok(raw) if raw.vtype == REG_DWORD && raw.bytes.len() == 4 => {
                        let mut bytes = [0_u8; 4];
                        bytes.copy_from_slice(&raw.bytes);
                        Ok(Some(Value::Setting {
                            data: Some(u32::from_le_bytes(bytes)),
                        }))
                    }
                    Ok(_) => Err(format!("{value} is not a number in the registry")),
                }
            }
            Target::Task { path } => {
                let output = run_tool("schtasks.exe", &["/Query", "/TN", path, "/XML"])?;
                if output.status.success() {
                    let xml = String::from_utf8_lossy(&output.stdout);
                    return Ok(Some(Value::Task {
                        enabled: task_enabled_from_xml(&xml),
                    }));
                }
                let said = said(&output);
                if said.contains("cannot find") || said.contains("does not exist") {
                    Ok(None)
                } else {
                    Err(said)
                }
            }
        }
    }

    fn write(&mut self, target: &Target, value: &Value) -> Result<(), String> {
        let refused = |error: std::io::Error| format!("Windows refused: {error}");
        match (target, value) {
            (
                Target::Startup {
                    hive: from,
                    list,
                    name,
                },
                Value::Startup { flag },
            ) => {
                let (key, _) = hive(*from)
                    .create_subkey_with_flags(approved_path(*list), KEY_SET_VALUE)
                    .map_err(refused)?;
                match flag {
                    Some(bytes) => {
                        let raw = winreg::RegValue {
                            bytes: bytes.as_slice().into(),
                            vtype: REG_BINARY,
                        };
                        key.set_raw_value(name, &raw).map_err(refused)
                    }
                    None => match key.delete_value(name) {
                        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                            Err(refused(error))
                        }
                        _ => Ok(()),
                    },
                }
            }
            (Target::Packaged { family, task }, Value::Packaged { state }) => hive(Hive::User)
                .open_subkey_with_flags(packaged_path(family, task), KEY_SET_VALUE)
                .and_then(|key| key.set_value("State", state))
                .map_err(refused),
            (Target::Service { name, .. }, Value::Service { start, delayed }) => {
                let word = service_start_word(*start, *delayed)
                    .ok_or_else(|| format!("start type {start} is not one Tiddy sets"))?;
                let output = run_tool("sc.exe", &["config", name, "start=", word])?;
                if output.status.success() {
                    Ok(())
                } else {
                    Err(said(&output))
                }
            }
            (Target::Task { path }, Value::Task { enabled }) => {
                let switch = if *enabled { "/ENABLE" } else { "/DISABLE" };
                let output = run_tool("schtasks.exe", &["/Change", "/TN", path, switch])?;
                if output.status.success() {
                    Ok(())
                } else {
                    Err(said(&output))
                }
            }
            (
                Target::Setting {
                    hive: from,
                    key,
                    value,
                    ..
                },
                Value::Setting { data },
            ) => match data {
                Some(data) => hive(*from)
                    .create_subkey_with_flags(key, KEY_SET_VALUE)
                    .and_then(|(key, _)| key.set_value(value, data))
                    .map_err(refused),
                // There was no value before; take it away again. The key
                // is left, since an empty key changes nothing.
                None => match hive(*from)
                    .open_subkey_with_flags(key, KEY_SET_VALUE)
                    .and_then(|key| key.delete_value(value))
                {
                    Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                        Err(refused(error))
                    }
                    _ => Ok(()),
                },
            },
            _ => Err("the value is not of this item's kind".to_owned()),
        }
    }

    fn elevated(&self) -> bool {
        is_elevated()
    }

    fn filetime(&self) -> u64 {
        filetime_now()
    }

    fn create_restore_point(&mut self) -> Result<String, String> {
        // Windows makes at most one restore point a day by default. When
        // one already exists from today it says so as a warning and makes
        // no new one, which is good enough: there is a point to go back to.
        let script = "Microsoft.PowerShell.Management\\Checkpoint-Computer \
                      -Description 'Tiddy trimmer' \
                      -RestorePointType MODIFY_SETTINGS -ErrorAction Stop 3>&1";
        let output = run_powershell(&format!("{OWN_COMMANDS}{script}"))?;
        let said = said(&output);
        if !output.status.success() {
            return Err(if said.is_empty() {
                "Windows gave no reason".to_owned()
            } else {
                said
            });
        }
        Ok(if said.is_empty() {
            "Made a restore point named \"Tiddy trimmer\".".to_owned()
        } else {
            said
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_cannot_be_read_does_not_count_as_gone() {
        use std::io::{Error, ErrorKind};
        assert_eq!(there(Ok(1)), Ok(Some(1)));
        let failed = |kind| there::<u32>(Err(Error::from(kind)));
        assert_eq!(failed(ErrorKind::NotFound), Ok(None));
        assert!(failed(ErrorKind::PermissionDenied).is_err());
    }

    #[test]
    fn a_task_is_enabled_unless_its_settings_say_otherwise() {
        let enabled = "<Task><Triggers><LogonTrigger><Enabled>false</Enabled></LogonTrigger>\
                       </Triggers><Settings><Enabled>true</Enabled></Settings></Task>";
        let disabled = "<Task><Triggers><LogonTrigger><Enabled>true</Enabled></LogonTrigger>\
                        </Triggers><Settings><Hidden>true</Hidden><Enabled>false</Enabled>\
                        </Settings></Task>";
        let silent = "<Task><Settings><Hidden>true</Hidden></Settings></Task>";
        assert!(task_enabled_from_xml(enabled));
        assert!(!task_enabled_from_xml(disabled));
        assert!(task_enabled_from_xml(silent));
    }

    #[test]
    fn powershell_gets_windows_own_commands_and_none_of_the_environment() {
        // Only looks the command up; it is not run.
        let script = "$found = $ExecutionContext.InvokeCommand.GetCommand(\
                      'Microsoft.PowerShell.Management\\Checkpoint-Computer', 'All'); \
                      \"[$($found.Name)] [$($found.Module.Path)] [$env:USERPROFILE]\"";
        let output = run_powershell(&format!("{OWN_COMMANDS}{script}")).unwrap();
        let said = said(&output).to_lowercase();
        assert!(said.contains("[checkpoint-computer]"), "{said}");
        let own = system_dir().to_string_lossy().to_lowercase();
        assert!(
            said.contains(&format!("[{own}\\windowspowershell")),
            "{said}"
        );
        assert!(said.ends_with("[]"), "{said}");
    }

    #[test]
    fn service_states_map_to_the_words_sc_takes() {
        assert_eq!(service_start_word(2, true), Some("delayed-auto"));
        assert_eq!(service_start_word(2, false), Some("auto"));
        assert_eq!(service_start_word(3, false), Some("demand"));
        assert_eq!(service_start_word(4, false), Some("disabled"));
        // Boot and system drivers are never set.
        assert_eq!(service_start_word(0, false), None);
        assert_eq!(service_start_word(1, false), None);
    }

    fn process(id: u32, parent: u32, name: &str) -> ProcessInfo {
        ProcessInfo {
            id,
            parent,
            name: name.to_owned(),
        }
    }

    #[test]
    fn the_owners_apps_and_their_descendants_are_not_background() {
        let owner = vec!["claude.exe".to_owned(), "Code.exe".to_owned()];
        let processes = [
            process(4, 0, "System"),
            process(800, 4, "services.exe"),
            process(900, 800, "svchost.exe"),
            process(2000, 1500, "explorer.exe"),
            // An open app, matched ignoring case, and two generations of
            // what it started.
            process(3000, 2000, "Claude.exe"),
            process(3001, 3000, "node.exe"),
            process(3002, 3001, "conhost.exe"),
            process(4000, 2000, "code.exe"),
        ];
        assert_eq!(background_count(&processes, &owner), 4);
        assert_eq!(background_count(&processes, &[]), processes.len());
    }

    #[test]
    fn a_cycle_of_reused_ids_does_not_hang_the_count() {
        let processes = [
            process(10, 11, "a.exe"),
            process(11, 10, "b.exe"),
            process(12, 12, "c.exe"),
            process(13, 99, "d.exe"),
        ];
        assert_eq!(background_count(&processes, &["z.exe".to_owned()]), 4);
        // A long chain ending in an owner's app is cut off after 40 steps.
        let mut chain = vec![process(1, 0, "claude.exe")];
        chain.extend((2..=60).map(|id| process(id, id - 1, "child.exe")));
        let counted = background_count(&chain, &["claude.exe".to_owned()]);
        assert_eq!(counted, 60 - 40);
    }

    #[test]
    fn processes_can_be_listed_and_counted() {
        let count = process_count(&[]).unwrap();
        assert!(count.total > 10);
        // Windows always has processes of its own in session 0.
        assert!(count.system > 0 && count.system < count.total);
        assert_eq!(count.background, count.total);
        assert_eq!(today().len(), 10);
    }

    #[test]
    fn the_time_is_counted_from_1601() {
        // 2026-01-01 as a file time.
        assert!(filetime_now() > 134_117_000_000_000_000);
    }

    #[test]
    fn something_that_is_not_installed_reads_as_absent() {
        let pc = Windows;
        let service = Target::Service {
            name: "TiddyNoSuchService".into(),
            disable: false,
        };
        let startup = Target::Startup {
            hive: Hive::User,
            list: StartupList::Run,
            name: "TiddyNoSuchEntry".into(),
        };
        let packaged = Target::Packaged {
            family: "Tiddy.NoSuchApp_abc".into(),
            task: "Startup".into(),
        };
        assert_eq!(pc.read(&service), Ok(None));
        assert_eq!(pc.read(&startup), Ok(None));
        assert_eq!(pc.read(&packaged), Ok(None));
    }
}
