//! Opening apps again that Tiddy has closed.
//!
//! What was closed is kept in memory only, until Tiddy exits. An app is
//! started the way Tiddy starts it from its own list of apps, never from
//! the command line of the process that ran, and only if it is not open
//! already. Nothing here starts anything by itself.

use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

use windows::Win32::System::Threading::PROCESS_QUERY_LIMITED_INFORMATION;

use super::act::{DUMMY, Order, Outcome};
use super::prepare::identity;
use super::read::{Handle, Reader};
use super::{Key, View};
use crate::admin::Program;
use crate::model::App as Tile;
use crate::peek::window;

/// The most apps remembered.
const MOST: usize = 40;
/// How long an app has to be seen running after it was started.
const START_WAIT: Duration = Duration::from_secs(15);
/// What the name of a Store app begins with, in lower case.
const STORE: &str = r"shell:appsfolder\";

/// What tells which app a process was.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Seen {
    pub path: String,
    /// Its name among the Store's apps, in lower case, if it is one.
    pub package: Option<String>,
}

impl Seen {
    /// Reads it from the process, if that is still the same one.
    fn read(key: Key) -> Option<Self> {
        let process = Handle::open(key.id, PROCESS_QUERY_LIMITED_INFORMATION).ok()?;
        let (born, _) = process.times()?;
        (key.born != 0 && born == key.born).then(|| Self {
            path: window::program_of(key.id),
            package: package_of(&process),
        })
    }

    /// Whether one of the programs in `view` is this one.
    pub fn is_open(&self, view: &View) -> bool {
        let program = window::file_name(&self.path);
        let wanted = identity(&self.path);
        !wanted.is_empty()
            && view
                .processes()
                .filter(|one| one.facts.program == program)
                .any(|one| identity(&one.facts.path) == wanted)
    }
}

fn package_of(process: &Handle) -> Option<String> {
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
    let mut buffer = [0_u16; 256];
    let mut length = buffer.len() as u32;
    // SAFETY: the handle is open; the buffer is a local of the length passed.
    let said = unsafe {
        GetApplicationUserModelId(
            process.0,
            &mut length,
            Some(windows::core::PWSTR(buffer.as_mut_ptr())),
        )
    };
    // The length counts the zero at the end.
    let name = buffer.get(..(length as usize).checked_sub(1)?)?;
    (said == ERROR_SUCCESS)
        .then(|| format!("{STORE}{}", String::from_utf16_lossy(name).to_lowercase()))
}

/// An app that Tiddy has closed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Closed {
    pub seen: Seen,
    pub name: String,
    /// The time of day it was closed.
    pub at: String,
    /// It is to be opened again with the others that are.
    pub ticked: bool,
}

impl Closed {
    /// What it is remembered by.
    pub fn program(&self) -> String {
        identity(&self.seen.path)
    }
}

/// The apps that `order` asks to close, with what is needed to know them
/// again. This has to be read before they are gone.
pub fn before(order: &Order, name: &str) -> Vec<(String, Option<Seen>)> {
    let first = |closing: &super::act::Closing| Seen::read(closing.app.first()?.key);
    match order {
        Order::Close(closing) if !closing.one_window => vec![(name.to_owned(), first(closing))],
        Order::CloseAll(all) => all
            .iter()
            .map(|(name, closing)| (name.clone(), first(closing)))
            .collect(),
        _ => Vec::new(),
    }
}

/// Those of them that did close. The ones closed together are ticked: they
/// made room for a game. One closed alone was probably meant to go.
pub fn after(apps: Vec<(String, Option<Seen>)>, outcome: &Outcome, at: &str) -> Vec<Closed> {
    let closed = |((name, seen), outcome): ((String, Option<Seen>), &Outcome), ticked| {
        let seen = seen.filter(|seen| *outcome == Outcome::Done && !seen.path.is_empty())?;
        Some(Closed {
            seen,
            name,
            at: at.to_owned(),
            ticked,
        })
    };
    match outcome {
        Outcome::Each(each) => apps
            .into_iter()
            .zip(each.iter().map(|(_, outcome)| outcome))
            .filter_map(|one| closed(one, true))
            .collect(),
        one => apps
            .into_iter()
            .filter_map(|app| closed((app, one), false))
            .collect(),
    }
}

