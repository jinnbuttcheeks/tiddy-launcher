//! Starting a game or an app with administrator rights on purpose.
//!
//! The owner can start the focused item as administrator once, or have it
//! always start that way. Either needs two presses of the same key on the
//! same item within a few seconds. What is started is always a program
//! file, found by its full path, with its arguments as a list: never a
//! search of the `PATH`, never a command interpreter.
//!
//! When Tiddy has administrator rights it starts the program itself, with
//! no word from Windows, so only real input from the owner may confirm it:
//! a press from the `--control` test hook is refused unless the copy of
//! Tiddy taking it has no administrator rights (see [`Confirm::press`]).
//! Without those rights Tiddy asks Windows to start the program with the
//! `runas` verb, and Windows asks the owner as it always does.

use std::path::{Path, PathBuf};

use crate::model::{App, Game, LaunchSpec};

/// Where a press came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputSource {
    /// A key on the keyboard.
    Keyboard,
    /// A button on a controller.
    Pad,
    /// A click.
    Pointer,
    /// The `--control` test hook, which reads its input from a file.
    Hook,
}

/// Whether a press from `source` may start something with administrator
/// rights, or record that something always starts with them. A copy of
/// Tiddy with administrator rights starts programs with no prompt from
/// Windows, so it takes such a press only from the owner's own keyboard,
/// controller or pointer. A test copy without those rights may take it
/// from the test hook too, since Windows then asks the owner itself.
pub fn may_confirm(source: InputSource, elevated: bool) -> bool {
    source != InputSource::Hook || !elevated
}

/// How long the first press waits for the second, in seconds.
pub const CONFIRM_SECONDS: f64 = 5.0;

/// What two presses are asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Intent {
    /// Start the item with administrator rights this once.
    RunOnce,
    /// Start the item with administrator rights from now on.
    Always,
}

/// The first of two presses, waiting for the second.
#[derive(Debug, Clone, PartialEq)]
struct Armed {
    item: String,
    intent: Intent,
    program: PathBuf,
    at: f64,
}

/// What a press did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    /// The first press: the owner is asked to press again.
    Armed,
    /// The second press, on the same item, in time: go ahead.
    Confirmed,
    /// A second press that did not come from the owner. Nothing happens,
    /// and the next press starts over.
    Refused,
}

/// The two-press confirmation. Nothing is remembered past one launch: the
/// confirmation lapses after [`CONFIRM_SECONDS`], when the focus moves to
/// another item, and once it has been used.
#[derive(Debug, Clone, Default)]
pub struct Confirm {
    armed: Option<Armed>,
}

impl Confirm {
    /// Takes a press asking for `intent` on `item`, which would start
    /// `program`. `item` names the focused item and the screen it is on.
    /// The second press must be for the same item, intent and program, come
    /// within [`CONFIRM_SECONDS`] of the first, and come from a source that
    /// [`may_confirm`] allows; `elevated` is whether this copy of Tiddy has
    /// administrator rights.
    pub fn press(
        &mut self,
        item: &str,
        intent: Intent,
        program: &Path,
        now: f64,
        source: InputSource,
        elevated: bool,
    ) -> Press {
        let second = self.armed.take().is_some_and(|armed| {
            armed.item == item
                && armed.intent == intent
                && armed.program == program
                && now >= armed.at
                && now - armed.at <= CONFIRM_SECONDS
        });
        if !second {
            self.armed = Some(Armed {
                item: item.to_owned(),
                intent,
                program: program.to_path_buf(),
                at: now,
            });
            Press::Armed
        } else if may_confirm(source, elevated) {
            Press::Confirmed
        } else {
            Press::Refused
        }
    }

    /// Lets the first press go if the focus is no longer on its item, or
    /// its time is up. Returns true when a waiting press was let go.
    pub fn follow(&mut self, focused: Option<&str>, now: f64) -> bool {
        let lapsed = self.armed.as_ref().is_some_and(|armed| {
            focused != Some(armed.item.as_str()) || now - armed.at > CONFIRM_SECONDS
        });
        if lapsed {
            self.armed = None;
        }
        lapsed
    }

    /// Lets any waiting press go.
    pub fn cancel(&mut self) {
        self.armed = None;
    }

