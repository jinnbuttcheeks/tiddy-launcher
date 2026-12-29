//! Starting games and apps.

use std::path::{Path, PathBuf};

use crate::model::{Game, LaunchSpec};

/// What has to happen to start something.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchCommand {
    /// Hand a link to Windows without administrator rights, whatever Tiddy
    /// has. A `steam://` link is the exception while Tiddy keeps Steam
    /// running as administrator and Steam has yet to start.
    OpenAsUser(String),
    /// Open a shortcut or an app with the rights Tiddy has, so a game that
    /// needs administrator rights gets them when Tiddy runs with them.
    OpenUrl(String),
    /// Have Steam start a non-Steam game. If the game needs administrator
    /// rights and Tiddy has them, Steam is made to have them too, since
    /// Steam cannot pass a controller to a game with more rights than it.
    SteamShortcut { url: String, exe: PathBuf },
    /// Start a program.
    Spawn {
        exe: PathBuf,
        args: Vec<String>,
        cwd: PathBuf,
    },
}

/// Turns a launch description into a concrete command.
pub fn command_for(spec: &LaunchSpec) -> LaunchCommand {
    match spec {
        LaunchSpec::SteamApp { appid } => {
            LaunchCommand::OpenAsUser(format!("steam://rungameid/{appid}"))
        }
        LaunchSpec::SteamShortcut { appid, exe } => LaunchCommand::SteamShortcut {
            url: format!(
                "steam://rungameid/{}",
                crate::steam::shortcut_game_id(*appid)
            ),
            exe: exe.clone(),
        },
        LaunchSpec::Open { target } => {
            LaunchCommand::OpenUrl(target.to_string_lossy().into_owned())
        }
        LaunchSpec::Exe { path, args, cwd } => LaunchCommand::Spawn {
            exe: path.clone(),
            args: args.clone(),
            cwd: cwd
                .clone()
                .or_else(|| path.parent().map(Path::to_path_buf))
                .unwrap_or_default(),
        },
    }
}

/// Checks that `game` can be started, returning a message for the owner if not.
pub fn check(game: &Game) -> Result<(), String> {
    match &game.launch {
        LaunchSpec::Exe { path, .. } if !path.is_file() => {
            Err(format!("{} was not found at {}", game.name, path.display()))
        }
        _ => Ok(()),
    }
}

/// Opens Windows' own Task Manager.
pub fn open_task_manager() -> Result<(), String> {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_owned());
    open(Path::new(&root).join(r"System32\Taskmgr.exe").as_os_str())
}

/// Opens a URL, a shortcut or a document the way double-clicking it would,
/// with the rights Tiddy itself has.
pub fn open(target: &std::ffi::OsStr) -> Result<(), String> {
    shell_execute(target, None, false)
}

/// Asks Windows to open `target`. With `as_admin` Windows asks the owner
/// for administrator rights first.
fn shell_execute(
    target: &std::ffi::OsStr,
    arguments: Option<&str>,
    as_admin: bool,
) -> Result<(), String> {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::{HSTRING, PCWSTR, w};

    let arguments = arguments.map(HSTRING::from);
    // SAFETY: every string is valid, null-terminated and outlives the call.
    let result = unsafe {
        ShellExecuteW(
            None,
            if as_admin { w!("runas") } else { w!("open") },
            &HSTRING::from(target),
            arguments
                .as_ref()
                .map_or(PCWSTR::null(), |text| PCWSTR(text.as_ptr())),
            None,
            SW_SHOWNORMAL,
        )
    };
    // ShellExecute reports success as a value above 32.
    if result.0 as usize > 32 {
        Ok(())
    } else {
        Err(format!(
            "Windows could not open {}",
            target.to_string_lossy()
        ))
    }
}

/// Opens `target` without administrator rights even when Tiddy has them.
/// Ordinary apps should not inherit Tiddy's rights. When Tiddy has no such
/// rights this is the same as [`open`]; otherwise see [`as_user`].
pub fn open_as_user(target: &std::ffi::OsStr) -> Result<(), String> {
    if !crate::trimmer::windows::is_elevated() {
        return open(target);
    }
    as_user(target, None, None).map_err(|reason| {
        format!(
            "{} could not be opened without administrator rights: {reason}.",
            target.to_string_lossy()
        )
    })
}

