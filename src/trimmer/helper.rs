//! The elevated helper: the only part of Tiddy that runs with admin rights.
//!
//! It is a separate small program, `tiddy-helper.exe`, kept in
//! `C:\Program Files\Tiddy` where only an administrator can replace it. A
//! Task Scheduler task starts it with admin rights when the launcher asks;
//! registering that task is the one time Windows asks for permission.
//!
//! The launcher talks to it over a named pipe that only the owner's account
//! can open. The helper understands four requests and nothing else:
//! `apply <catalog id>`, `revert <catalog id>`, `restore-all` and `report`.
//! It never takes a command line, a path or a registry key from the
//! launcher.
//!
//! It asks who is calling, but any program of the owner's can start the
//! launcher and act through it, so the four requests are taken to be open
//! to all of them. The worst that can come of one is that a catalog item is
//! turned off or on. Every value the helper writes for the whole PC comes
//! from the catalog built into it, from its own record, or from an older
//! record that says what is usual for the item; one for the owner's account,
//! which any program of theirs could write itself, may come from a record in
//! the owner's folder. It writes files only in [`records_folder`],
//! which other programs cannot change, and nothing a caller sent goes into
//! them.

use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::catalog::Catalog;
use super::journal::Journal;
use super::system::System;
use super::windows::{Windows, is_elevated, run_tool};
use super::{Outcome, Refusal, Trimmer};
use crate::autostart;

/// Name of the scheduled task that starts the helper with admin rights.
pub const TASK: &str = "Tiddy Helper";
/// The pipe the helper listens on.
pub const PIPE: &str = r"\\.\pipe\TiddyHelper";
/// The helper's file name.
pub const EXE: &str = "tiddy-helper.exe";
/// How long the helper waits for the launcher to connect before giving up.
const CONNECT_WAIT: Duration = Duration::from_secs(20);
/// The longest the helper ever runs.
const LIFETIME: Duration = Duration::from_secs(600);
/// The longest request, in bytes.
const LONGEST_REQUEST: usize = 200;
/// The longest line of a reply, in bytes.
const LONGEST_REPLY: usize = 16 * 1024;
/// The helper's log, in its own folder, and the size at which it is begun
/// anew.
const LOG: &str = "helper.log";
const LARGEST_LOG: u64 = 64 * 1024;

/// A request the helper accepts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    Apply(String),
    Revert(String),
    RestoreAll,
    Report,
}

impl Request {
    /// The request as the line sent over the pipe.
    pub fn line(&self) -> String {
        match self {
            Request::Apply(id) => format!("apply {id}"),
            Request::Revert(id) => format!("revert {id}"),
            Request::RestoreAll => "restore-all".to_owned(),
            Request::Report => "report".to_owned(),
        }
    }
}

/// Reads one request. Anything that is not exactly one of the four
/// requests, with an id from the catalog where one is needed, is refused.
pub fn parse(line: &str, catalog: &Catalog) -> Result<Request, String> {
    let refuse = || "not a request the helper accepts".to_owned();
    if line.len() > LONGEST_REQUEST {
        return Err(refuse());
    }
    let known = |id: &str| {
        catalog
            .get(id)
            .map(|item| item.id.clone())
            .ok_or_else(|| "not a catalog item".to_owned())
    };
    match line.split(' ').collect::<Vec<_>>().as_slice() {
        ["apply", id] => known(id).map(Request::Apply),
        ["revert", id] => known(id).map(Request::Revert),
        ["restore-all"] => Ok(Request::RestoreAll),
        ["report"] => Ok(Request::Report),
        _ => Err(refuse()),
    }
}

/// The helper's answer to one request.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Reply {
    /// What was done or found, one line each.
    pub lines: Vec<String>,
    /// Why the request failed, if it did.
    pub error: Option<String>,
}