    /// Whether a first press is waiting.
    pub fn is_armed(&self) -> bool {
        self.armed.is_some()
    }
}

/// A program to start with administrator rights.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    /// The program's full path.
    pub exe: PathBuf,
    /// Its arguments, one by one.
    pub args: Vec<String>,
    /// The folder it starts in.
    pub folder: PathBuf,
}

impl Program {
    /// The program's file name, such as `game.exe`, as the owner is shown
    /// it before it starts.
    pub fn name(&self) -> String {
        self.exe.file_name().map_or_else(
            || self.exe.to_string_lossy().into_owned(),
            |name| name.to_string_lossy().into_owned(),
        )
    }

    /// The program's file name followed by its arguments, cut short past
    /// [`SHOWN_LIMIT`] characters, for the line that asks the owner to
    /// confirm. The arguments are shown because they may come from a
    /// shortcut, which any program can rewrite.
    pub fn shown(&self) -> String {
        let mut shown = self.name();
        for argument in &self.args {
            shown.push(' ');
            shown.push_str(&crate::as_user::quote(argument));
        }
        if shown.chars().count() > SHOWN_LIMIT {
            shown = shown.chars().take(SHOWN_LIMIT - 1).collect();
            shown.push('\u{2026}');
        }
        shown
    }
}

/// The most characters of a program and its arguments shown when the
/// owner is asked to confirm.
pub const SHOWN_LIMIT: usize = 60;

/// Why an item cannot be started as administrator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unavailable {
    /// Steam starts it, with Steam's own rights.
    Steam,
    /// A Store app, which Windows starts in its own way.
    Store,
    /// A link, a document or a script rather than a program.
    NotAProgram,
    /// Files, which always opens with the owner's ordinary rights.
    Files,
    /// The program could not be found.
    Missing(PathBuf),
}

impl Unavailable {
    /// One line for the owner, about the item called `name`.
    pub fn reason(&self, name: &str) -> String {
        match self {
            Self::Steam => format!(
                "{name} starts through Steam and gets Steam's rights. Turn on Steam as administrator in Settings for that."
            ),
            Self::Store => {
                format!("{name} is a Store app, which Windows does not start as administrator.")
            }
            Self::NotAProgram => {
                format!("{name} does not open a program, so it cannot run as administrator.")
            }
            Self::Files => "Files always opens with your ordinary rights.".to_owned(),
            Self::Missing(path) => format!("{name}: {} was not found.", path.display()),
        }
    }
}

/// What a shortcut (`.lnk`) holds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Link {
    /// The file it points at. `None` for a shortcut to something that is
    /// not a file, such as a Store app.
    pub path: Option<PathBuf>,
    /// Its arguments, as one command line.
    pub arguments: String,
    /// Its working folder, if it names one.
    pub folder: Option<PathBuf>,
}

/// Works out the program behind a launch description. `read_link` reads a
/// shortcut and `is_file` says whether a file exists; both are passed in
/// so the decision can be tested without touching the disk.
pub fn plan_spec(
    spec: &LaunchSpec,
    read_link: impl Fn(&Path) -> Option<Link>,
    is_file: impl Fn(&Path) -> bool,
) -> Result<Program, Unavailable> {
    match spec {
        LaunchSpec::SteamApp { .. } | LaunchSpec::SteamShortcut { .. } => Err(Unavailable::Steam),
        LaunchSpec::Exe { path, args, cwd } => checked(
            Program {
                exe: path.clone(),
                args: args.clone(),
                folder: cwd.clone().unwrap_or_default(),
            },
            &is_file,
        ),
        LaunchSpec::Open { target } => plan_target(target, read_link, is_file),
    }
}