/// Has Explorer's desktop open `target`, so it starts with Explorer's
/// ordinary rights. `None` if Explorer's desktop is not there or the
/// opening fails.
pub fn through_desktop(target: &std::ffi::OsStr) -> Option<()> {
    let shell = desktop_shell()?;
    shell_execute_in(&shell, target, None, None)
}

/// Starts `program` with `arguments` in `folder` without administrator
/// rights, whatever rights Tiddy has.
fn start_as_user(program: &Path, arguments: &[String], folder: &Path) -> Result<(), String> {
    let arguments = command_line(arguments);
    as_user(
        program.as_os_str(),
        (!arguments.is_empty()).then_some(arguments.as_str()),
        Some(folder),
    )
    .map_err(|reason| format!("{} could not be started: {reason}.", program.display()))
}

/// Opens `target` with `parameters` in `folder` with the owner's ordinary
/// rights: through Explorer's desktop when it is there, otherwise through
/// a copy of Tiddy without administrator rights (see [`crate::as_user`]).
/// Never with Tiddy's own rights: what Tiddy is asked to open comes from
/// files any program can change.
fn as_user(
    target: &std::ffi::OsStr,
    parameters: Option<&str>,
    folder: Option<&Path>,
) -> Result<(), String> {
    use crate::as_user::Route;
    let desktop = desktop_shell();
    let elevated = crate::trimmer::windows::is_elevated();
    match (crate::as_user::route(desktop.is_some(), elevated), desktop) {
        (Route::Desktop, Some(shell)) => shell_execute_in(&shell, target, parameters, folder)
            .ok_or_else(|| "the Windows desktop could not open it".to_owned()),
        (Route::OpenerWithShellToken, _) => {
            crate::as_user::open(target, parameters, folder, true)
        }
        (_, _) => crate::as_user::open(target, parameters, folder, false),
    }
}

/// Opens `target` by the route [`open_as_user`] takes with administrator
/// rights, whatever rights Tiddy has, for checking by hand.
pub fn open_as_user_anyway(target: &std::ffi::OsStr) -> Result<(), String> {
    as_user(target, None, None)
}

/// Whether Explorer's desktop is there to open things, for checking by hand.
pub fn desktop_available() -> bool {
    desktop_shell().is_some()
}

/// Starts `program` with `arguments` in `folder` through the desktop, or
/// through a copy of Tiddy when there is no Explorer desktop, with the
/// owner's ordinary rights whatever rights Tiddy has, never directly.
/// The caller must make sure no argument holds a space or a quote.
pub fn start_program_as_user(
    program: &Path,
    arguments: &[String],
    folder: &Path,
) -> Result<(), String> {
    start_as_user(program, arguments, folder)
}