fn outcome_line(id: &str, outcome: &Outcome) -> String {
    match outcome {
        Outcome::Changed { before, after } => {
            format!("{id}: {} -> {}", before.describe(), after.describe())
        }
        Outcome::NoChange(value) => format!("{id}: left as it was, {}", value.describe()),
        Outcome::Gone => format!("{id}: no longer on this PC, so nothing to put back"),
    }
}

/// The reply for one item's apply or revert.
pub fn reply_for(id: &str, result: Result<Outcome, Refusal>) -> Reply {
    match result {
        Ok(outcome) => Reply {
            lines: vec![outcome_line(id, &outcome)],
            error: None,
        },
        Err(refusal) => Reply {
            lines: Vec::new(),
            error: Some(format!("{id}: {refusal}")),
        },
    }
}

/// Carries out one request.
pub fn carry_out<S: System>(trimmer: &mut Trimmer<'_, S>, request: &Request) -> Reply {
    match request {
        Request::Apply(id) => {
            let result = trimmer.apply(id);
            reply_for(id, result)
        }
        Request::Revert(id) => {
            let result = trimmer.revert(id);
            reply_for(id, result)
        }
        Request::RestoreAll => {
            let mut reply = Reply::default();
            let mut failed = 0;
            for (id, result) in trimmer.revert_all(None) {
                match result {
                    Ok(outcome) => reply.lines.push(outcome_line(&id, &outcome)),
                    Err(refusal) => {
                        failed += 1;
                        reply.lines.push(format!("{id}: NOT put back: {refusal}"));
                    }
                }
            }
            if failed > 0 {
                reply.error = Some(format!("{failed} could not be put back"));
            }
            reply
        }
        Request::Report => Reply {
            lines: trimmer
                .scan()
                .iter()
                .map(|row| format!("{}: {}", row.item.id, row.state_text()))
                .collect(),
            error: None,
        },
    }
}

/// Writes a reply to the pipe: its lines, each marked, then `ok` or
/// `error: why`.
fn send(out: &mut impl Write, reply: &Reply) -> std::io::Result<()> {
    for line in &reply.lines {
        writeln!(out, "| {line}")?;
    }
    match &reply.error {
        Some(error) => writeln!(out, "error: {error}")?,
        None => writeln!(out, "ok")?,
    }
    out.flush()
}

/// Reads one line, without its end. `None` when there is no more. A line of
/// more than `longest` bytes is an error, found without reading further:
/// what is on the other end may never send the end of one.
fn read_line(input: &mut impl BufRead, longest: usize) -> std::io::Result<Option<String>> {
    let mut line = Vec::new();
    // Room for the line's end, which may be two bytes.
    input
        .take(longest as u64 + 2)
        .read_until(b'\n', &mut line)?;
    if line.is_empty() {
        return Ok(None);
    }
    let end = line
        .iter()
        .rposition(|byte| !matches!(byte, b'\r' | b'\n'))
        .map_or(0, |last| last + 1);
    line.truncate(end);
    let refused = |why: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, why);
    if line.len() > longest {
        return Err(refused("a line is too long"));
    }
    String::from_utf8(line)
        .map(Some)
        .map_err(|_| refused("a line is not text"))
}

/// Reads one reply from the pipe.
fn receive(input: &mut impl BufRead) -> Result<Reply, String> {
    let mut reply = Reply::default();
    loop {
        let line = read_line(input, LONGEST_REPLY)
            .map_err(|error| format!("the helper stopped answering: {error}"))?
            .ok_or("the helper stopped answering")?;
        let line = line.trim_end();
        if let Some(text) = line.strip_prefix("| ") {
            reply.lines.push(text.to_owned());
        } else if line == "ok" {
            return Ok(reply);
        } else if let Some(error) = line.strip_prefix("error: ") {
            reply.error = Some(error.to_owned());
            return Ok(reply);
        }
    }
}

// ----- the launcher's side ----------------------------------------------------

/// Program Files, from Windows itself: the environment can be changed by any
/// program, and what is put there runs with admin rights.
fn program_files() -> Option<PathBuf> {
    crate::apps::known_folder(&windows::Win32::UI::Shell::FOLDERID_ProgramFiles)
}