/// Puts `one` first on the list, in place of an earlier time it was closed.
pub fn remember(list: &mut Vec<Closed>, one: Closed) {
    let program = one.program();
    list.retain(|other| other.program() != program);
    list.insert(0, one);
    list.truncate(MOST);
}

/// The apps Tiddy knows how to start, by what their processes are known by:
/// a program's path or a Store app's name, in lower case.
pub type Known = HashMap<String, Tile>;

/// `program_of` finds what an app starts, if that is a program.
pub fn learn(apps: Vec<Tile>, program_of: impl Fn(&Tile) -> Option<Program>) -> Known {
    let mut known = Known::new();
    let mut plain = std::collections::HashSet::new();
    for app in apps {
        if app.id.to_lowercase().starts_with(STORE) {
            known.insert(app.id.to_lowercase(), app);
            continue;
        }
        let Some(program) = program_of(&app) else {
            continue;
        };
        let key =
            updated_by(&program).unwrap_or_else(|| program.exe.to_string_lossy().to_lowercase());
        // Of several ways to start a program, the one that asks nothing
        // special of it is the app itself.
        let is_plain = program.args.is_empty();
        if is_plain || !plain.contains(&key) {
            if is_plain {
                plain.insert(key.clone());
            }
            known.insert(key, app);
        }
    }
    known
}

/// Some apps start through a program that updates them, beside a folder for
/// each version: `Update.exe --processStart App.exe`. What runs then is
/// `app-1.2.3\App.exe`.
fn updated_by(program: &Program) -> Option<String> {
    let updater = program.exe.file_name()?.to_string_lossy();
    let mut args = program.args.iter();
    let starts = args.find(|arg| arg.eq_ignore_ascii_case("--processStart"));
    let app = starts.and_then(|_| args.next())?;
    let plain = !app.contains(['\\', '/']) && updater.eq_ignore_ascii_case("update.exe");
    let folder = program.exe.parent()?.to_string_lossy();
    plain.then(|| identity(&format!(r"{folder}\app-1.0\{app}")))
}

/// How Tiddy starts the app that `seen` was, if it knows.
pub fn way_to_start<'a>(known: &'a Known, seen: &Seen) -> Option<&'a Tile> {
    let package = seen.package.as_ref().and_then(|name| known.get(name));
    package
        .or_else(|| known.get(&seen.path.to_lowercase()))
        .or_else(|| known.get(&identity(&seen.path)))
}

/// What came of opening an app again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Came {
    Opened,
    /// It was open already, so it was left as it is.
    WasOpen,
    /// It was started, and has not been seen since.
    NotSeen,
    Failed(String),
}

impl Came {
    /// Whether it is open now.
    pub fn is_open(&self) -> bool {
        matches!(self, Came::Opened | Came::WasOpen)
    }
}

/// Starts each app that is not open, and watches for it. This can take many
/// seconds: never call it on the interface thread. With `rehearsal`, only
/// the program made for tests is started.
pub fn reopen(apps: &[(Closed, Tile)], data_dir: &Path, rehearsal: bool) -> Vec<Came> {
    let mut reader = Reader::default();
    let view = reader.look();
    let start = |(closed, tile): &(Closed, Tile)| {
        if closed.seen.is_open(&view) {
            return Came::WasOpen;
        }
        if rehearsal && window::file_name(&closed.seen.path) != DUMMY {
            return Came::Failed("a test copy leaves other programs alone".to_owned());
        }
        match crate::launch::app(tile, data_dir) {
            Ok(()) => Came::NotSeen,
            Err(error) => Came::Failed(error),
        }
    };
    let mut came: Vec<Came> = apps.iter().map(start).collect();
    let until = Instant::now() + START_WAIT;
    while came.contains(&Came::NotSeen) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(700));
        let view = reader.look();
        for ((closed, _), came) in apps.iter().zip(&mut came) {
            if *came == Came::NotSeen && closed.seen.is_open(&view) {
                *came = Came::Opened;
            }
        }
    }
    came
}

