//! Opening things as the signed-in owner, without administrator rights,
//! when Explorer's desktop is not there to do it.
//!
//! Tiddy often runs with administrator rights, and games, apps and links
//! must not inherit them. The usual way to drop them is to ask Explorer's
//! desktop to open the target (see [`crate::launch`]). When another shell
//! has replaced Explorer that desktop does not exist, so Tiddy starts a
//! second copy of itself with [`OPEN_FLAG`], which opens the target with
//! `ShellExecuteEx` exactly as Explorer would, and exits.
//!
//! With administrator rights, that copy is started with the token of the
//! shell's own process, the program that owns the shell window or the
//! taskbar. The token is used only if it belongs to the same account as
//! Tiddy, is not elevated, is at medium integrity or lower, is in the same
//! session and is not an app container; the started copy is held suspended
//! and its own token checked the same way before it may run. Tiddy never
//! falls back to opening anything with its own rights.

use std::ffi::{OsStr, OsString};
use std::path::Path;
use std::time::Duration;

use windows::Win32::Foundation::{CloseHandle, HANDLE};

/// The flag that makes Tiddy open one target as the owner and exit.
pub const OPEN_FLAG: &str = "--shell-open";

/// The exit code of an opener that found itself with administrator rights
/// and so opened nothing.
pub const REFUSED_ELEVATED: u32 = 0xE000_0001;
/// The exit code of an opener given anything other than its three values.
pub const BAD_ARGUMENTS: u32 = 0xE000_0002;

/// How long Tiddy waits to hear whether the opener managed. An opener still
/// running after this is usually waiting on a Windows permission prompt, and
/// is taken to have worked.
const OPENER_WAIT: Duration = Duration::from_secs(10);

/// The relative id of the medium integrity level, the level of the owner's
/// ordinary programs.
pub const MEDIUM_INTEGRITY: u32 = 0x2000;

/// How a target is opened without administrator rights.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// Through Explorer's desktop, which runs with the owner's own rights.
    Desktop,
    /// Through a copy of Tiddy started normally: Tiddy has no
    /// administrator rights, so the copy has none either.
    Opener,
    /// Through a copy of Tiddy started with the checked token of the
    /// shell's process, because Tiddy has administrator rights.
    OpenerWithShellToken,
}

/// Chooses the route. Explorer's desktop always comes first when it is
/// there, so nothing changes on a PC that runs Explorer.
pub fn route(desktop_available: bool, elevated: bool) -> Route {
    if desktop_available {
        Route::Desktop
    } else if elevated {
        Route::OpenerWithShellToken
    } else {
        Route::Opener
    }
}

/// What is known about a token another program may be started with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TokenFacts {
    /// The token's account is the account Tiddy runs as.
    pub same_user: bool,
    /// The token has administrator rights.
    pub elevated: bool,
    /// The relative id of the token's integrity level.
    pub integrity: u32,
    /// The token is in the session Tiddy runs in.
    pub same_session: bool,
    /// The token belongs to an app container.
    pub app_container: bool,
}

/// Why a token may not be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    OtherUser,
    Elevated,
    HighIntegrity(u32),
    OtherSession,
    AppContainer,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::OtherUser => write!(f, "it belongs to another account"),
            Self::Elevated => write!(f, "it has administrator rights"),
            Self::HighIntegrity(level) => {
                write!(f, "its integrity level ({level:#x}) is above medium")
            }
            Self::OtherSession => write!(f, "it is in another session"),
            Self::AppContainer => write!(f, "it is an app container"),
        }
    }
}

/// Decides whether a token may be used to start a program as the owner
/// without administrator rights.
pub fn judge(facts: &TokenFacts) -> Result<(), Refusal> {
    if !facts.same_user {
        Err(Refusal::OtherUser)
    } else if facts.elevated {
        Err(Refusal::Elevated)
    } else if facts.integrity > MEDIUM_INTEGRITY {
        Err(Refusal::HighIntegrity(facts.integrity))
    } else if !facts.same_session {
        Err(Refusal::OtherSession)
    } else if facts.app_container {
        Err(Refusal::AppContainer)
    } else {
        Ok(())
    }
}