/// Where the helper is installed.
pub fn installed_path() -> PathBuf {
    program_files()
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files"))
        .join("Tiddy")
        .join(EXE)
}

/// The folder for what is recorded with admin rights: Tiddy's own under
/// Program Files. A folder made there takes on the rule that administrators
/// may write to it and everyone else may only read it.
pub fn records_folder() -> Option<PathBuf> {
    program_files().map(|base| base.join(autostart::name()))
}

/// Whether the helper has to be set up before a change can be made. A Tiddy
/// that has admin rights itself never uses it.
pub fn setup_wanted(
    elevated: bool,
    needs_admin: bool,
    first_change: bool,
    installed: impl FnOnce() -> bool,
) -> bool {
    !elevated && (needs_admin || first_change) && !installed()
}

/// Whether the helper and its task are in place.
pub fn is_installed() -> bool {
    installed_path().is_file()
        && run_tool("schtasks.exe", &["/Query", "/TN", TASK])
            .is_ok_and(|output| output.status.success())
}

/// Starts the helper and sends it `requests`, one after another. Returns
/// one reply per request, and if it stopped before the last one, those that
/// came and why there are no more.
pub fn ask(requests: &[Request]) -> (Vec<Reply>, Option<String>) {
    let connected = connect().and_then(|pipe| {
        let writer = pipe
            .try_clone()
            .map_err(|error| format!("The pipe could not be used: {error}"))?;
        Ok((BufReader::new(pipe), writer))
    });
    match connected {
        Ok((mut reader, mut writer)) => exchange(&mut reader, &mut writer, requests),
        Err(error) => (Vec::new(), Some(error)),
    }
}

fn exchange(
    reader: &mut impl BufRead,
    writer: &mut impl Write,
    requests: &[Request],
) -> (Vec<Reply>, Option<String>) {
    let mut replies = Vec::new();
    for request in requests {
        let reply = writeln!(writer, "{}", request.line())
            .and_then(|()| writer.flush())
            .map_err(|error| format!("The admin helper stopped listening: {error}"))
            .and_then(|()| receive(reader));
        match reply {
            Ok(reply) => replies.push(reply),
            Err(error) => return (replies, Some(error)),
        }
    }
    (replies, None)
}

/// Starts the helper and connects to it.
fn connect() -> Result<File, String> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Pipes::GetNamedPipeServerProcessId;

    if !is_installed() {
        return Err("The admin helper is not set up yet.".to_owned());
    }
    let started = run_tool("schtasks.exe", &["/Run", "/TN", TASK])?;
    if !started.status.success() {
        return Err("Windows would not start the admin helper.".to_owned());
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    let pipe = loop {
        match OpenOptions::new().read(true).write(true).open(PIPE) {
            Ok(pipe) => break pipe,
            Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(100)),
            Err(error) => return Err(format!("The admin helper did not answer: {error}")),
        }
    };
    // Any program can make a pipe of that name first, and answer that all
    // went well.
    let mut id = 0_u32;
    // SAFETY: the handle belongs to `pipe`, which outlives the call, and the
    // id is written into a local.
    unsafe { GetNamedPipeServerProcessId(HANDLE(pipe.as_raw_handle()), &mut id) }
        .map_err(|error| error.to_string())
        .and_then(|()| program_of(id))
        .ok()
        .filter(|program| autostart::same_file(program, &installed_path()))
        .ok_or("Another program answered in place of the admin helper.")?;
    Ok(pipe)
}

// ----- setting the helper up --------------------------------------------------

