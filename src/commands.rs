//! Quick commands: things Tiddy does when their short name is typed into
//! Home's search, next to the games and apps it finds. This module only
//! says which commands a query means; the panel carries them out.

use serde::{Deserialize, Serialize};

use crate::power::PowerAction;
use crate::sound::Change;
use crate::spotifast::{Kind, Order};
use crate::ui::screens::Screen;

/// One of the owner's own folders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Folder {
    Downloads,
    Documents,
    Pictures,
    Videos,
    Music,
    Desktop,
}

/// Something a command does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Sound(Change),
    /// Puts this in the search field, for the owner to finish.
    Type(&'static str),
    /// Says the temperatures and the frame rate.
    Readings,
    Tidy,
    PutBack,
    Taskbar,
    Go(Screen),
    Folder(Folder),
    /// Shows a saved reference on the Peek tab.
    Page(u64),
    /// Has Spotifast do something.
    Spotifast(Order),
    /// Asks an app's windows to close.
    /// Asks these windows to close, each seen with the process beside it.
    Close(Vec<(isize, u32)>),
    Power(PowerAction),
    CloseTiddy,
}

impl Command {
    /// Whether it ends something, and so needs a second press.
    pub fn asks(&self) -> bool {
        matches!(self, Command::Close(_) | Command::Power(_) | Command::CloseTiddy)
    }
}

/// A command as a search result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub command: Command,
    pub title: String,
    /// What it is, on the right.
    pub kind: String,
}

/// The commands a query means.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Matches {
    /// Those named in full, which come before games and apps.
    pub first: Vec<Row>,
    /// Those it only begins to name, which come after.
    pub after: Vec<Row>,
}

/// An app with a window open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Running {
    pub name: String,
    /// Each with the number of the process that made it.
    pub windows: Vec<(isize, u32)>,
}

type Entry = (&'static [&'static str], &'static str, Command);

/// Every fixed command: its names, the shortest first, and its title.
const ENTRIES: &[Entry] = &[
    (&["vol", "volume", "sound"], "Volume", Command::Type("vol ")),
    (&["mixer", "outputs", "headphones", "microphone"], "Sound outputs and volumes", Command::Go(Screen::Sound)),
    (&["mute", "unmute"], "Sound off or on", Command::Sound(Change::Mute)),
    (&["temp", "temps", "temperature", "temperatures", "fps"], "Temperatures and frame rate", Command::Readings),
    (&["tidy", "clean desktop"], "Tidy the desktop", Command::Tidy),
    (&["untidy", "put back"], "Put the desktop icons back", Command::PutBack),
    (&["bar", "taskbar"], "Show or hide the taskbar", Command::Taskbar),
    (&["dl", "downloads"], "Downloads", Command::Folder(Folder::Downloads)),
    (&["docs", "documents"], "Documents", Command::Folder(Folder::Documents)),
    (&["pics", "pictures"], "Pictures", Command::Folder(Folder::Pictures)),
    (&["vids", "videos"], "Videos", Command::Folder(Folder::Videos)),
    (&["music"], "Music", Command::Folder(Folder::Music)),
    (&["desktop"], "Desktop", Command::Folder(Folder::Desktop)),
    (&["settings"], "Tiddy's settings", Command::Go(Screen::Settings)),
    (&["optimize", "boost"], "Optimize this PC", Command::Go(Screen::Optimize)),
    (&["tasks", "task manager", "processes"], "What is running, and what it uses", Command::Go(Screen::Tasks)),
    (&["close"], "Close an app", Command::Type("close ")),
    (&["sleep"], "Sleep", Command::Power(PowerAction::Sleep)),
    (&["restart", "reboot"], "Restart the PC", Command::Power(PowerAction::Restart)),
    (&["shutdown", "shut down", "turn off"], "Shut down the PC", Command::Power(PowerAction::ShutDown)),
    (&["sign out", "log off", "log out"], "Sign out of Windows", Command::Power(PowerAction::SignOut)),
    (&["quit", "close tiddy", "quit tiddy"], "Close Tiddy", Command::CloseTiddy),
];