/// One argument quoted so that the usual Windows command-line rules (those
/// of `CommandLineToArgvW` and the C runtime) read it back unchanged.
pub fn quote(argument: &str) -> String {
    if !argument.is_empty() && !argument.contains([' ', '\t', '\n', '\u{b}', '"']) {
        return argument.to_owned();
    }
    let mut quoted = String::with_capacity(argument.len() + 2);
    quoted.push('"');
    let mut backslashes = 0;
    for character in argument.chars() {
        match character {
            '\\' => backslashes += 1,
            '"' => {
                // Backslashes before a quote are doubled, and the quote
                // itself is escaped.
                quoted.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                quoted.push('"');
                backslashes = 0;
            }
            _ => {
                quoted.extend(std::iter::repeat_n('\\', backslashes));
                quoted.push(character);
                backslashes = 0;
            }
        }
    }
    // Backslashes before the closing quote are doubled too.
    quoted.extend(std::iter::repeat_n('\\', backslashes * 2));
    quoted.push('"');
    quoted
}

/// A whole command line: the program in quotes, as Windows reads the first
/// word without escapes, then each argument quoted. `None` if the program's
/// path holds a quote, which no real path does.
pub fn command_line(program: &str, arguments: &[&str]) -> Option<String> {
    if program.contains('"') {
        return None;
    }
    let mut line = format!("\"{program}\"");
    for argument in arguments {
        line.push(' ');
        line.push_str(&quote(argument));
    }
    Some(line)
}

/// The arguments the opener is given: the flag, then what to open, the
/// parameters to give it and the folder to start in, empty when there are
/// none.
pub fn opener_arguments<'a>(
    target: &'a str,
    parameters: Option<&'a str>,
    folder: Option<&'a str>,
) -> [&'a str; 4] {
    [
        OPEN_FLAG,
        target,
        parameters.unwrap_or(""),
        folder.unwrap_or(""),
    ]
}

/// What the opener's exit code means. `None` is an opener still running
/// when Tiddy stopped waiting.
pub fn opener_outcome(code: Option<u32>) -> Result<(), String> {
    match code {
        None | Some(0) => Ok(()),
        Some(REFUSED_ELEVATED) => {
            Err("the opener had administrator rights, so nothing was opened".to_owned())
        }
        Some(BAD_ARGUMENTS) => Err("the opener was not told what to open".to_owned()),
        Some(code) => Err(std::io::Error::from_raw_os_error(code as i32).to_string()),
    }
}

// ----- Windows -----------------------------------------------------------------

/// A handle closed when dropped.
pub struct Owned(pub HANDLE);

impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: the handle is owned by this value and closed once.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

/// Reads one class of information about `token` into a buffer aligned for
/// any of the structures Windows returns.
fn token_information(
    token: HANDLE,
    class: windows::Win32::Security::TOKEN_INFORMATION_CLASS,
) -> Option<Vec<u64>> {
    use windows::Win32::Security::GetTokenInformation;
    let mut size = 0_u32;
    // SAFETY: the first call only asks for the size; the second writes into
    // a buffer of at least that size.
    unsafe {
        let _ = GetTokenInformation(token, class, None, 0, &mut size);
        if size == 0 {
            return None;
        }
        let mut buffer = vec![0_u64; (size as usize).div_ceil(8)];
        GetTokenInformation(
            token,
            class,
            Some(buffer.as_mut_ptr().cast()),
            size,
            &mut size,
        )
        .ok()?;
        Some(buffer)
    }
}

/// A four-byte piece of information about `token`.
fn token_number(
    token: HANDLE,
    class: windows::Win32::Security::TOKEN_INFORMATION_CLASS,
) -> Option<u32> {
    token_information(token, class).map(|buffer| buffer[0] as u32)
}