/// The Task Scheduler definition that runs `exe` with admin rights when
/// asked, as `user` (`DOMAIN\name`). It has no trigger: it never starts by
/// itself.
pub fn task_xml(exe: &Path, user: &str) -> String {
    let escape = |text: &str| {
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    };
    let user = escape(user);
    let exe = escape(&exe.to_string_lossy());
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>Makes the changes on Tiddy's Optimize tab that need admin rights. It runs only when Tiddy asks and exits straight after.</Description>
  </RegistrationInfo>
  <Triggers />
  <Principals>
    <Principal id="Author">
      <UserId>{user}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <ExecutionTimeLimit>PT10M</ExecutionTimeLimit>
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

/// The part of setting up that needs admin rights: copies the helper into
/// Program Files and registers its task. Run by `--install-helper-elevated`.
pub fn install_elevated() -> Result<PathBuf, String> {
    if !is_elevated() {
        return Err("Setting up the helper needs admin rights.".to_owned());
    }
    let running = std::env::current_exe().map_err(|error| error.to_string())?;
    let source = running
        .parent()
        .map(|folder| folder.join(EXE))
        .filter(|path| path.is_file())
        .ok_or_else(|| format!("{EXE} was not found beside {}", running.display()))?;
    let target = installed_path();
    let folder = target.parent().ok_or("The install path has no folder.")?;
    std::fs::create_dir_all(folder).map_err(|error| error.to_string())?;
    std::fs::copy(&source, &target)
        .map_err(|error| format!("The helper could not be copied: {error}"))?;

    let user = autostart::current_user().ok_or("The account name could not be read.")?;
    // The definition declares UTF-16, so it is written as UTF-16 with a
    // byte-order mark, which is what Task Scheduler expects. It is written
    // beside the helper, where only an administrator can change it.
    let mut bytes = vec![0xFF, 0xFE];
    bytes.extend(
        task_xml(&target, &user)
            .encode_utf16()
            .flat_map(u16::to_le_bytes),
    );
    let file = folder.join("tiddy-helper-task.xml");
    std::fs::write(&file, bytes).map_err(|error| error.to_string())?;
    let created = run_tool(
        "schtasks.exe",
        &[
            "/Create",
            "/TN",
            TASK,
            "/XML",
            &file.to_string_lossy(),
            "/F",
        ],
    );
    let _ = std::fs::remove_file(&file);
    match created {
        Ok(output) if output.status.success() => Ok(target),
        Ok(_) => Err("Task Scheduler would not register the helper.".to_owned()),
        Err(error) => Err(error),
    }
}

/// The part of removing the helper that needs admin rights.
pub fn uninstall_elevated() -> Result<(), String> {
    if !is_elevated() {
        return Err("Removing the helper needs admin rights.".to_owned());
    }
    let _ = run_tool("schtasks.exe", &["/Delete", "/TN", TASK, "/F"]);
    let target = installed_path();
    if target.is_file() {
        std::fs::remove_file(&target).map_err(|error| error.to_string())?;
    }
    if let Some(folder) = records_folder() {
        let _ = std::fs::remove_file(folder.join(LOG));
        // The record goes only once there is nothing left to put back.
        let journal = Journal::in_data_folders(&crate::store::data_dir());
        if journal.outstanding().is_empty() {
            let _ = std::fs::remove_file(folder.join(super::journal::FILE));
        }
    }
    if let Some(folder) = target.parent() {
        let _ = std::fs::remove_dir(folder);
    }
    Ok(())
}

/// Runs this program again with admin rights and `flag`, which makes
/// Windows ask the owner for permission, and waits for it to finish.
/// Returns whether it reported success.
pub fn run_elevated(flag: &str) -> Result<bool, String> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject};
    use windows::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
    use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
    use windows::core::{HSTRING, PCWSTR, w};

    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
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
    // SAFETY: `info` is fully initialised with its own size, and the
    // strings it points to outlive the call. The process handle it returns
    // is waited on and closed here.
    unsafe {
        ShellExecuteExW(&mut info)
            .map_err(|_| "Windows did not get permission to set up the helper.".to_owned())?;
        if info.hProcess.is_invalid() {
            return Err("The elevated step could not be followed.".to_owned());
        }
        WaitForSingleObject(info.hProcess, INFINITE);
        let mut code = 1_u32;
        let read = GetExitCodeProcess(info.hProcess, &mut code).is_ok();
        let _ = CloseHandle(info.hProcess);
        Ok(read && code == 0)
    }
}