/// Those there only while Spotifast is on this PC.
const SPOTIFAST: &[Entry] = &[
    (&["spotifast", "spotify", "songs"], "Spotifast, here in Tiddy", Command::Go(Screen::Music)),
    (&["play"], "Play from Spotify", Command::Type("play ")),
    (&["like", "unlike"], "Like this song, or take the like back", Command::Spotifast(Order::Like)),
    (&["shuffle"], "Shuffle on or off", Command::Spotifast(Order::Shuffle)),
    (&["repeat"], "Repeat all, one or off", Command::Spotifast(Order::Repeat)),
];

/// The names shown for a lone question mark.
const EXAMPLES: [&str; 7] = ["vol", "temp", "tidy", "bar", "dl", "close", "restart"];

fn row_of((names, title, command): &Entry) -> Row {
    let what = match command {
        Command::Folder(_) => "Folder",
        Command::Spotifast(_) | Command::Go(Screen::Music) => "Spotifast",
        Command::Type("play ") => "Spotifast",
        command if command.asks() => "Command, asks first",
        _ => "Command",
    };
    Row {
        command: command.clone(),
        title: (*title).to_owned(),
        kind: format!("{what}  \u{b7}  {}", names[0]),
    }
}

/// The name of an app to close, once "close" and a space have been typed.
pub fn app_to_close(query: &str) -> Option<String> {
    let query = query.trim_start().to_lowercase();
    Some(query.strip_prefix("close ")?.trim().to_owned())
}

/// The volume asked for: `vol 40`, `vol40`, `volume 40%`, `vol up`.
fn volume(query: &str) -> Option<Row> {
    let rest = query
        .strip_prefix("volume")
        .or_else(|| query.strip_prefix("vol"))?
        .trim();
    let (change, title) = match rest {
        "up" | "+" => (Change::By(10), "Turn the volume up".to_owned()),
        "down" | "-" => (Change::By(-10), "Turn the volume down".to_owned()),
        number => {
            let digits = number.strip_suffix('%').unwrap_or(number).trim();
            if digits.is_empty() || digits.len() > 3 || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let percent = digits.parse::<u16>().ok()?.min(100) as u8;
            (Change::To(percent), format!("Set the volume to {percent}%"))
        }
    };
    Some(Row {
        command: Command::Sound(change),
        title,
        kind: "Command".to_owned(),
    })
}

/// What to play: `play` and a song, or `play artist`, `play album` or
/// `play playlist` and a name.
fn song(query: &str) -> Option<Row> {
    let words = query.strip_prefix("play ")?.trim();
    let (kind, words) = [
        ("artist ", Kind::Artist),
        ("album ", Kind::Album),
        ("playlist ", Kind::Playlist),
    ]
    .into_iter()
    .find_map(|(name, kind)| Some((kind, words.strip_prefix(name)?.trim())))
    .unwrap_or((Kind::Song, words));
    (!words.is_empty()).then(|| Row {
        title: format!("Play {}{words}", kind.before_name()),
        command: Command::Spotifast(Order::Play(kind, words.to_owned())),
        kind: "Spotifast".to_owned(),
    })
}