/// Works out the program behind a target that is opened the way Windows
/// would: a program, a shortcut, a Store app or anything else.
pub fn plan_target(
    target: &Path,
    read_link: impl Fn(&Path) -> Option<Link>,
    is_file: impl Fn(&Path) -> bool,
) -> Result<Program, Unavailable> {
    let text = target.to_string_lossy().to_lowercase();
    if text.starts_with("shell:") {
        return Err(Unavailable::Store);
    }
    if text.starts_with("steam:") {
        return Err(Unavailable::Steam);
    }
    // A package's app id, such as `Microsoft.WindowsNotepad_8we…!App`.
    if text.contains('!') && !text.contains(['\\', '/']) {
        return Err(Unavailable::Store);
    }
    let kind = target
        .extension()
        .map(|kind| kind.to_string_lossy().to_lowercase());
    match kind.as_deref() {
        Some("exe") => checked(
            Program {
                exe: target.to_path_buf(),
                args: Vec::new(),
                folder: PathBuf::new(),
            },
            &is_file,
        ),
        Some("lnk") => {
            if !is_file(target) {
                return Err(Unavailable::Missing(target.to_path_buf()));
            }
            // A shortcut with no file behind it points at a Store app or at
            // a place in Windows rather than a program.
            let link = read_link(target).ok_or(Unavailable::Store)?;
            let exe = link.path.ok_or(Unavailable::Store)?;
            let is_program = exe
                .extension()
                .is_some_and(|kind| kind.eq_ignore_ascii_case("exe"));
            if !is_program {
                return Err(Unavailable::NotAProgram);
            }
            checked(
                Program {
                    exe,
                    args: split_arguments(&link.arguments),
                    folder: link.folder.unwrap_or_default(),
                },
                &is_file,
            )
        }
        _ => Err(Unavailable::NotAProgram),
    }
}

/// Makes sure a program is named by the full path of a file that exists,
/// and gives it a folder to start in: its own unless it names a full one.
fn checked(mut program: Program, is_file: &impl Fn(&Path) -> bool) -> Result<Program, Unavailable> {
    if !program.exe.is_absolute() || !is_file(&program.exe) {
        return Err(Unavailable::Missing(program.exe));
    }
    if !program.folder.is_absolute() {
        program.folder = program
            .exe
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
    }
    Ok(program)
}

/// The program behind a game, read from the disk.
pub fn plan_game(game: &Game) -> Result<Program, Unavailable> {
    plan_spec(&game.launch, read_link, Path::is_file)
}

/// The program behind an app, read from the disk.
pub fn plan_app(app: &App) -> Result<Program, Unavailable> {
    if app.id == crate::content::FILES_ID {
        return Err(Unavailable::Files);
    }
    plan_target(&app.shortcut, read_link, Path::is_file)
}

/// The program behind a launch target, read from the disk.
pub fn plan_path(target: &Path) -> Result<Program, Unavailable> {
    plan_target(target, read_link, Path::is_file)
}

/// Splits a command line of arguments into the arguments, by the rules a
/// Windows program's start-up code reads it with: spaces and tabs separate
/// arguments outside quotes; backslashes count only before a quote, where
/// each pair stands for one backslash and an odd one out makes the quote a
/// plain character; two quotes inside quotes stand for one.
pub fn split_arguments(line: &str) -> Vec<String> {
    let mut arguments = Vec::new();
    let mut current = String::new();
    let mut started = false;
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(character) = chars.next() {
        match character {
            ' ' | '\t' if !quoted => {
                if started {
                    arguments.push(std::mem::take(&mut current));
                    started = false;
                }
            }
            '\\' => {
                let mut backslashes = 1;
                while chars.peek() == Some(&'\\') {
                    chars.next();
                    backslashes += 1;
                }
                if chars.peek() == Some(&'"') {
                    current.extend(std::iter::repeat_n('\\', backslashes / 2));
                    if backslashes % 2 == 1 {
                        chars.next();
                        current.push('"');
                    }
                } else {
                    current.extend(std::iter::repeat_n('\\', backslashes));
                }
                started = true;
            }
            '"' => {
                if quoted && chars.peek() == Some(&'"') {
                    chars.next();
                    current.push('"');
                } else {
                    quoted = !quoted;
                }
                started = true;
            }
            _ => {
                current.push(character);
                started = true;
            }
        }
    }
    if started {
        arguments.push(current);
    }
    arguments
}

/// What is handed to Windows to start a program with the `runas` verb.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunasRequest {
    pub verb: &'static str,
    /// The program's full path.
    pub file: PathBuf,
    /// The arguments as one correctly quoted command line.
    pub parameters: String,
    /// The folder it starts in.
    pub directory: PathBuf,
}

/// The request that has Windows ask the owner for administrator rights and
/// then start `program`.
pub fn runas_request(program: &Program) -> RunasRequest {
    RunasRequest {
        verb: "runas",
        file: program.exe.clone(),
        parameters: program
            .args
            .iter()
            .map(|argument| crate::as_user::quote(argument))
            .collect::<Vec<_>>()
            .join(" "),
        directory: program.folder.clone(),
    }
}