/// Sets the helper up, asking the owner for admin rights once.
pub fn install() -> Result<PathBuf, String> {
    if run_elevated("--install-helper-elevated")? && is_installed() {
        Ok(installed_path())
    } else {
        Err("The helper was not set up.".to_owned())
    }
}

/// Removes the helper, asking the owner for admin rights once.
pub fn uninstall() -> Result<(), String> {
    if run_elevated("--uninstall-helper-elevated")? && !is_installed() {
        Ok(())
    } else {
        Err("The helper was not removed.".to_owned())
    }
}

// ----- the helper's side ------------------------------------------------------

/// The signed-in account's security identifier, as text.
pub(crate) fn own_sid() -> Result<String, String> {
    use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree};
    use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    use windows::core::PWSTR;

    // SAFETY: the token handle is opened and closed here. The buffer is
    // larger than any TOKEN_USER and aligned for one; the SID it points to
    // lives inside that buffer, which outlives its use. The string Windows
    // allocates is freed with LocalFree as documented.
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)
            .map_err(|error| error.to_string())?;
        let mut buffer = [0_u64; 32];
        let mut size = 0_u32;
        let read = GetTokenInformation(
            token,
            TokenUser,
            Some(buffer.as_mut_ptr().cast()),
            std::mem::size_of_val(&buffer) as u32,
            &mut size,
        );
        let _ = CloseHandle(token);
        read.map_err(|error| error.to_string())?;
        let user = &*buffer.as_ptr().cast::<TOKEN_USER>();
        let mut text = PWSTR::null();
        ConvertSidToStringSidW(user.User.Sid, &mut text).map_err(|error| error.to_string())?;
        let sid = text.to_string().map_err(|error| error.to_string());
        let _ = LocalFree(Some(HLOCAL(text.0.cast())));
        sid
    }
}

/// The program that runs as process `id`.
fn program_of(id: u32) -> Result<PathBuf, String> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };
    use windows::core::PWSTR;

    // SAFETY: the process handle is opened and closed here, and the name
    // is written into a local buffer whose length is passed in.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id)
            .map_err(|error| error.to_string())?;
        let mut buffer = [0_u16; 1024];
        let mut length = buffer.len() as u32;
        let named = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut length,
        );
        let _ = CloseHandle(process);
        named.map_err(|error| error.to_string())?;
        Ok(PathBuf::from(String::from_utf16_lossy(
            &buffer[..length as usize],
        )))
    }
}

/// Creates the pipe, open only to the owner's account and to the system,
/// and waits for the launcher to connect.
fn listen() -> Result<File, String> {
    use std::os::windows::io::FromRawHandle;
    use windows::Win32::Foundation::{ERROR_PIPE_CONNECTED, GetLastError, HLOCAL, LocalFree};
    use windows::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
    use windows::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
    use windows::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeClientProcessId, PIPE_READMODE_BYTE,
        PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
    };
    use windows::core::HSTRING;

    // Full access for the system and for the owner, nobody else. The label
    // lets the owner's ordinary, unelevated programs open it; without it a
    // pipe made by an elevated program could refuse them.
    let sddl = HSTRING::from(format!(
        "D:P(A;;GA;;;SY)(A;;GA;;;{})S:(ML;;NW;;;ME)",
        own_sid()?
    ));
    let name = HSTRING::from(PIPE);
    // SAFETY: the security descriptor is allocated by Windows, used only
    // for the CreateNamedPipeW call and then freed. The pipe handle is
    // handed to a `File`, which closes it.
    unsafe {
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            &sddl,
            SDDL_REVISION_1,
            &mut descriptor,
            None,
        )
        .map_err(|error| format!("the pipe's access list could not be built: {error}"))?;
        let attributes = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: false.into(),
        };
        let pipe = CreateNamedPipeW(
            &name,
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            4096,
            4096,
            0,
            Some(&attributes),
        );
        let _ = LocalFree(Some(HLOCAL(descriptor.0)));
        if pipe.is_invalid() {
            return Err(format!("the pipe could not be made: {:?}", GetLastError()));
        }
        let file = File::from_raw_handle(pipe.0.cast());
        if let Err(error) = ConnectNamedPipe(pipe, None)
            && error.code() != ERROR_PIPE_CONNECTED.to_hresult()
        {
            return Err(format!("nothing connected: {error}"));
        }
        // Only the installed launcher is answered, from either place it may
        // be in. This keeps mistakes out rather than attacks: where it is
        // installed is on record where any program can change it.
        let mut id = 0_u32;
        GetNamedPipeClientProcessId(pipe, &mut id).map_err(|error| error.to_string())?;
        let caller = program_of(id)?;
        let known = [autostart::install_path(), autostart::admin_install_path()]
            .into_iter()
            .flatten()
            .any(|launcher| autostart::same_file(&caller, &launcher));
        if !known {
            return Err("the program that connected is not the launcher".to_owned());
        }
        Ok(file)
    }
}