/// The integrity level of `token`, as the last part of its label's SID.
fn integrity(token: HANDLE) -> Option<u32> {
    use windows::Win32::Security::{
        GetSidSubAuthority, GetSidSubAuthorityCount, TOKEN_MANDATORY_LABEL, TokenIntegrityLevel,
    };
    let buffer = token_information(token, TokenIntegrityLevel)?;
    // SAFETY: the buffer holds a TOKEN_MANDATORY_LABEL whose SID points into
    // the same buffer, which lives until the end of this function.
    unsafe {
        let label = &*buffer.as_ptr().cast::<TOKEN_MANDATORY_LABEL>();
        let sid = label.Label.Sid;
        let count = *GetSidSubAuthorityCount(sid);
        if count == 0 {
            return None;
        }
        Some(*GetSidSubAuthority(sid, u32::from(count) - 1))
    }
}

/// Whether two tokens are of the same account.
fn same_user(token: HANDLE, other: HANDLE) -> Option<bool> {
    use windows::Win32::Security::{EqualSid, TOKEN_USER, TokenUser};
    let first = token_information(token, TokenUser)?;
    let second = token_information(other, TokenUser)?;
    // SAFETY: each buffer holds a TOKEN_USER whose SID points into that
    // buffer, and both live until the end of this function.
    unsafe {
        let first = &*first.as_ptr().cast::<TOKEN_USER>();
        let second = &*second.as_ptr().cast::<TOKEN_USER>();
        Some(EqualSid(first.User.Sid, second.User.Sid).is_ok())
    }
}

/// What is known about `token`, compared with `own`, Tiddy's own token.
pub fn facts(token: HANDLE, own: HANDLE) -> Option<TokenFacts> {
    use windows::Win32::Security::{TokenElevation, TokenIsAppContainer, TokenSessionId};
    Some(TokenFacts {
        same_user: same_user(token, own)?,
        elevated: token_number(token, TokenElevation)? != 0,
        integrity: integrity(token)?,
        same_session: token_number(token, TokenSessionId)? == token_number(own, TokenSessionId)?,
        app_container: token_number(token, TokenIsAppContainer)? != 0,
    })
}

/// Tiddy's own token, for reading only.
pub fn own_token() -> Result<Owned, String> {
    use windows::Win32::Security::TOKEN_QUERY;
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    let mut token = HANDLE::default();
    // SAFETY: the handle written is owned by the returned value.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }
        .map_err(|error| format!("Tiddy's own token could not be read: {error}"))?;
    Ok(Owned(token))
}

/// The programs that own the shell window and the taskbar, in that order,
/// without repeats and never Tiddy itself.
pub fn shell_processes() -> Vec<u32> {
    use windows::Win32::System::Threading::GetCurrentProcessId;
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowW, GetShellWindow, GetWindowThreadProcessId,
    };
    use windows::core::w;
    // SAFETY: each call takes no pointer or a static string, and a window
    // that has gone away only makes the lookup fail.
    unsafe {
        let own = GetCurrentProcessId();
        let windows = [
            Some(GetShellWindow()),
            FindWindowW(w!("Shell_TrayWnd"), None).ok(),
        ];
        let mut ids = Vec::new();
        for window in windows.into_iter().flatten() {
            if window.is_invalid() {
                continue;
            }
            let mut id = 0_u32;
            GetWindowThreadProcessId(window, Some(&mut id));
            if id != 0 && id != own && !ids.contains(&id) {
                ids.push(id);
            }
        }
        ids
    }
}

/// A primary token copied from the process with this id, with the rights
/// needed to start a program with it.
pub fn primary_token_of(process_id: u32) -> Result<Owned, String> {
    use windows::Win32::Security::{
        DuplicateTokenEx, SecurityImpersonation, TOKEN_ADJUST_DEFAULT, TOKEN_ADJUST_SESSIONID,
        TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE, TOKEN_QUERY, TokenPrimary,
    };
    use windows::Win32::System::Threading::{
        OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    // SAFETY: every handle opened here is owned by an `Owned` and closed.
    unsafe {
        let process = Owned(
            OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process_id)
                .map_err(|error| format!("process {process_id} could not be opened: {error}"))?,
        );
        let mut token = HANDLE::default();
        OpenProcessToken(process.0, TOKEN_QUERY | TOKEN_DUPLICATE, &mut token).map_err(
            |error| format!("the token of process {process_id} could not be read: {error}"),
        )?;
        let token = Owned(token);
        let mut primary = HANDLE::default();
        DuplicateTokenEx(
            token.0,
            TOKEN_QUERY
                | TOKEN_DUPLICATE
                | TOKEN_ASSIGN_PRIMARY
                | TOKEN_ADJUST_DEFAULT
                | TOKEN_ADJUST_SESSIONID,
            None,
            SecurityImpersonation,
            TokenPrimary,
            &mut primary,
        )
        .map_err(|error| {
            format!("the token of process {process_id} could not be copied: {error}")
        })?;
        Ok(Owned(primary))
    }
}