/// Windows' error for a request the owner declined (`ERROR_CANCELLED`).
const DECLINED: u32 = 1223;

/// Messages from requests to Windows that finished after the launch was
/// handed off, for the panel to show.
static NOTICES: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Takes the messages waiting from finished requests.
pub fn take_notices() -> Vec<String> {
    NOTICES
        .lock()
        .map(|mut notices| std::mem::take(&mut *notices))
        .unwrap_or_default()
}

/// Starts `program` with administrator rights. With those rights already,
/// Tiddy starts it itself and returns the child process. Without them it
/// asks Windows, on another thread, to start it with the `runas` verb, so
/// Windows asks the owner; if the owner declines, a notice is left for
/// [`take_notices`].
pub fn start(program: &Program) -> Result<Option<std::process::Child>, String> {
    let program =
        checked(program.clone(), &Path::is_file).map_err(|why| why.reason(&program.name()))?;
    if crate::trimmer::windows::is_elevated() {
        return std::process::Command::new(&program.exe)
            .args(&program.args)
            .current_dir(&program.folder)
            .spawn()
            .map(Some)
            .map_err(|error| format!("{} could not start: {error}", program.name()));
    }
    let request = runas_request(&program);
    let name = program.name();
    crate::quiet::spawn("tiddy-runas", move || {
        let notice = match shell_execute_runas(&request) {
            Ok(()) => return,
            Err(DECLINED) => format!("{name} was not started: administrator rights were declined."),
            Err(code) => format!("Windows could not start {name} as administrator (error {code})."),
        };
        if let Ok(mut notices) = NOTICES.lock() {
            notices.push(notice);
        }
    });
    Ok(None)
}

/// Hands `request` to Windows, which asks the owner for administrator
/// rights before it starts the program. Returns Windows' error code if it
/// did not start it.
fn shell_execute_runas(request: &RunasRequest) -> Result<(), u32> {
    use windows::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx,
    };
    use windows::Win32::UI::Shell::{
        SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW,
    };
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::{HSTRING, PCWSTR};

    let verb = HSTRING::from(request.verb);
    let file = HSTRING::from(request.file.as_os_str());
    let parameters = HSTRING::from(request.parameters.as_str());
    let directory = HSTRING::from(request.directory.as_os_str());
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(parameters.as_ptr()),
        lpDirectory: PCWSTR(directory.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: COM is initialised on this thread first, as the shell asks;
    // `info` has its exact size in `cbSize`, and every string it points at
    // is an owned, null-terminated value that outlives the call.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        ShellExecuteExW(&mut info).map_err(|error| (error.code().0 as u32) & 0xFFFF)
    }
}