/// The helper's whole life: wait for the launcher, answer its requests,
/// exit. Called by `tiddy-helper.exe`.
pub fn serve(data_dir: &Path) -> Result<(), String> {
    if !is_elevated() {
        return Err("the helper was started without admin rights".to_owned());
    }
    // If the launcher never connects, or something hangs, the helper must
    // not stay behind with admin rights.
    let connected = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let seen = connected.clone();
    std::thread::spawn(move || {
        std::thread::sleep(CONNECT_WAIT);
        if !seen.load(std::sync::atomic::Ordering::SeqCst) {
            std::process::exit(2);
        }
        std::thread::sleep(LIFETIME);
        std::process::exit(3);
    });

    let pipe = listen()?;
    connected.store(true, std::sync::atomic::Ordering::SeqCst);
    let catalog = Catalog::shipped();
    let mut trimmer = Trimmer::new(&catalog, Windows, Journal::for_helper(data_dir)?);
    let mut writer = pipe.try_clone().map_err(|error| error.to_string())?;
    answer(&mut trimmer, &mut BufReader::new(pipe), &mut writer);
    Ok(())
}

/// Answers requests until there are no more, or one is not even a line of a
/// request's length.
fn answer<S: System>(trimmer: &mut Trimmer<'_, S>, input: &mut impl BufRead, out: &mut impl Write) {
    while let Ok(Some(line)) = read_line(input, LONGEST_REQUEST) {
        let reply = match parse(line.trim_end(), trimmer.catalog) {
            Ok(request) => carry_out(trimmer, &request),
            Err(error) => Reply {
                lines: Vec::new(),
                error: Some(error),
            },
        };
        if send(out, &reply).is_err() {
            break;
        }
    }
}

/// Notes why the helper stopped. It has no window and no console, so its log
/// is the only place a failure can be seen. The log is in its own folder,
/// never in the owner's, where a link could lead the helper to any file.
pub fn log_failure(error: &str) {
    if let Some(folder) = records_folder() {
        let _ = log_in(&folder, error);
    }
}

fn log_in(folder: &Path, error: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(folder)?;
    let file = folder.join(LOG);
    // Any program can start the helper as often as it likes.
    if std::fs::metadata(&file).is_ok_and(|about| about.len() >= LARGEST_LOG) {
        std::fs::remove_file(&file)?;
    }
    let mut log = OpenOptions::new().create(true).append(true).open(file)?;
    writeln!(log, "{} {error}", super::journal::now_text())
}

#[cfg(test)]
mod tests {
    use super::super::catalog::Target;
    use super::super::system::fake::FakeSystem;
    use super::super::value::Value;
    use super::*;