/// The first shell token that passes every check. The checks are made on
/// the copy that will be used, so nothing can change between the check and
/// the use.
pub fn checked_shell_token() -> Result<Owned, String> {
    let own = own_token()?;
    let mut reasons = Vec::new();
    for id in shell_processes() {
        let token = match primary_token_of(id) {
            Ok(token) => token,
            Err(error) => {
                reasons.push(error);
                continue;
            }
        };
        match facts(token.0, own.0).map(|facts| judge(&facts)) {
            Some(Ok(())) => return Ok(token),
            Some(Err(refusal)) => reasons.push(format!("the shell's token was refused: {refusal}")),
            None => reasons.push(format!("the token of process {id} could not be read")),
        }
    }
    if reasons.is_empty() {
        Err("no shell is running to start it from".to_owned())
    } else {
        Err(reasons.join("; "))
    }
}

/// A process started suspended, so that it can be checked before it runs.
pub struct Started {
    pub process: Owned,
    pub thread: Owned,
    pub id: u32,
}

/// Starts `program` with the whole `line` as its command line and `token`
/// as its rights, suspended and with its window hidden. Needs the right to
/// impersonate, which an elevated administrator has and an ordinary
/// program does not.
pub fn start_with_token(token: HANDLE, program: &Path, line: &str) -> Result<Started, String> {
    use windows::Win32::System::Threading::{
        CREATE_PROCESS_LOGON_FLAGS, CREATE_SUSPENDED, CreateProcessWithTokenW, PROCESS_INFORMATION,
        STARTF_USESHOWWINDOW, STARTUPINFOW,
    };
    use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
    use windows::core::{HSTRING, PWSTR};

    let mut desktop: Vec<u16> = "winsta0\\default".encode_utf16().chain([0]).collect();
    let mut line: Vec<u16> = line.encode_utf16().chain([0]).collect();
    let startup = STARTUPINFOW {
        cb: std::mem::size_of::<STARTUPINFOW>() as u32,
        lpDesktop: PWSTR(desktop.as_mut_ptr()),
        dwFlags: STARTF_USESHOWWINDOW,
        wShowWindow: SW_HIDE.0 as u16,
        ..Default::default()
    };
    let mut information = PROCESS_INFORMATION::default();
    // SAFETY: every string is null-terminated and outlives the call, the
    // command line is a writable buffer as the call requires, and the
    // handles returned are owned by the result.
    unsafe {
        CreateProcessWithTokenW(
            token,
            CREATE_PROCESS_LOGON_FLAGS(0),
            &HSTRING::from(program.as_os_str()),
            Some(PWSTR(line.as_mut_ptr())),
            CREATE_SUSPENDED,
            None,
            None,
            &startup,
            &mut information,
        )
        .map_err(|error| format!("the opener could not be started: {error}"))?;
    }
    Ok(Started {
        process: Owned(information.hProcess),
        thread: Owned(information.hThread),
        id: information.dwProcessId,
    })
}

/// What is known about the token of a process Tiddy started.
fn process_facts(process: HANDLE, own: HANDLE) -> Option<TokenFacts> {
    use windows::Win32::Security::TOKEN_QUERY;
    use windows::Win32::System::Threading::OpenProcessToken;
    let mut token = HANDLE::default();
    // SAFETY: the handle written is owned by `Owned` and closed.
    unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) }.ok()?;
    let token = Owned(token);
    facts(token.0, own)
}