/// Reads a shortcut: the file it points at, its arguments and its working
/// folder. `None` if it cannot be read.
pub fn read_link(path: &Path) -> Option<Link> {
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        IPersistFile, STGM_READ,
    };
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    use windows::core::{HSTRING, Interface};

    let text = |buffer: &[u16]| {
        let length = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
        String::from_utf16_lossy(&buffer[..length])
    };
    // SAFETY: COM is initialised on this thread before use, which may be
    // done more than once; each buffer is passed with its length by the
    // slice, and the interfaces come from the shell's documented calls.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let file: IPersistFile = link.cast().ok()?;
        file.Load(&HSTRING::from(path.as_os_str()), STGM_READ)
            .ok()?;
        let mut buffer = vec![0_u16; 32_768];
        let target = link
            .GetPath(&mut buffer, std::ptr::null_mut(), 0)
            .ok()
            .map(|()| text(&buffer))
            .filter(|target| !target.is_empty());
        buffer.fill(0);
        let arguments = link
            .GetArguments(&mut buffer)
            .ok()
            .map(|()| text(&buffer))
            .unwrap_or_default();
        buffer.fill(0);
        let folder = link
            .GetWorkingDirectory(&mut buffer)
            .ok()
            .map(|()| text(&buffer))
            .filter(|folder| !folder.is_empty())
            .map(PathBuf::from)
            .filter(|folder| folder.is_dir());
        Some(Link {
            path: target.map(PathBuf::from),
            arguments,
            folder,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GAME: &str = r"C:\Games\Foo\foo.exe";

    fn exists(path: &Path) -> bool {
        let path = path.to_string_lossy().to_lowercase();
        path.ends_with(".exe") || path.ends_with(".lnk")
    }

    fn no_link(_: &Path) -> Option<Link> {
        None
    }

    fn press(confirm: &mut Confirm, item: &str, now: f64) -> Press {
        confirm.press(
            item,
            Intent::RunOnce,
            Path::new(GAME),
            now,
            InputSource::Keyboard,
            true,
        )
    }

    #[test]
    fn two_presses_on_the_same_item_in_time_confirm() {
        let mut confirm = Confirm::default();
        assert_eq!(press(&mut confirm, "home:game:1", 10.0), Press::Armed);
        assert!(confirm.is_armed());
        assert_eq!(press(&mut confirm, "home:game:1", 12.0), Press::Confirmed);
        // Nothing is remembered: the next press asks again.
        assert!(!confirm.is_armed());
        assert_eq!(press(&mut confirm, "home:game:1", 12.5), Press::Armed);
    }

    #[test]
    fn the_first_press_expires() {
        let mut confirm = Confirm::default();
        press(&mut confirm, "a", 0.0);
        assert_eq!(
            press(&mut confirm, "a", CONFIRM_SECONDS + 0.1),
            Press::Armed
        );
        // A clock that went backwards does not count as in time.
        let mut confirm = Confirm::default();
        press(&mut confirm, "a", 10.0);
        assert_eq!(press(&mut confirm, "a", 9.0), Press::Armed);
        // And the waiting press lapses on its own.
        let mut confirm = Confirm::default();
        press(&mut confirm, "a", 0.0);
        assert!(!confirm.follow(Some("a"), 1.0));
        assert!(confirm.follow(Some("a"), CONFIRM_SECONDS + 1.0));
        assert!(!confirm.is_armed());
    }

    #[test]
    fn moving_the_focus_lets_the_first_press_go() {
        let mut confirm = Confirm::default();
        press(&mut confirm, "a", 0.0);
        assert!(confirm.follow(Some("b"), 0.5));
        assert_eq!(press(&mut confirm, "a", 1.0), Press::Armed);
        let mut confirm = Confirm::default();
        press(&mut confirm, "a", 0.0);
        assert!(confirm.follow(None, 0.5));
        assert!(!confirm.is_armed());
    }

    #[test]
    fn the_second_press_must_be_on_the_same_item_and_for_the_same_thing() {
        let mut confirm = Confirm::default();
        press(&mut confirm, "a", 0.0);
        // Another item: this press asks again, for that item.
        assert_eq!(press(&mut confirm, "b", 1.0), Press::Armed);
        assert_eq!(press(&mut confirm, "b", 2.0), Press::Confirmed);
        // The same item but the other intent.
        let mut confirm = Confirm::default();
        press(&mut confirm, "a", 0.0);
        let always = confirm.press(
            "a",
            Intent::Always,
            Path::new(GAME),
            1.0,
            InputSource::Keyboard,
            true,
        );
        assert_eq!(always, Press::Armed);
        // The same item now behind another program.
        let mut confirm = Confirm::default();
        press(&mut confirm, "a", 0.0);
        let other = Path::new(r"C:\Games\Foo\other.exe");
        let moved = confirm.press(
            "a",
            Intent::RunOnce,
            other,
            1.0,
            InputSource::Keyboard,
            true,
        );
        assert_eq!(moved, Press::Armed);
    }

    #[test]
    fn the_test_hook_cannot_confirm_in_a_copy_with_administrator_rights() {
        assert!(may_confirm(InputSource::Keyboard, true));
        assert!(may_confirm(InputSource::Pad, true));
        assert!(may_confirm(InputSource::Pointer, true));
        assert!(!may_confirm(InputSource::Hook, true));
        assert!(may_confirm(InputSource::Hook, false));

        let program = Path::new(GAME);
        let mut confirm = Confirm::default();
        let hook = |confirm: &mut Confirm, now, elevated| {
            confirm.press(
                "a",
                Intent::RunOnce,
                program,
                now,
                InputSource::Hook,
                elevated,
            )
        };
        assert_eq!(hook(&mut confirm, 0.0, true), Press::Armed);
        assert_eq!(hook(&mut confirm, 1.0, true), Press::Refused);
        // A refused press is used up: the next one starts over.
        assert!(!confirm.is_armed());
        assert_eq!(hook(&mut confirm, 1.5, true), Press::Armed);
        // A real press after the hook's first one still confirms.
        let real = confirm.press("a", Intent::RunOnce, program, 2.0, InputSource::Pad, true);
        assert_eq!(real, Press::Confirmed);
        // In a test copy without administrator rights the hook may confirm.
        assert_eq!(hook(&mut confirm, 3.0, false), Press::Armed);
        assert_eq!(hook(&mut confirm, 4.0, false), Press::Confirmed);
    }

    #[test]
    fn steam_and_store_items_cannot_run_as_administrator() {
        let steam = LaunchSpec::SteamApp { appid: 570 };
        assert_eq!(plan_spec(&steam, no_link, exists), Err(Unavailable::Steam));
        let shortcut = LaunchSpec::SteamShortcut {
            appid: 1,
            exe: PathBuf::from(GAME),
        };
        assert_eq!(
            plan_spec(&shortcut, no_link, exists),
            Err(Unavailable::Steam)
        );
        let store = Path::new(r"shell:AppsFolder\Microsoft.WindowsNotepad_8wekyb3d8bbwe!App");
        assert_eq!(plan_target(store, no_link, exists), Err(Unavailable::Store));
        let id = Path::new("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App");
        assert_eq!(plan_target(id, no_link, exists), Err(Unavailable::Store));
        // A shortcut with no file behind it, as a Store app's has.
        let empty = |_: &Path| Some(Link::default());
        let lnk = Path::new(r"C:\Start\Calculator.lnk");
        assert_eq!(plan_target(lnk, empty, exists), Err(Unavailable::Store));
        assert_eq!(
            plan_target(Path::new("steam://rungameid/570"), no_link, exists),
            Err(Unavailable::Steam)
        );
    }

    #[test]
    fn links_documents_and_scripts_are_not_programs() {
        let url = Path::new(r"C:\Start\Site.url");
        assert_eq!(
            plan_target(url, no_link, exists),
            Err(Unavailable::NotAProgram)
        );
        let script = |_: &Path| {
            Some(Link {
                path: Some(PathBuf::from(r"C:\Tools\go.bat")),
                ..Link::default()
            })
        };
        let lnk = Path::new(r"C:\Start\Go.lnk");
        assert_eq!(
            plan_target(lnk, script, exists),
            Err(Unavailable::NotAProgram)
        );
        let files = App {
            id: crate::content::FILES_ID.to_owned(),
            name: "Files".into(),
            shortcut: PathBuf::from(r"C:\Windows\explorer.exe"),
            pinned: true,
            launches: 0,
        };
        assert_eq!(plan_app(&files), Err(Unavailable::Files));
    }

    #[test]
    fn programs_must_be_named_by_a_full_path_that_exists() {
        let relative = LaunchSpec::Exe {
            path: PathBuf::from("foo.exe"),
            args: vec![],
            cwd: None,
        };
        assert!(matches!(
            plan_spec(&relative, no_link, exists),
            Err(Unavailable::Missing(_))
        ));
        let gone = LaunchSpec::Exe {
            path: PathBuf::from(GAME),
            args: vec![],
            cwd: None,
        };
        assert!(matches!(
            plan_spec(&gone, no_link, |_| false),
            Err(Unavailable::Missing(_))
        ));
        let lnk = Path::new(r"C:\Start\Gone.lnk");
        assert!(matches!(
            plan_target(lnk, no_link, |_| false),
            Err(Unavailable::Missing(_))
        ));
    }

    #[test]
    fn programs_keep_their_arguments_and_folder() {
        let spec = LaunchSpec::Exe {
            path: PathBuf::from(GAME),
            args: vec!["-windowed".into()],
            cwd: Some(PathBuf::from(r"D:\Saves")),
        };
        let program = plan_spec(&spec, no_link, exists).unwrap();
        assert_eq!(program.args, ["-windowed"]);
        assert_eq!(program.folder, PathBuf::from(r"D:\Saves"));
        assert_eq!(program.name(), "foo.exe");
        // No folder given: the program's own.
        let bare = plan_target(Path::new(GAME), no_link, exists).unwrap();
        assert_eq!(bare.folder, PathBuf::from(r"C:\Games\Foo"));
        assert!(bare.args.is_empty());
    }

    #[test]
    fn shortcuts_are_followed_to_their_program() {
        let link = |_: &Path| {
            Some(Link {
                path: Some(PathBuf::from(r"C:\Tools\Real Tool\tool.EXE")),
                arguments: r#"--open "C:\My Files\a.txt" -v"#.into(),
                folder: Some(PathBuf::from(r"C:\Work")),
            })
        };
        let program = plan_target(Path::new(r"C:\Start\Tool.lnk"), link, exists).unwrap();
        assert_eq!(program.exe, PathBuf::from(r"C:\Tools\Real Tool\tool.EXE"));
        assert_eq!(program.args, ["--open", r"C:\My Files\a.txt", "-v"]);
        assert_eq!(program.folder, PathBuf::from(r"C:\Work"));
        assert_eq!(program.name(), "tool.EXE");
        // A shortcut without a working folder starts in the program's.
        let plain = |_: &Path| {
            Some(Link {
                path: Some(PathBuf::from(r"C:\Tools\tool.exe")),
                ..Link::default()
            })
        };
        let program = plan_target(Path::new(r"C:\Start\Tool.lnk"), plain, exists).unwrap();
        assert_eq!(program.folder, PathBuf::from(r"C:\Tools"));
    }

    #[test]
    fn command_lines_split_by_the_windows_rules() {
        assert_eq!(split_arguments(""), Vec::<String>::new());
        assert_eq!(split_arguments("  a \t b  "), ["a", "b"]);
        assert_eq!(split_arguments(r#""a b" c"#), ["a b", "c"]);
        assert_eq!(split_arguments(r#""""#), [""]);
        assert_eq!(split_arguments(r#"a\\b"#), [r"a\\b"]);
        assert_eq!(split_arguments(r#"a\"b"#), [r#"a"b"#]);
        assert_eq!(split_arguments(r#""a\\" b"#), [r"a\", "b"]);
        assert_eq!(split_arguments(r#""a ""b"" c""#), [r#"a "b" c"#]);
        assert_eq!(split_arguments(r#"x"y z"w"#), ["xy zw"]);
    }

    #[test]
    fn runas_parameters_are_quoted_so_they_read_back_unchanged() {
        let args: Vec<String> = [
            "-w",
            "My Save",
            "",
            r#"say "hi""#,
            r"C:\Path With\Trailing\",
            "tab\there",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();
        let program = Program {
            exe: PathBuf::from(GAME),
            args: args.clone(),
            folder: PathBuf::from(r"C:\Games\Foo"),
        };
        let request = runas_request(&program);
        assert_eq!(request.verb, "runas");
        assert_eq!(request.file, PathBuf::from(GAME));
        assert_eq!(request.directory, PathBuf::from(r"C:\Games\Foo"));
        assert_eq!(split_arguments(&request.parameters), args);
        let none = Program {
            args: vec![],
            ..program
        };
        assert_eq!(runas_request(&none).parameters, "");
    }

    #[test]
    fn the_owner_is_shown_the_program_and_its_arguments() {
        let program = Program {
            exe: PathBuf::from(GAME),
            args: vec!["-w".into(), "My Save".into()],
            folder: PathBuf::from(r"C:\Games\Foo"),
        };
        assert_eq!(program.shown(), "foo.exe -w \"My Save\"");
        let long = Program {
            args: vec!["x".repeat(100)],
            ..program
        };
        let shown = long.shown();
        assert_eq!(shown.chars().count(), SHOWN_LIMIT);
        assert!(shown.starts_with("foo.exe x") && shown.ends_with('\u{2026}'));
    }

    #[test]
    fn reasons_name_the_item() {
        assert!(
            Unavailable::Steam
                .reason("Dota 2")
                .contains("Steam as administrator")
        );
        assert!(
            Unavailable::Store
                .reason("Notepad")
                .starts_with("Notepad is a Store app")
        );
        let missing = Unavailable::Missing(PathBuf::from(GAME)).reason("Foo");
        assert!(missing.contains("foo.exe"), "{missing}");
    }
}