/// Which of `apps` are not open now.
pub fn not_open(apps: Vec<Closed>) -> Vec<Closed> {
    let view = Reader::default().look();
    apps.into_iter()
        .filter(|closed| !closed.seen.is_open(&view))
        .collect()
}

/// What to tell the owner, and whether all of them are open: a line for all,
/// and below it one for each that Tiddy did not open.
pub fn say(each: &[(String, Came)]) -> (String, bool) {
    let line = |(name, came): &(String, Came)| match came {
        Came::Opened => format!("Opened {name}"),
        Came::WasOpen => format!("{name} was open already"),
        Came::NotSeen => format!("{name} was started and has not opened yet"),
        Came::Failed(error) => format!("{name} did not open: {error}"),
    };
    let well = each.iter().all(|(_, came)| came.is_open());
    if let [one] = each {
        return (line(one), well);
    }
    let opened = each.iter().filter(|(_, came)| *came == Came::Opened);
    let first = match opened.count() {
        all if all == each.len() => format!("Opened {all} apps"),
        some => format!("Opened {some} of {} apps", each.len()),
    };
    let rest = each.iter().filter(|(_, came)| *came != Came::Opened);
    let lines: Vec<String> = std::iter::once(first).chain(rest.map(line)).collect();
    (lines.join("\n"), well)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tasks::act::Closing;
    use std::path::PathBuf;

    fn seen(path: &str) -> Seen {
        Seen {
            path: path.to_owned(),
            package: None,
        }
    }

    fn closed(path: &str) -> Closed {
        Closed {
            seen: seen(path),
            name: window::file_name(path),
            at: "7:42 PM".to_owned(),
            ticked: true,
        }
    }

    fn tile(id: &str) -> Tile {
        Tile {
            id: id.to_owned(),
            name: id.to_owned(),
            shortcut: PathBuf::from(id),
            pinned: false,
            launches: 0,
        }
    }

    fn program(exe: &str, args: &[&str]) -> Program {
        Program {
            exe: PathBuf::from(exe),
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
            folder: PathBuf::new(),
        }
    }

    #[test]
    fn only_what_really_closed_is_remembered() {
        let apps = || {
            ["chat", "paint", "music", "lost"]
                .map(|name| {
                    let path = format!(r"C:\{name}\{name}.exe");
                    (name.to_owned(), (name != "lost").then(|| seen(&path)))
                })
                .to_vec()
        };
        let came = [
            Outcome::Done,
            Outcome::StillOpen,
            Outcome::AlreadyGone,
            Outcome::Done,
        ];
        let each = apps().into_iter().map(|(name, _)| name).zip(came);
        let kept = after(apps(), &Outcome::Each(each.collect()), "now");
        assert_eq!(kept.len(), 1);
        assert_eq!((kept[0].name.as_str(), kept[0].ticked), ("chat", true));
        // One closed alone is remembered, and has to be chosen.
        let one = after(apps()[..1].to_vec(), &Outcome::Done, "now");
        assert!(!one[0].ticked);
        assert!(after(apps()[..1].to_vec(), &Outcome::InBackground, "now").is_empty());
        assert!(after(apps(), &Outcome::TestCopy, "now").is_empty());
    }

    #[test]
    fn a_window_of_several_and_an_ended_app_are_not_remembered() {
        let window = Closing {
            one_window: true,
            ..Closing::default()
        };
        assert!(before(&Order::Close(window), "x").is_empty());
        assert!(before(&Order::End(Vec::new()), "x").is_empty());
        assert_eq!(before(&Order::Close(Closing::default()), "x").len(), 1);
    }

    #[test]
    fn an_app_closed_twice_is_there_once() {
        let mut list = Vec::new();
        remember(&mut list, closed(r"C:\Chat\app-1.0.1\chat.exe"));
        remember(&mut list, closed(r"C:\Paint\paint.exe"));
        // It was updated in between.
        remember(&mut list, closed(r"C:\Chat\app-1.0.2\chat.exe"));
        let names: Vec<_> = list.iter().map(|one| one.name.as_str()).collect();
        assert_eq!(names, ["chat.exe", "paint.exe"]);
        assert!(list[0].seen.path.contains("1.0.2"));
    }

    #[test]
    fn an_app_is_started_only_as_tiddy_itself_starts_it() {
        let apps = [
            "paint",
            "paint safe",
            "chat",
            r"shell:AppsFolder\Notes_1a!App",
        ];
        let known = learn(apps.map(tile).to_vec(), |app| {
            Some(match app.id.as_str() {
                "paint" => program(r"C:\Paint\Paint.exe", &[]),
                "paint safe" => program(r"C:\Paint\Paint.exe", &["/safe"]),
                _ => program(
                    r"C:\Users\x\Chat\Update.exe",
                    &["--processStart", "Chat.exe"],
                ),
            })
        });
        let finds = |seen: &Seen| way_to_start(&known, seen).map(|app| app.id.as_str());
        assert_eq!(finds(&seen(r"c:\paint\paint.exe")), Some("paint"));
        let chat = seen(r"C:\Users\x\Chat\app-1.0.9\Chat.exe");
        assert_eq!(finds(&chat), Some("chat"));
        assert_eq!(finds(&seen(r"C:\Other\Chat.exe")), None);
        let notes = Seen {
            package: Some(r"shell:appsfolder\notes_1a!app".to_owned()),
            ..seen(r"C:\Program Files\WindowsApps\Notes_1.2.3_x64\notes.exe")
        };
        assert_eq!(finds(&notes), Some(r"shell:AppsFolder\Notes_1a!App"));
        // Another version in a folder of its own is another program.
        assert_eq!(finds(&seen(r"C:\Paint 2.0\paint.exe")), None);
    }

    /// Which of the apps open on this PC could be started again. It only
    /// looks: nothing is closed or started.
    #[test]
    #[ignore = "looks at the apps open on this PC"]
    fn show_how_open_apps_would_start() {
        let mut apps = crate::apps::scan(&crate::apps::start_menu_dirs());
        crate::apps::merge(&mut apps, crate::apps::packaged());
        let known = learn(apps, |app| crate::admin::plan_app(app).ok());
        for app in &Reader::default().look().apps {
            let seen = Seen::read(app.main().key).unwrap_or_default();
            let start = way_to_start(&known, &seen).map(|app| app.name.as_str());
            println!(
                "{} | {start:?} | {:?}",
                app.main().facts.program,
                seen.package
            );
        }
    }

    #[test]
    fn what_is_said_names_each_app_that_did_not_open() {
        let each = |came: &[Came]| -> Vec<(String, Came)> {
            let names = ["Chat", "Paint", "Music"].map(str::to_owned);
            names.into_iter().zip(came.iter().cloned()).collect()
        };
        let (text, well) = say(&each(&[Came::Opened, Came::Opened]));
        assert_eq!((text.as_str(), well), ("Opened 2 apps", true));
        let (text, well) = say(&each(&[Came::Opened, Came::WasOpen, Came::NotSeen]));
        assert!(text.starts_with("Opened 1 of 3 apps\nPaint was open already\nMusic"));
        assert!(!well);
        assert_eq!(say(&each(&[Came::WasOpen])).0, "Chat was open already");
    }
}