/// What `query` means. `pages` are the saved references by number and name,
/// and `running` the apps that could be closed, needed only when
/// [`app_to_close`] finds a name. `spotifast` says whether that player is
/// on this PC; its commands are offered only then.
pub fn matching(
    query: &str,
    pages: &[(u64, String)],
    running: &[Running],
    spotifast: bool,
) -> Matches {
    let query = query.trim_start().to_lowercase();
    let mut matches = Matches::default();
    if let Some(app) = app_to_close(&query) {
        let index = crate::ui::search::Index::new([], running.iter().map(|app| app.name.as_str()));
        let found = if app.is_empty() {
            (0..running.len()).collect()
        } else {
            index.find(&app, running.len())
        };
        matches.first = found
            .into_iter()
            .map(|place| Row {
                command: Command::Close(running[place].windows.clone()),
                title: format!("Close {}", running[place].name),
                kind: "Open now, asks first".to_owned(),
            })
            .collect();
        // "close tiddy" is a command of its own, below.
    }
    let query = query.trim_end();
    if query == "?" {
        matches.first = EXAMPLES
            .iter()
            .filter_map(|name| ENTRIES.iter().find(|entry| entry.0[0] == *name))
            .map(row_of)
            .collect();
        return matches;
    }
    matches.first.extend(volume(query));
    if spotifast {
        matches.first.extend(song(query));
    }
    // One letter means too little to offer a command for.
    if query.chars().count() < 2 {
        return matches;
    }
    let players: &[Entry] = if spotifast { SPOTIFAST } else { &[] };
    for entry in ENTRIES.iter().chain(players) {
        if entry.0.contains(&query) {
            matches.first.push(row_of(entry));
        } else if entry.0.iter().any(|name| name.starts_with(query)) {
            matches.after.push(row_of(entry));
        }
    }
    let pages = pages
        .iter()
        .filter(|(_, name)| {
            name.to_lowercase()
                .split(|c: char| !c.is_alphanumeric())
                .any(|word| word.starts_with(query))
        })
        .map(|(id, name)| Row {
            command: Command::Page(*id),
            title: name.clone(),
            kind: "Reference".to_owned(),
        });
    matches.after.splice(0..0, pages);
    matches
}

/// What the owner opened last for each thing typed, so that the same letters
/// find it first the next time. Kept on this PC in `picks.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Picks {
    /// What was typed and the id of what was opened, the newest last.
    list: Vec<(String, String)>,
}

/// How many picks are kept.
const PICKS: usize = 200;

impl Picks {
    /// The id opened last for `query`.
    pub fn get(&self, query: &str) -> Option<&str> {
        let query = query.trim().to_lowercase();
        self.list
            .iter()
            .find(|(typed, _)| *typed == query)
            .map(|(_, id)| id.as_str())
    }

    /// Notes that `query` opened `id`. Returns whether anything changed.
    pub fn learn(&mut self, query: &str, id: &str) -> bool {
        let query = query.trim().to_lowercase();
        if query.is_empty() || self.get(&query) == Some(id) {
            return false;
        }
        self.list.retain(|(typed, _)| *typed != query);
        self.list.push((query, id.to_owned()));
        let extra = self.list.len().saturating_sub(PICKS);
        self.list.drain(..extra);
        true
    }
}

/// Programs that are never offered for closing: Windows' own shell, the
/// file manager, Tiddy, and tools the owner keeps running. Brave is left
/// out because closing it would close the owner's other pages too.
const NEVER_CLOSE: [&str; 17] = [
    "tiddy.exe",
    "tiddy-helper.exe",
    "explorer.exe",
    "rustyfiles.exe",
    "rustyfiles-shellguard.exe",
    "claude.exe",
    "brave.exe",
    "msiafterburner.exe",
    "rtss.exe",
    "streamdeck.exe",
    "tailscale-ipn.exe",
    "textinputhost.exe",
    "shellexperiencehost.exe",
    "startmenuexperiencehost.exe",
    "searchhost.exe",
    "lockapp.exe",
    "securityhealthsystray.exe",
];