/// Checks the suspended process and lets it run, or ends it unrun.
pub fn check_and_resume(started: &Started) -> Result<(), String> {
    use windows::Win32::System::Threading::{ResumeThread, TerminateProcess};
    let own = own_token()?;
    let verdict = process_facts(started.process.0, own.0)
        .ok_or_else(|| "the opener's token could not be read".to_owned())
        .and_then(|facts| {
            judge(&facts).map_err(|refusal| format!("the opener was refused: {refusal}"))
        });
    // SAFETY: both handles belong to the process Tiddy has just started.
    unsafe {
        match verdict {
            Ok(()) => {
                ResumeThread(started.thread.0);
                Ok(())
            }
            Err(error) => {
                let _ = TerminateProcess(started.process.0, 1);
                Err(error)
            }
        }
    }
}

/// Waits a while for a process and returns its exit code, or `None` if it
/// is still running.
pub fn exit_code(process: HANDLE, wait: Duration) -> Option<u32> {
    use windows::Win32::Foundation::WAIT_OBJECT_0;
    use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
    // SAFETY: the handle is a live process handle owned by the caller.
    unsafe {
        if WaitForSingleObject(process, wait.as_millis() as u32) != WAIT_OBJECT_0 {
            return None;
        }
        let mut code = 0_u32;
        GetExitCodeProcess(process, &mut code).ok()?;
        Some(code)
    }
}

/// Lets the process with this id bring its window to the front, as a
/// program started by the one in front may.
fn allow_to_front(id: u32) {
    // SAFETY: the call takes a process id and fails harmlessly.
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(id);
    }
}

/// Opens `target` with `parameters` in `folder` through a copy of Tiddy
/// that has no administrator rights. With `elevated`, the copy is started
/// with the checked token of the shell's process; otherwise it is started
/// normally and has Tiddy's own ordinary rights.
pub fn open(
    target: &OsStr,
    parameters: Option<&str>,
    folder: Option<&Path>,
    elevated: bool,
) -> Result<(), String> {
    let program = std::env::current_exe()
        .map_err(|error| format!("Tiddy's own program could not be found: {error}"))?;
    let target = target.to_string_lossy();
    let folder = folder.map(|folder| folder.to_string_lossy());
    let arguments = opener_arguments(&target, parameters, folder.as_deref());
    if elevated {
        let token = checked_shell_token()?;
        let line = command_line(&program.to_string_lossy(), &arguments)
            .ok_or("Tiddy's own path could not be used.")?;
        let started = start_with_token(token.0, &program, &line)?;
        check_and_resume(&started)?;
        allow_to_front(started.id);
        opener_outcome(exit_code(started.process.0, OPENER_WAIT))
    } else {
        use std::os::windows::io::AsRawHandle;
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let rest: Vec<String> = arguments.iter().map(|argument| quote(argument)).collect();
        let child = std::process::Command::new(&program)
            .raw_arg(rest.join(" "))
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|error| format!("the opener could not be started: {error}"))?;
        allow_to_front(child.id());
        opener_outcome(exit_code(HANDLE(child.as_raw_handle()), OPENER_WAIT))
    }
}