    const CATALOG: &str = r#"{
        "protected": [],
        "items": [
            {"id": "service.updater", "tier": "safe", "name": "Updater", "what": "w",
             "if_off": "o", "saves": "s", "recommended": true,
             "target": {"kind": "service", "name": "Updater"}},
            {"id": "task.census", "tier": "safe", "name": "Census", "what": "w", "if_off": "o",
             "saves": "s", "recommended": true,
             "target": {"kind": "task", "path": "\\Census"}}
        ]
    }"#;

    #[test]
    fn the_four_requests_are_accepted() {
        let catalog = Catalog::parse(CATALOG).unwrap();
        assert_eq!(
            parse("apply service.updater", &catalog),
            Ok(Request::Apply("service.updater".into()))
        );
        assert_eq!(
            parse("revert task.census", &catalog),
            Ok(Request::Revert("task.census".into()))
        );
        assert_eq!(parse("restore-all", &catalog), Ok(Request::RestoreAll));
        assert_eq!(parse("report", &catalog), Ok(Request::Report));
    }

    #[test]
    fn anything_else_is_refused() {
        let catalog = Catalog::parse(CATALOG).unwrap();
        for line in [
            "",
            "apply",
            "apply ",
            "apply service.winmgmt",
            "apply  service.updater",
            "apply service.updater extra",
            " apply service.updater",
            "APPLY service.updater",
            "apply SERVICE.UPDATER",
            "revert",
            "revert C:\\Windows\\System32",
            "restore-all now",
            "report service.updater",
            "run cmd.exe /c del",
            "sc config WinDefend start= disabled",
            "set HKLM\\SOFTWARE\\x 1",
            "apply service.updater\nrevert task.census",
            "apply service.updater; report",
        ] {
            assert!(parse(line, &catalog).is_err(), "{line:?} should be refused");
        }
        assert!(parse(&format!("apply {}", "x".repeat(300)), &catalog).is_err());
    }

    #[test]
    fn a_request_reads_back_from_its_own_line() {
        let catalog = Catalog::parse(CATALOG).unwrap();
        for request in [
            Request::Apply("service.updater".into()),
            Request::Revert("task.census".into()),
            Request::RestoreAll,
            Request::Report,
        ] {
            assert_eq!(parse(&request.line(), &catalog), Ok(request));
        }
    }

    #[test]
    fn replies_cross_the_pipe_intact() {
        let replies = [
            Reply {
                lines: vec!["a: Automatic -> Manual".into(), "b: left as it was".into()],
                error: None,
            },
            Reply {
                lines: vec!["a: NOT put back".into()],
                error: Some("1 could not be put back".into()),
            },
            Reply::default(),
        ];
        let mut wire = Vec::new();
        for reply in &replies {
            send(&mut wire, reply).unwrap();
        }
        let mut reader = BufReader::new(wire.as_slice());
        for reply in &replies {
            assert_eq!(&receive(&mut reader).unwrap(), reply);
        }
        assert!(receive(&mut reader).is_err());
    }

    #[test]
    fn a_line_without_end_is_given_up_early() {
        /// Sends the same byte for ever, and counts them.
        struct Endless(usize);
        impl Read for Endless {
            fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
                buffer.fill(b'x');
                self.0 += buffer.len();
                Ok(buffer.len())
            }
        }
        let mut input = BufReader::with_capacity(64, Endless(0));
        assert!(read_line(&mut input, LONGEST_REQUEST).is_err());
        assert!(input.get_ref().0 < 1000);

        let mut input = BufReader::new("report\r\napply x\n\nlast".as_bytes());
        let mut lines = Vec::new();
        while let Some(line) = read_line(&mut input, 7).unwrap() {
            lines.push(line);
        }
        assert_eq!(lines, ["report", "apply x", "", "last"]);
        assert!(read_line(&mut "apply xy\n".as_bytes(), 7).is_err());
        assert!(read_line(&mut [0xFF, b'\n'].as_slice(), 7).is_err());
    }

    #[test]
    fn the_helper_answers_each_request_and_stops_at_an_endless_one() {
        let catalog = Catalog::parse(CATALOG).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let journal = Journal::open(&[dir.path().to_path_buf()]);
        let mut trimmer = Trimmer::new(&catalog, FakeSystem::default(), journal);
        let sent = format!("report\nformat c:\n{}\nreport\n", "x".repeat(5000));
        let mut out = Vec::new();
        answer(&mut trimmer, &mut BufReader::new(sent.as_bytes()), &mut out);
        let mut out = BufReader::new(out.as_slice());
        assert_eq!(receive(&mut out).unwrap().error, None);
        assert!(receive(&mut out).unwrap().error.is_some());
        assert!(receive(&mut out).is_err());
    }

    #[test]
    fn replies_that_came_are_kept_when_the_helper_stops() {
        let reply = Reply {
            lines: vec!["service.updater: Automatic -> Manual".into()],
            error: None,
        };
        let mut wire = Vec::new();
        send(&mut wire, &reply).unwrap();
        let requests = [
            Request::Apply("service.updater".into()),
            Request::Apply("task.census".into()),
        ];
        let mut sent = Vec::new();
        let (replies, error) = exchange(&mut wire.as_slice(), &mut sent, &requests);
        assert_eq!(replies, [reply]);
        assert!(error.is_some());
        assert_eq!(sent, b"apply service.updater\napply task.census\n");
    }

    #[test]
    fn the_helper_is_set_up_only_for_a_tiddy_without_admin_rights() {
        let wanted = |elevated, needs_admin, first, there| {
            setup_wanted(elevated, needs_admin, first, || there)
        };
        assert!(wanted(false, true, false, false));
        assert!(wanted(false, false, true, false));
        assert!(!wanted(false, true, true, true));
        assert!(!wanted(false, false, false, false));
        assert!(!wanted(true, true, true, false));
    }

    #[test]
    fn the_log_never_grows_without_end() {
        let dir = tempfile::tempdir().unwrap();
        for _ in 0..100 {
            log_in(dir.path(), &"x".repeat(2000)).unwrap();
        }
        let size = std::fs::metadata(dir.path().join(LOG)).unwrap().len();
        assert!(size > 0 && size < LARGEST_LOG + 3000);
    }

    #[test]
    fn requests_are_carried_out_through_the_trimmer() {
        let catalog = Catalog::parse(CATALOG).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let service = Target::Service {
            name: "Updater".into(),
            disable: false,
        };
        let start = Value::Service {
            start: 2,
            delayed: false,
        };
        let system = FakeSystem {
            elevated: true,
            ..FakeSystem::default()
        }
        .with(&service, start.clone());
        let journal = Journal::open(&[dir.path().to_path_buf()]);
        let mut trimmer = Trimmer::new(&catalog, system, journal);

        let reply = carry_out(&mut trimmer, &Request::Apply("service.updater".into()));
        assert_eq!(reply.error, None);
        assert_eq!(reply.lines, ["service.updater: Automatic -> Manual"]);

        // The census task is not on this pretend PC.
        let reply = carry_out(&mut trimmer, &Request::Apply("task.census".into()));
        assert!(reply.error.is_some());

        let report = carry_out(&mut trimmer, &Request::Report);
        assert_eq!(
            report.lines,
            [
                "service.updater: Off, by Tiddy",
                "task.census: Not on this PC"
            ]
        );

        let reply = carry_out(&mut trimmer, &Request::RestoreAll);
        assert_eq!(reply.error, None);
        assert_eq!(trimmer.system.value(&service), Some(start));
    }

    #[test]
    fn the_helper_task_runs_elevated_and_never_by_itself() {
        let xml = task_xml(
            Path::new(r"C:\Program Files\Tiddy\tiddy-helper.exe"),
            r"PC\jo",
        );
        assert!(xml.contains("<RunLevel>HighestAvailable</RunLevel>"));
        assert!(xml.contains("<Triggers />"));
        assert!(xml.contains("<AllowStartOnDemand>true</AllowStartOnDemand>"));
        assert!(xml.contains(r#"<Command>"C:\Program Files\Tiddy\tiddy-helper.exe"</Command>"#));
        assert!(xml.contains(r"<UserId>PC\jo</UserId>"));
    }
}