/// The apps with a window open that may be closed, by name.
pub fn running() -> Vec<Running> {
    use crate::peek::window;
    use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
    use windows::Win32::UI::WindowsAndMessaging::{
        GW_OWNER, GWL_EXSTYLE, GetWindow, GetWindowLongPtrW, WS_EX_TOOLWINDOW,
    };
    // Each with its program's path.
    let mut apps: Vec<(String, Running)> = Vec::new();
    for at in window::top_level() {
        if !window::is_visible(at) {
            continue;
        }
        let handle = windows::Win32::Foundation::HWND(at as *mut _);
        let mut cloaked = 0_u32;
        // SAFETY: questions about a window, which may already be gone; the
        // answer is written to a local of the size passed.
        let aside = unsafe {
            let _ = DwmGetWindowAttribute(
                handle,
                DWMWA_CLOAKED,
                std::ptr::from_mut(&mut cloaked).cast(),
                size_of::<u32>() as u32,
            );
            cloaked != 0
                || GetWindow(handle, GW_OWNER).is_ok_and(|owner| !owner.is_invalid())
                || GetWindowLongPtrW(handle, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0
        };
        let title = window::title(at);
        if aside || title.is_empty() {
            continue;
        }
        let id = window::process_id(at);
        let path = window::program_of(id);
        let program = window::file_name(&path);
        if program.is_empty() || NEVER_CLOSE.contains(&program.as_str()) {
            continue;
        }
        // Store apps all sit in windows of the same Windows program.
        let name = if program == "applicationframehost.exe" { title } else { name_of(&path) };
        // Two programs can go by one name, and each is an app of its own;
        // so is every window of a Store app.
        let hosted = program == "applicationframehost.exe";
        match apps.iter_mut().find(|(known, _)| *known == path && !hosted) {
            Some((_, app)) => app.windows.push((at, id)),
            None => apps.push((path, Running { name, windows: vec![(at, id)] })),
        }
    }
    apps.into_iter().map(|(_, app)| app).collect()
}

/// A program's name from its path: `C:\a\notepad.exe` is Notepad.
fn name_of(path: &str) -> String {
    let file = path.rsplit(['\\', '/']).next().unwrap_or_default();
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    let mut letters = stem.chars();
    letters
        .next()
        .map(|first| first.to_uppercase().chain(letters).collect())
        .unwrap_or_default()
}

/// Asks each window to close, as its own close button does. An app with
/// unsaved work can still ask about it, and nothing is ended by force.
/// Returns whether any window took the request.
pub fn close(windows: &[(isize, u32)]) -> bool {
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};
    let mut asked = false;
    for &(window, process) in windows {
        // Its number may have gone to another program's window meanwhile.
        if crate::peek::window::process_id(window) != process {
            continue;
        }
        // SAFETY: posting to a window that is gone fails and does nothing.
        asked |= unsafe { PostMessageW(Some(HWND(window as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0)) }.is_ok();
    }
    asked
}

#[cfg(test)]
mod tests {
    use super::*;

    fn first(query: &str) -> Option<Command> {
        matching(query, &[], &[], false).first.into_iter().next().map(|row| row.command)
    }

    #[test]
    fn a_volume_is_understood_however_it_is_written() {
        for query in ["vol 40", "vol40", "volume 40%", " VOL  40 "] {
            assert_eq!(first(query), Some(Command::Sound(Change::To(40))), "{query}");
        }
        assert_eq!(first("vol 250"), Some(Command::Sound(Change::To(100))));
        assert_eq!(first("vol up"), Some(Command::Sound(Change::By(10))));
        assert_eq!(first("vol down"), Some(Command::Sound(Change::By(-10))));
        assert_eq!(first("vol"), Some(Command::Type("vol ")));
        assert_eq!(first("vol x"), None);
        assert_eq!(first("volcano 4"), None);
    }

    #[test]
    fn a_name_in_full_comes_first_and_a_beginning_after() {
        assert_eq!(first("restart"), Some(Command::Power(PowerAction::Restart)));
        assert_eq!(first("reboot"), Some(Command::Power(PowerAction::Restart)));
        assert_eq!(first("dl"), Some(Command::Folder(Folder::Downloads)));
        let begun = matching("rest", &[], &[], false);
        assert!(begun.first.is_empty());
        assert_eq!(begun.after[0].command, Command::Power(PowerAction::Restart));
    }

    #[test]
    fn one_letter_offers_no_command_and_a_question_mark_shows_some() {
        assert_eq!(matching("r", &[], &[], false), Matches::default());
        assert_eq!(matching("", &[], &[], false), Matches::default());
        assert_eq!(matching("?", &[], &[], false).first.len(), EXAMPLES.len());
    }

    #[test]
    fn whatever_ends_something_asks_first() {
        for (names, _, command) in ENTRIES.iter().chain(SPOTIFAST) {
            let ends = ["sleep", "restart", "shutdown", "sign out", "quit"].contains(&names[0]);
            assert_eq!(command.asks(), ends, "{}", names[0]);
        }
        assert!(Command::Close(vec![(1, 1)]).asks());
    }

    #[test]
    fn no_name_belongs_to_two_commands() {
        let mut names: Vec<&str> = ENTRIES.iter().chain(SPOTIFAST).flat_map(|entry| entry.0).copied().collect();
        let all = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), all);
    }

    #[test]
    fn close_finds_open_apps_by_their_short_names() {
        let running = [
            Running { name: "Discord".into(), windows: vec![(7, 1), (8, 1)] },
            Running { name: "Notepad".into(), windows: vec![(9, 2)] },
        ];
        let titles = |query: &str| -> Vec<String> {
            matching(query, &[], &running, false).first.into_iter().map(|row| row.title).collect()
        };
        assert_eq!(titles("close dc"), ["Close Discord"]);
        assert_eq!(titles("close note"), ["Close Notepad"]);
        assert_eq!(titles("close "), ["Close Discord", "Close Notepad", "Close an app"]);
        assert_eq!(titles("close zzz"), Vec::<String>::new());
        assert_eq!(titles("close tiddy"), ["Close Tiddy"]);
        assert_eq!(app_to_close("closed"), None);
    }

    #[test]
    fn songs_are_offered_only_with_spotifast_there() {
        let first = |query: &str| matching(query, &[], &[], true).first.into_iter().next();
        let play = |kind, words: &str| Command::Spotifast(Order::Play(kind, words.to_owned()));
        let song = first("Play  Harbour Lights ").unwrap();
        assert_eq!(song.command, play(Kind::Song, "harbour lights"));
        assert_eq!(song.title, "Play harbour lights");
        let artist = first("play artist someone").unwrap();
        assert_eq!(artist.command, play(Kind::Artist, "someone"));
        assert_eq!(artist.title, "Play the artist someone");
        // The kind on its own is a song's name.
        assert_eq!(first("play album").unwrap().command, play(Kind::Song, "album"));
        assert_eq!(first("play").unwrap().command, Command::Type("play "));
        assert_eq!(first("play ").unwrap().command, Command::Type("play "));
        assert_eq!(first("like").unwrap().command, Command::Spotifast(Order::Like));
        assert!(first("playground").is_none());
        for query in ["play", "play x", "like", "shuffle", "repeat", "songs"] {
            assert_eq!(matching(query, &[], &[], false), Matches::default(), "{query}");
        }
    }

    #[test]
    fn references_are_found_by_any_word() {
        let pages = [(3, "Tanglewood map".to_owned())];
        assert_eq!(matching("map", &pages, &[], false).after[0].command, Command::Page(3));
        assert!(matching("wood", &pages, &[], false).after.is_empty());
    }

    #[test]
    fn the_last_pick_for_the_same_letters_is_remembered() {
        let mut picks = Picks::default();
        assert!(picks.learn(" MC", "steam:1"));
        assert!(!picks.learn("mc", "steam:1"));
        assert_eq!(picks.get("mc "), Some("steam:1"));
        assert!(picks.learn("mc", "app"));
        assert_eq!(picks.get("mc"), Some("app"));
        assert!(!picks.learn("  ", "app"));
        for n in 0..PICKS {
            picks.learn(&format!("q{n}"), "x");
        }
        assert_eq!(picks.list.len(), PICKS);
        assert_eq!(picks.get("mc"), None);
    }

    #[test]
    fn programs_are_named_after_their_files() {
        assert_eq!(name_of(r"C:\Windows\notepad.exe"), "Notepad");
        assert_eq!(name_of(r"C:\x\Discord.exe"), "Discord");
        assert_eq!(name_of(""), "");
    }
}