/// The opener's side: opens `arguments[0]` with `arguments[1]` as its
/// parameters in the folder `arguments[2]`, the way Explorer would, and
/// returns the exit code. Refuses to open anything with administrator
/// rights.
pub fn serve_open(arguments: &[OsString]) -> u32 {
    use windows::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx,
    };
    use windows::Win32::System::Threading::GetProcessId;
    use windows::Win32::UI::Shell::{
        SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
        ShellExecuteExW,
    };
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::{HSTRING, PCWSTR, w};

    if crate::trimmer::windows::is_elevated() {
        return REFUSED_ELEVATED;
    }
    let [target, parameters, folder] = arguments else {
        return BAD_ARGUMENTS;
    };
    if target.is_empty() {
        return BAD_ARGUMENTS;
    }
    let text = |value: &OsString| (!value.is_empty()).then(|| HSTRING::from(value.as_os_str()));
    let target = HSTRING::from(target.as_os_str());
    let parameters = text(parameters);
    let folder = text(folder);
    let pointer = |value: &Option<HSTRING>| {
        value
            .as_ref()
            .map_or(PCWSTR::null(), |v| PCWSTR(v.as_ptr()))
    };
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI | SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("open"),
        lpFile: PCWSTR(target.as_ptr()),
        lpParameters: pointer(&parameters),
        lpDirectory: pointer(&folder),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: COM is initialised for this thread as ShellExecuteEx asks;
    // `info` carries its own size and every string outlives the call. The
    // process handle returned is closed here.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        match ShellExecuteExW(&mut info) {
            Ok(()) => {
                if !info.hProcess.is_invalid() {
                    allow_to_front(GetProcessId(info.hProcess));
                    let _ = CloseHandle(info.hProcess);
                }
                0
            }
            Err(error) => {
                let code = error.code().0 as u32;
                // A Windows error wrapped as a result keeps its own number.
                if code & 0xFFFF_0000 == 0x8007_0000 {
                    code & 0xFFFF
                } else {
                    code
                }
            }
        }
    }
}