/// Arguments as one command line, which a program splits into the same ones.
pub fn command_line(arguments: &[String]) -> String {
    arguments
        .iter()
        .map(|argument| {
            // One the owner put in quotes already is left as it is.
            let inside = argument.strip_prefix('"').and_then(|rest| rest.strip_suffix('"'));
            if inside.is_some_and(|inside| !inside.contains('"') && !inside.ends_with('\\')) {
                argument.clone()
            } else {
                crate::as_user::quote(argument)
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Explorer's desktop automation object, through which Explorer opens
/// things with its own ordinary rights. `None` when Explorer's desktop is
/// not there, as when another shell has replaced Explorer.
fn desktop_shell() -> Option<windows::Win32::UI::Shell::IShellDispatch2> {
    use windows::Win32::System::Com::{
        CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        IDispatch, IServiceProvider,
    };
    use windows::Win32::System::Variant::VARIANT;
    use windows::Win32::UI::Shell::{
        IShellBrowser, IShellFolderViewDual, IShellWindows, SID_STopLevelBrowser,
        SVGIO_BACKGROUND, SWC_DESKTOP, SWFO_NEEDDISPATCH, ShellWindows,
    };
    use windows::core::Interface;

    // SAFETY: COM is initialised on this thread before use, and every
    // interface comes from the shell's documented calls.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let windows: IShellWindows =
            CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER).ok()?;
        let mut handle = 0_i32;
        let empty = VARIANT::default();
        let desktop = windows
            .FindWindowSW(&empty, &empty, SWC_DESKTOP, &mut handle, SWFO_NEEDDISPATCH)
            .ok()?;
        let provider: IServiceProvider = desktop.cast().ok()?;
        let browser: IShellBrowser = provider.QueryService(&SID_STopLevelBrowser).ok()?;
        let view = browser.QueryActiveShellView().ok()?;
        let background: IDispatch = view.GetItemObject(SVGIO_BACKGROUND).ok()?;
        let folder_view: IShellFolderViewDual = background.cast().ok()?;
        folder_view.Application().ok()?.cast().ok()
    }
}

/// Has Explorer's desktop start `target` with `arguments` in `folder`.
fn shell_execute_in(
    shell: &windows::Win32::UI::Shell::IShellDispatch2,
    target: &std::ffi::OsStr,
    arguments: Option<&str>,
    folder: Option<&Path>,
) -> Option<()> {
    use windows::Win32::System::Variant::VARIANT;
    use windows::core::BSTR;

    // SAFETY: the object came from the shell's documented calls on this
    // thread, and every argument is an owned value that outlives the call.
    unsafe {
        shell
            .ShellExecute(
                &BSTR::from(target.to_string_lossy().as_ref()),
                &arguments.map(VARIANT::from).unwrap_or_default(),
                &folder
                    .map(|folder| VARIANT::from(folder.to_string_lossy().as_ref()))
                    .unwrap_or_default(),
                &VARIANT::from("open"),
                &VARIANT::from(1_i32),
            )
            .ok()
    }
}

/// Windows' error for a program that will only start with administrator
/// rights (`ERROR_ELEVATION_REQUIRED`).
const NEEDS_ADMIN: i32 = 740;

/// Runs a launch command. Returns the child process when one was started
/// directly, so the caller can notice when it exits.
pub fn start(command: &LaunchCommand) -> Result<Option<std::process::Child>, String> {
    match command {
        LaunchCommand::OpenAsUser(url) if url.starts_with("steam://") => {
            open_steam_link(url).map(|()| None)
        }
        LaunchCommand::OpenAsUser(url) => open_as_user(url.as_ref()).map(|()| None),
        // A program the owner chose to always start as administrator: the
        // shortcut is followed to its program, which is started with the
        // rights directly, or through Windows' own prompt without them.
        LaunchCommand::OpenUrl(url) => match always_admin(Path::new(url)) {
            Some(program) => crate::admin::start(&program),
            // With administrator rights, a shortcut is never simply opened:
            // it sits where any program can rewrite it. Its program gets
            // Tiddy's rights only if the owner allowed it, as above.
            None if crate::trimmer::windows::is_elevated() => {
                open_as_user(url.as_ref()).map(|()| None)
            }
            None => open(url.as_ref()).map(|()| None),
        },
        LaunchCommand::SteamShortcut { url, exe } => {
            if steam_is_kept_admin() && crate::steam::needs_admin(exe) {
                open_through_admin_steam(url).map(|()| None)
            } else {
                open_steam_link(url).map(|()| None)
            }
        }
        LaunchCommand::Spawn { exe, args, cwd } if may_have_admin(exe) => {
            crate::admin::start(&crate::admin::Program {
                exe: exe.clone(),
                args: args.clone(),
                folder: cwd.clone(),
            })
        }
        LaunchCommand::Spawn { exe, args, cwd } if crate::trimmer::windows::is_elevated() => {
            start_as_user(exe, args, cwd).map(|()| None)
        }
        LaunchCommand::Spawn { exe, args, cwd } => {
            match std::process::Command::new(exe)
                .args(args)
                .current_dir(cwd)
                .spawn()
            {
                Ok(child) => Ok(Some(child)),
                // The game needs administrator rights and Tiddy has none:
                // let Windows ask the owner for them.
                Err(error) if error.raw_os_error() == Some(NEEDS_ADMIN) => {
                    let arguments = (!args.is_empty()).then(|| {
                        let quoted: Vec<String> =
                            args.iter().map(|arg| crate::as_user::quote(arg)).collect();
                        quoted.join(" ")
                    });
                    shell_execute(exe.as_os_str(), arguments.as_deref(), true).map(|()| None)
                }
                Err(error) => Err(format!("{} could not start: {error}", exe.display())),
            }
        }
    }
}

/// The program a launch target stands for: the target of a shortcut, or a
/// program itself. `None` for anything else, such as a Store app's id.
fn program_behind(target: &Path) -> Option<PathBuf> {
    let kind = target.extension()?.to_string_lossy().to_lowercase();
    match kind.as_str() {
        "exe" => Some(target.to_path_buf()),
        "lnk" => {
            use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
            // SAFETY: initialising COM on this thread has no preconditions,
            // and doing it twice is allowed.
            unsafe {
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            }
            crate::desktop::view::shortcut_target(target)
        }
        _ => None,
    }
}

/// The file listing the programs the owner allowed to start with
/// administrator rights. It is beside the administrator copy of Tiddy,
/// under Program Files, so only a program that already has those rights
/// can add to it.
fn allowed_file() -> Option<PathBuf> {
    crate::autostart::admin_install_path()?
        .parent()
        .map(|folder| folder.join("allowed.json"))
}

fn allowed_name(exe: &Path) -> String {
    exe.to_string_lossy().replace('/', "\\").to_lowercase()
}

/// The programs the owner allowed to start with administrator rights.
pub fn allowed_list() -> Vec<String> {
    allowed_file().map(|file| listed_at(&file)).unwrap_or_default()
}

/// The programs listed in `file`; none if it is missing or unreadable.
pub fn listed_at(file: &Path) -> Vec<String> {
    match (file.parent(), file.file_name().and_then(|name| name.to_str())) {
        (Some(folder), Some(name)) => crate::store::load(folder, name),
        _ => Vec::new(),
    }
}

/// Whether `exe` is in `list`, whatever the case or slashes of its path.
pub fn is_listed(list: &[String], exe: &Path) -> bool {
    list.contains(&allowed_name(exe))
}

/// Whether `exe` starts with administrator rights: the owner allowed it,
/// either when it asked for them or by choosing to always run it that
/// way. Only a program that already has those rights can add to the list.
fn may_have_admin(exe: &Path) -> bool {
    is_listed(&allowed_list(), exe)
}

/// Whether `exe` is on the list of programs that start with administrator
/// rights.
pub fn is_always_admin(exe: &Path) -> bool {
    may_have_admin(exe)
}

/// The program behind `target`, if the owner allowed it to start with
/// administrator rights. The list is read first, so nothing is followed
/// while it is empty.
///
/// While Tiddy has those rights the program starts with no prompt from
/// Windows, every time, so a shortcut's arguments and working folder are
/// not used then: any program can rewrite a shortcut, and the list names
/// only the program. It starts on its own, in its own folder.
fn always_admin(target: &Path) -> Option<crate::admin::Program> {
    let list = allowed_list();
    if list.is_empty() {
        return None;
    }
    let mut program = crate::admin::plan_path(target)
        .ok()
        .filter(|program| is_listed(&list, &program.exe))?;
    if crate::trimmer::windows::is_elevated() && program.exe != target {
        program.args.clear();
        program.folder = program.exe.parent().map(Path::to_path_buf).unwrap_or_default();
    }
    Some(program)
}

/// The program `game` would start with administrator rights, if the owner
/// has not allowed that yet. Only asked while Tiddy has those rights;
/// without them Windows itself asks.
pub fn needs_approval(game: &Game) -> Option<PathBuf> {
    if !crate::trimmer::windows::is_elevated() {
        return None;
    }
    let exe = match &game.launch {
        LaunchSpec::Exe { path, .. } => path.clone(),
        LaunchSpec::Open { target } => program_behind(target)?,
        LaunchSpec::SteamApp { .. } | LaunchSpec::SteamShortcut { .. } => return None,
    };
    // The list first: finding out what a program needs means reading it.
    (!is_listed(&allowed_list(), &exe) && crate::steam::needs_admin(&exe)).then_some(exe)
}

/// Records that the owner allows `exe` to start with administrator rights.
pub fn allow(exe: &Path) -> Result<(), String> {
    allow_at(&allowed_file().ok_or("Program Files could not be found.")?, exe)
}

/// Takes `exe` off the list of programs allowed to start with
/// administrator rights.
pub fn disallow(exe: &Path) -> Result<(), String> {
    disallow_at(&allowed_file().ok_or("Program Files could not be found.")?, exe)
}

/// Adds `exe` to the list in `file`.
pub fn allow_at(file: &Path, exe: &Path) -> Result<(), String> {
    let mut list = listed_at(file);
    if !is_listed(&list, exe) {
        list.push(allowed_name(exe));
    }
    write_list(file, &list)
}

/// Takes `exe` off the list in `file`. A list that does not hold it is
/// left alone.
pub fn disallow_at(file: &Path, exe: &Path) -> Result<(), String> {
    let mut list = listed_at(file);
    let name = allowed_name(exe);
    if !list.contains(&name) {
        return Ok(());
    }
    list.retain(|listed| *listed != name);
    write_list(file, &list)
}

fn write_list(file: &Path, list: &[String]) -> Result<(), String> {
    let name = file.file_name().and_then(|name| name.to_str());
    let (Some(folder), Some(name)) = (file.parent(), name) else {
        return Err("The list has no place of its own".to_owned());
    };
    crate::store::save(folder, name, &list).map_err(|error| error.to_string())
}

/// Steam's program, if it is installed under Program Files, where only
/// administrators can change it. Steam's folder is read from a part of
/// the registry any program can write, so a Steam anywhere else is never
/// started with administrator rights.
fn trusted_steam() -> Option<PathBuf> {
    let program = crate::steam::steam_root()?.join("steam.exe");
    let protected: Vec<PathBuf> = ["ProgramFiles", "ProgramFiles(x86)"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .collect();
    really_inside(&program, &protected)
}

/// `program` as Windows finds it in the end, if that is inside one of
/// `folders`: a path can lead out of the folder it begins with, by its own
/// words or through a link.
fn really_inside(program: &Path, folders: &[PathBuf]) -> Option<PathBuf> {
    let real = std::fs::canonicalize(program).ok().filter(|real| real.is_file())?;
    let inside = folders
        .iter()
        .filter_map(|folder| std::fs::canonicalize(folder).ok())
        .any(|folder| real.starts_with(&folder));
    // Without the `\\?\` that some programs do not take.
    let plain = real.to_string_lossy();
    let plain = plain.strip_prefix(r"\\?\").unwrap_or(&plain);
    inside.then(|| PathBuf::from(plain))
}

/// Hands a `steam://` link to Steam with Tiddy's own rights, by starting
/// Steam's program with it. The link is not opened the usual way, since
/// what a link opens with can be changed by any program.
fn steam_with_rights(url: &str) -> Result<(), String> {
    let program = trusted_steam().ok_or("Steam is not installed under Program Files.")?;
    std::process::Command::new(program)
        .arg(url)
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("Steam could not be started: {error}"))
}

/// Stops keeping Steam running as administrator. Steam keeps the rights
/// it has until it is next restarted.
pub fn stop_keeping_steam_admin() {
    STEAM_AS_ADMIN.store(false, std::sync::atomic::Ordering::Relaxed);
}

/// True while Tiddy has administrator rights and keeps Steam running with
/// them.
fn steam_is_kept_admin() -> bool {
    STEAM_AS_ADMIN.load(std::sync::atomic::Ordering::Relaxed)
        && crate::trimmer::windows::is_elevated()
}

/// Whether the process with this id has administrator rights. `None` if
/// it cannot be asked.
fn process_is_elevated(id: u32) -> Option<bool> {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{
        GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
    };
    use windows::Win32::System::Threading::{
        OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    // SAFETY: both handles are opened, used and closed here; the buffer
    // passed to GetTokenInformation is a local of exactly the size given.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id).ok()?;
        let mut token = HANDLE::default();
        let opened = OpenProcessToken(process, TOKEN_QUERY, &mut token).is_ok();
        let _ = CloseHandle(process);
        if !opened {
            return None;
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
        read.then_some(elevation.TokenIsElevated != 0)
    }
}

/// The id of the running Steam, if it is running.
fn steam_process() -> Option<u32> {
    crate::trimmer::windows::process_list()?
        .into_iter()
        .find(|process| process.name.eq_ignore_ascii_case("steam.exe"))
        .map(|process| process.id)
}

/// How long Steam is given to close before the game is started anyway.
const STEAM_CLOSE_WAIT: std::time::Duration = std::time::Duration::from_secs(40);

/// Opens a Steam link so that Steam has administrator rights when it acts
/// on it. Called only when Tiddy has those rights itself.
///
/// If Steam is not running, opening the link with Tiddy's rights starts it
/// with them. If Steam is running without them, it is closed first and the
/// link opened after, on another thread, because closing takes a while.
/// Steam is left alone while it is running a game.
fn open_through_admin_steam(url: &str) -> Result<(), String> {
    let Some(steam) = steam_process() else {
        return steam_with_rights(url);
    };
    if process_is_elevated(steam).unwrap_or(true) {
        return steam_with_rights(url);
    }
    if crate::steam::game_is_running() {
        return Err(
            "Steam is running a game and has to restart as administrator for this one. Close that game first."
                .to_owned(),
        );
    }
    let program = trusted_steam()
        .ok_or("Steam is not installed under Program Files, so it is not restarted as administrator.")?;
    let url = url.to_owned();
    std::thread::spawn(move || {
        close_steam(&program);
        let _ = steam_with_rights(&url);
    });
    Ok(())
}

/// Asks Steam to close and waits until it has, or the wait runs out.
fn close_steam(program: &Path) {
    let _ = std::process::Command::new(program).arg("-shutdown").spawn();
    let started = std::time::Instant::now();
    while steam_process().is_some() && started.elapsed() < STEAM_CLOSE_WAIT {
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    std::thread::sleep(std::time::Duration::from_millis(1000));
}

/// Set once Tiddy has taken on keeping Steam running as administrator.
static STEAM_AS_ADMIN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Opens a `steam://` link. Steam that is not running yet is started with
/// administrator rights when Tiddy keeps it that way; otherwise the link
/// goes out without Tiddy's rights.
fn open_steam_link(url: &str) -> Result<(), String> {
    if steam_is_kept_admin() && steam_process().is_none() && trusted_steam().is_some() {
        return steam_with_rights(url);
    }
    open_as_user(url.as_ref())
}

/// What to do so that Steam runs as administrator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SteamFix {
    Leave,
    Start,
    Restart,
}

/// Decides what to do about Steam. `running` is `None` when Steam is not
/// running, else whether it has administrator rights. Steam is started
/// only on the first look and only if it starts at sign-in anyway, and is
/// never restarted under a running game.
fn steam_fix(
    running: Option<bool>,
    game_running: bool,
    first_look: bool,
    starts_at_sign_in: bool,
) -> SteamFix {
    match running {
        Some(true) => SteamFix::Leave,
        Some(false) if game_running => SteamFix::Leave,
        Some(false) => SteamFix::Restart,
        None if first_look && starts_at_sign_in => SteamFix::Start,
        None => SteamFix::Leave,
    }
}

/// When Tiddy looks at Steam after starting, in seconds. Steam's own
/// sign-in entry can start it shortly after Tiddy, so Tiddy looks again.
const STEAM_LOOKS: [u64; 4] = [0, 20, 20, 30];

/// Keeps Steam running as administrator, on a background thread: starts
/// it that way if it starts at sign-in, and restarts it if it came up
/// without those rights. Does nothing unless Tiddy has the rights itself.
pub fn keep_steam_admin() {
    if !crate::trimmer::windows::is_elevated() {
        return;
    }
    let Some(program) = trusted_steam() else {
        return;
    };
    STEAM_AS_ADMIN.store(true, std::sync::atomic::Ordering::Relaxed);
    crate::quiet::spawn("tiddy-steam-admin", move || {
        // The looks at Steam are not urgent and must not compete with a
        // game that is already running.
        crate::quiet::background_work();
        let start = |program: &Path| {
            let _ = std::process::Command::new(program).arg("-silent").spawn();
        };
        for (look, wait) in STEAM_LOOKS.into_iter().enumerate() {
            std::thread::sleep(std::time::Duration::from_secs(wait));
            let running = steam_process().map(|id| process_is_elevated(id).unwrap_or(true));
            match steam_fix(
                running,
                crate::steam::game_is_running(),
                look == 0,
                crate::steam::starts_at_sign_in(),
            ) {
                SteamFix::Leave => {}
                SteamFix::Start => start(&program),
                SteamFix::Restart => {
                    close_steam(&program);
                    start(&program);
                }
            }
        }
    });
}

/// Starts a game and records that it was played.
pub fn game(game: &Game, data_dir: &Path) -> Result<Option<std::process::Child>, String> {
    check(game)?;
    let child = start(&command_for(&game.launch))?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    crate::usage::record_game(data_dir, &game.id, now);
    Ok(child)
}

/// Opens an app and counts the opening. An app the owner chose to always
/// run as administrator starts that way; any other app opens without
/// Tiddy's rights.
pub fn app(app: &crate::model::App, data_dir: &Path) -> Result<(), String> {
    match always_admin(&app.shortcut) {
        Some(program) => crate::admin::start(&program).map(|_| ())?,
        None => open_as_user(app.shortcut.as_os_str())?,
    }
    crate::usage::record_app(data_dir, &app.id);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Source;

    fn exe_game(name: &str, path: &Path) -> Game {
        Game {
            id: "manual:1".into(),
            source: Source::Manual,
            name: name.into(),
            cover: None,
            hero: None,
            logo: None,
            launch: LaunchSpec::Exe {
                path: path.to_path_buf(),
                args: vec![],
                cwd: None,
            },
            last_played: None,
            install_dir: None,
            process_name: None,
            missing: !path.exists(),
        }
    }

    #[test]
    fn steam_is_fixed_only_when_it_lacks_rights_and_no_game_runs() {
        assert_eq!(steam_fix(Some(true), false, true, true), SteamFix::Leave);
        assert_eq!(steam_fix(Some(false), false, false, false), SteamFix::Restart);
        assert_eq!(steam_fix(Some(false), true, true, true), SteamFix::Leave);
        assert_eq!(steam_fix(None, false, true, true), SteamFix::Start);
        assert_eq!(steam_fix(None, false, true, false), SteamFix::Leave);
        assert_eq!(steam_fix(None, false, false, true), SteamFix::Leave);
    }

    #[test]
    fn allowed_programs_are_matched_whatever_the_case_or_slashes() {
        let list = vec![allowed_name(Path::new(r"D:\Games\Mine\Game.exe"))];
        assert!(is_listed(&list, Path::new("d:/games/mine/game.EXE")));
        assert!(!is_listed(&list, Path::new(r"D:\Games\Other\Game.exe")));
    }

    #[test]
    fn programs_are_added_to_and_taken_off_the_list() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("Tiddy").join("allowed.json");
        let game = Path::new(r"D:\Games\Mine\Game.exe");
        let tool = Path::new(r"C:\Tools\tool.exe");
        // No file yet: nothing is listed, and taking off changes nothing.
        assert!(listed_at(&file).is_empty());
        disallow_at(&file, game).unwrap();
        assert!(!file.exists());

        allow_at(&file, game).unwrap();
        allow_at(&file, tool).unwrap();
        // Adding again does not list it twice, whatever the case.
        allow_at(&file, Path::new("d:/games/mine/GAME.exe")).unwrap();
        let list = listed_at(&file);
        assert_eq!(list.len(), 2);
        assert!(is_listed(&list, game) && is_listed(&list, tool));

        disallow_at(&file, Path::new("D:/GAMES/Mine/game.exe")).unwrap();
        let list = listed_at(&file);
        assert!(!is_listed(&list, game));
        assert!(is_listed(&list, tool));
        disallow_at(&file, tool).unwrap();
        assert!(listed_at(&file).is_empty());

        // A damaged list reads as empty rather than failing.
        std::fs::write(&file, "not json").unwrap();
        assert!(listed_at(&file).is_empty());
    }

    #[test]
    fn arguments_with_spaces_are_quoted_on_the_command_line() {
        let arguments = ["-w".to_owned(), "My Save".to_owned(), "\"kept\"".to_owned()];
        assert_eq!(command_line(&arguments), "-w \"My Save\" \"kept\"");
        assert_eq!(command_line(&[]), "");
        let odd = ["", "a\tb", r"C:\My Saves\", r#"say "hi""#].map(str::to_owned);
        let line = format!("x.exe {}", command_line(&odd));
        assert_eq!(crate::admin::split_arguments(&line)[1..], odd);
    }

    #[test]
    fn a_path_that_leads_out_of_a_folder_is_not_inside_it() {
        let dir = tempfile::tempdir().unwrap();
        let (safe, other) = (dir.path().join("safe"), dir.path().join("other"));
        for folder in [&safe, &other, &dir.path().join("safe2")] {
            std::fs::create_dir(folder).unwrap();
            std::fs::write(folder.join("steam.exe"), "").unwrap();
        }
        let safe = [safe];
        assert!(really_inside(&safe[0].join("steam.exe"), &safe).is_some());
        assert_eq!(really_inside(&safe[0].join(r"..\other\steam.exe"), &safe), None);
        assert_eq!(really_inside(&dir.path().join(r"safe2\steam.exe"), &safe), None);
        assert_eq!(really_inside(&safe[0].join("gone.exe"), &safe), None);
    }

    #[test]
    fn steam_app_becomes_rungameid_url() {
        assert_eq!(
            command_for(&LaunchSpec::SteamApp { appid: 570 }),
            LaunchCommand::OpenAsUser("steam://rungameid/570".into())
        );
    }

    #[test]
    fn exe_uses_parent_folder_as_cwd_when_none() {
        let spec = LaunchSpec::Exe {
            path: PathBuf::from(r"C:\Games\Foo\foo.exe"),
            args: vec![],
            cwd: None,
        };
        assert_eq!(
            command_for(&spec),
            LaunchCommand::Spawn {
                exe: PathBuf::from(r"C:\Games\Foo\foo.exe"),
                args: vec![],
                cwd: PathBuf::from(r"C:\Games\Foo"),
            }
        );
    }

    #[test]
    fn exe_keeps_given_cwd_and_args() {
        let spec = LaunchSpec::Exe {
            path: PathBuf::from(r"C:\Games\Foo\foo.exe"),
            args: vec!["-windowed".into()],
            cwd: Some(PathBuf::from(r"D:\Saves")),
        };
        assert_eq!(
            command_for(&spec),
            LaunchCommand::Spawn {
                exe: PathBuf::from(r"C:\Games\Foo\foo.exe"),
                args: vec!["-windowed".into()],
                cwd: PathBuf::from(r"D:\Saves"),
            }
        );
    }

    #[test]
    fn launch_game_with_missing_exe_returns_error_text() {
        let dir = tempfile::tempdir().unwrap();
        let game = exe_game("Lost Game", &dir.path().join("gone.exe"));
        let error = check(&game).unwrap_err();
        assert!(error.contains("Lost Game"), "{error}");
        assert!(error.contains("not found"), "{error}");
    }

    #[test]
    fn check_passes_for_steam_and_existing_programs() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("here.exe");
        std::fs::write(&exe, "x").unwrap();
        assert!(check(&exe_game("Here", &exe)).is_ok());
        let mut steam = exe_game("Dota 2", &exe);
        steam.launch = LaunchSpec::SteamApp { appid: 570 };
        steam.missing = false;
        assert!(check(&steam).is_ok());
    }
}