/// A report of how Tiddy would open things as the owner here, for checking
/// by hand. Starts nothing.
pub fn report(desktop_available: bool) -> String {
    let elevated = crate::trimmer::windows::is_elevated();
    let mut lines = vec![
        format!("elevated={elevated} desktop_available={desktop_available}"),
        format!("route={:?}", route(desktop_available, elevated)),
    ];
    let own = own_token();
    if let Ok(own) = &own {
        lines.push(format!("own={:?}", facts(own.0, own.0)));
    }
    for id in shell_processes() {
        let line = match (primary_token_of(id), &own) {
            (Ok(token), Ok(own)) => match facts(token.0, own.0) {
                Some(facts) => format!("shell process {id}: {facts:?} verdict={:?}", judge(&facts)),
                None => format!("shell process {id}: token could not be read"),
            },
            (Err(error), _) => format!("shell process {id}: {error}"),
            (_, Err(error)) => error.clone(),
        };
        lines.push(line);
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ordinary() -> TokenFacts {
        TokenFacts {
            same_user: true,
            elevated: false,
            integrity: MEDIUM_INTEGRITY,
            same_session: true,
            app_container: false,
        }
    }

    #[test]
    fn the_desktop_comes_first_whenever_it_is_there() {
        assert_eq!(route(true, true), Route::Desktop);
        assert_eq!(route(true, false), Route::Desktop);
        assert_eq!(route(false, true), Route::OpenerWithShellToken);
        assert_eq!(route(false, false), Route::Opener);
    }

    #[test]
    fn only_an_ordinary_token_of_the_same_account_is_accepted() {
        assert_eq!(judge(&ordinary()), Ok(()));
        let low = TokenFacts {
            integrity: 0x1000,
            ..ordinary()
        };
        assert_eq!(judge(&low), Ok(()));
        let cases = [
            (
                TokenFacts {
                    same_user: false,
                    ..ordinary()
                },
                Refusal::OtherUser,
            ),
            (
                TokenFacts {
                    elevated: true,
                    ..ordinary()
                },
                Refusal::Elevated,
            ),
            (
                TokenFacts {
                    integrity: 0x2100,
                    ..ordinary()
                },
                Refusal::HighIntegrity(0x2100),
            ),
            (
                TokenFacts {
                    integrity: 0x3000,
                    ..ordinary()
                },
                Refusal::HighIntegrity(0x3000),
            ),
            (
                TokenFacts {
                    same_session: false,
                    ..ordinary()
                },
                Refusal::OtherSession,
            ),
            (
                TokenFacts {
                    app_container: true,
                    ..ordinary()
                },
                Refusal::AppContainer,
            ),
        ];
        for (facts, refusal) in cases {
            assert_eq!(judge(&facts), Err(refusal), "{facts:?}");
        }
    }

    #[test]
    fn an_elevated_token_of_another_account_is_refused_for_the_account_first() {
        let facts = TokenFacts {
            same_user: false,
            elevated: true,
            integrity: 0x3000,
            ..ordinary()
        };
        assert_eq!(judge(&facts), Err(Refusal::OtherUser));
    }

    /// What `CommandLineToArgvW` reads back from a command line.
    fn read_back(line: &str) -> Vec<String> {
        use windows::Win32::Foundation::{HLOCAL, LocalFree};
        use windows::Win32::UI::Shell::CommandLineToArgvW;
        let wide = windows::core::HSTRING::from(line);
        let mut count = 0;
        // SAFETY: the line is null-terminated; the array Windows allocates
        // is read within its count and freed once.
        unsafe {
            let array = CommandLineToArgvW(&wide, &mut count);
            let words = (0..count as usize)
                .map(|index| (*array.add(index)).to_string().unwrap())
                .collect();
            let _ = LocalFree(Some(HLOCAL(array.cast())));
            words
        }
    }

    #[test]
    fn plain_arguments_are_left_alone() {
        assert_eq!(quote("-windowed"), "-windowed");
        assert_eq!(quote(r"C:\Games\a.exe"), r"C:\Games\a.exe");
    }

    #[test]
    fn awkward_arguments_are_quoted() {
        assert_eq!(quote(""), "\"\"");
        assert_eq!(quote("My Save"), "\"My Save\"");
        assert_eq!(quote(r#"say "hi""#), r#""say \"hi\"""#);
        assert_eq!(quote(r"C:\My Games\"), r#""C:\My Games\\""#);
        assert_eq!(quote(r#"a\"b"#), r#""a\\\"b""#);
    }

    #[test]
    fn every_argument_reads_back_unchanged() {
        let arguments = [
            "",
            "plain",
            "with space",
            "tab\there",
            r#"quote " inside"#,
            r"trailing\",
            r"C:\Program Files\Game\",
            r#"back\\"slash"#,
            r"\\server\share\x y",
            "--app=https://example.com/?a=1&b=2",
            r#"""#,
            r"\",
        ];
        let line = command_line(r"C:\Program Files\Tiddy\tiddy.exe", &arguments).unwrap();
        let words = read_back(&line);
        assert_eq!(words[0], r"C:\Program Files\Tiddy\tiddy.exe");
        assert_eq!(&words[1..], &arguments.map(str::to_owned));
    }

    #[test]
    fn a_program_path_with_a_quote_is_refused() {
        assert_eq!(command_line(r#"C:\a"b.exe"#, &[]), None);
    }

    #[test]
    fn the_opener_is_given_exactly_three_values() {
        let line = command_line(
            r"C:\Tiddy\tiddy.exe",
            &opener_arguments(r"C:\Users\Me\Desktop\Game.lnk", None, None),
        )
        .unwrap();
        assert_eq!(
            read_back(&line)[1..],
            [OPEN_FLAG, r"C:\Users\Me\Desktop\Game.lnk", "", ""]
        );
        let line = command_line(
            r"C:\Tiddy\tiddy.exe",
            &opener_arguments(
                r"C:\Brave\brave.exe",
                Some("--app=https://a.b"),
                Some(r"C:\Brave"),
            ),
        )
        .unwrap();
        assert_eq!(
            read_back(&line)[1..],
            [
                OPEN_FLAG,
                r"C:\Brave\brave.exe",
                "--app=https://a.b",
                r"C:\Brave"
            ]
        );
    }

    #[test]
    fn the_openers_exit_code_becomes_a_reason() {
        assert_eq!(opener_outcome(Some(0)), Ok(()));
        assert_eq!(opener_outcome(None), Ok(()));
        assert!(
            opener_outcome(Some(REFUSED_ELEVATED))
                .unwrap_err()
                .contains("administrator")
        );
        assert!(opener_outcome(Some(BAD_ARGUMENTS)).is_err());
        // ERROR_FILE_NOT_FOUND
        assert!(opener_outcome(Some(2)).is_err());
    }

    #[test]
    fn tiddys_own_token_passes_the_checks_when_not_elevated() {
        let own = own_token().unwrap();
        let facts = facts(own.0, own.0).unwrap();
        assert!(facts.same_user && facts.same_session);
        if !crate::trimmer::windows::is_elevated() {
            assert_eq!(judge(&facts), Ok(()));
        } else {
            assert_eq!(judge(&facts), Err(Refusal::Elevated));
        }
    }

    /// Reads the shell's processes' tokens, as the elevated route does.
    /// Skipped where no shell runs. On a build server the shell itself can
    /// run as administrator; its token must then be refused.
    #[test]
    fn the_shells_tokens_can_be_copied_and_judged() {
        let own = own_token().unwrap();
        for id in shell_processes() {
            let token = primary_token_of(id).unwrap();
            let facts = facts(token.0, own.0).unwrap();
            assert!(facts.same_user, "{id}: {facts:?}");
            let wanted = if facts.elevated {
                Err(Refusal::Elevated)
            } else {
                Ok(())
            };
            assert_eq!(judge(&facts), wanted, "{id}: {facts:?}");
        }
    }

    /// The token linked to Tiddy's own comes back only at identification
    /// level without the TCB privilege, and cannot become a primary token.
    /// This is why the linked token is not used.
    #[test]
    fn the_linked_token_cannot_be_used_to_start_a_program() {
        use windows::Win32::Security::{
            DuplicateTokenEx, SecurityIdentification, SecurityImpersonation, TOKEN_ASSIGN_PRIMARY,
            TOKEN_DUPLICATE, TOKEN_LINKED_TOKEN, TOKEN_QUERY, TokenImpersonationLevel,
            TokenLinkedToken, TokenPrimary,
        };
        let own = own_token().unwrap();
        let Some(buffer) = token_information(own.0, TokenLinkedToken) else {
            return; // An account without a split token has no linked token.
        };
        // SAFETY: the buffer holds a TOKEN_LINKED_TOKEN whose handle is now
        // owned here.
        let linked = Owned(unsafe { (*buffer.as_ptr().cast::<TOKEN_LINKED_TOKEN>()).LinkedToken });
        let level = token_number(linked.0, TokenImpersonationLevel).unwrap();
        assert_eq!(level, SecurityIdentification.0 as u32);
        let mut primary = HANDLE::default();
        // SAFETY: the handle written, if any, is closed by `Owned`.
        let copied = unsafe {
            DuplicateTokenEx(
                linked.0,
                TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_ASSIGN_PRIMARY,
                None,
                SecurityImpersonation,
                TokenPrimary,
                &mut primary,
            )
        };
        let _primary = Owned(primary);
        assert!(copied.is_err());
    }

    /// Starts `cmd.exe /c exit 3` with the shell's token, as the elevated
    /// route starts the opener, and checks the started process before it
    /// runs. Without administrator rights Windows refuses the start for
    /// want of the impersonation right, which is checked instead.
    #[test]
    fn a_program_starts_with_the_shells_token_only_when_elevated() {
        if shell_processes().is_empty() {
            return;
        }
        // A shell that runs as administrator, as on a build server, is
        // refused, so nothing is started with its token.
        let own = own_token().unwrap();
        let elevated = |id: u32| {
            let token = primary_token_of(id).unwrap();
            facts(token.0, own.0).unwrap().elevated
        };
        if shell_processes().into_iter().all(elevated) {
            let refused = checked_shell_token().err().unwrap();
            assert!(refused.contains("administrator rights"), "{refused}");
            return;
        }
        let token = checked_shell_token().unwrap();
        let system = std::env::var_os("SystemRoot").unwrap();
        let cmd = Path::new(&system).join(r"System32\cmd.exe");
        let line = command_line(&cmd.to_string_lossy(), &["/c", "exit", "3"]).unwrap();
        let started = start_with_token(token.0, &cmd, &line);
        if crate::trimmer::windows::is_elevated() {
            let started = started.unwrap();
            check_and_resume(&started).unwrap();
            assert_eq!(
                exit_code(started.process.0, Duration::from_secs(10)),
                Some(3)
            );
        } else {
            // ERROR_PRIVILEGE_NOT_HELD
            let error = started.err().unwrap();
            assert!(error.contains("0x80070522"), "{error}");
        }
    }
}
