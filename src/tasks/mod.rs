//! Tiddy Tasks: what is running on this PC, and closing it with care.
//!
//! This module holds what the rest agrees on: how a process is told apart
//! from a later one with the same number, which processes make up an app,
//! and which ones Tiddy never ends. Reading them is in [`read`], ending
//! them in [`act`]. Nothing here runs until the Tasks tab is on screen.

pub mod act;
pub mod gpu;
pub mod prepare;
pub mod read;
pub mod reopen;
pub mod service;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// One process for as long as it lives. Windows gives a process's number to
/// another one later, so the moment it started is part of who it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Key {
    pub id: u32,
    /// When it started, in Windows' own units. 0 if Windows would not say.
    pub born: u64,
}

/// Why Tiddy does not end a process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// Windows stops when it ends.
    Critical,
    /// It runs as Windows itself, or is a service.
    System,
    /// Windows guards it against being ended.
    Protected,
    Security,
    AntiCheat,
    /// It draws the desktop.
    Shell,
    /// It holds the windows of every Store app.
    Frames,
    Tiddy,
    /// Windows does not let Tiddy see what it is.
    Unknown,
}

impl Why {
    /// The reason, to follow "Tiddy does not end this:".
    pub fn text(self) -> &'static str {
        match self {
            Why::Critical => "Windows would stop with it",
            Why::System => "it belongs to Windows or is a service",
            Why::Protected => "Windows protects it",
            Why::Security => "it keeps this PC secure",
            Why::AntiCheat => "a game's anti-cheat needs it",
            Why::Shell => "it draws your desktop",
            Why::Frames => "the windows of all Store apps would go with it",
            Why::Tiddy => "it is part of Tiddy",
            Why::Unknown => "Windows does not say what it is",
        }
    }
}

/// What does not change while a process lives.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Facts {
    /// The program's full path, or empty if Windows would not say.
    pub path: String,
    /// The program's file name, in lower case.
    pub program: String,
    /// What the program calls itself.
    pub name: String,
    /// Who the program says made it.
    pub maker: String,
    /// Why it is never ended, if so.
    pub never: Option<Why>,
    /// It is a program of Windows' own.
    pub windows: bool,
    /// It has administrator rights.
    pub elevated: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Process {
    pub key: Key,
    pub parent: u32,
    pub facts: Arc<Facts>,
    /// Its share of all processors, in percent. `None` until it has been
    /// looked at twice, or if Windows would not say.
    pub cpu: Option<f32>,
    /// The memory only it uses, in bytes.
    pub memory: Option<u64>,
    /// What it reads and writes in a second, in bytes: files, and
    /// everything else that Windows counts as input and output.
    pub io: Option<u64>,
    /// The graphics card's busiest part for it, in percent.
    pub gpu: Option<f32>,
}

/// A window that the owner would call one: not a tool or a helper.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Window {
    pub handle: isize,
    /// The number of the process that made it. For a Store app's that is
    /// not the app's own.
    pub holder: u32,
    pub title: String,
    pub hung: bool,
    pub minimized: bool,
}

/// An app: a process, usually with a window, and the ones that belong to it.
#[derive(Debug, Clone, PartialEq)]
pub struct App {
    pub windows: Vec<Window>,
    /// The app's own process first.
    pub processes: Vec<Process>,
}

impl App {
    /// Whether it belongs to Windows or is a service, and not to the owner.
    pub fn is_system(&self) -> bool {
        let facts = &self.main().facts;
        let guarded = [
            Why::Critical,
            Why::System,
            Why::Protected,
            Why::Security,
            Why::Unknown,
        ];
        facts.windows || facts.never.is_some_and(|why| guarded.contains(&why))
    }

    pub fn main(&self) -> &Process {
        &self.processes[0]
    }

    /// The app's name; a Store app that Windows shows for it goes by its
    /// window.
    pub fn name(&self) -> &str {
        match self.windows.first() {
            Some(window) if self.main().facts.program == FRAME_HOST => &window.title,
            _ => &self.main().facts.name,
        }
    }

    pub fn hung(&self) -> bool {
        self.windows.iter().any(|window| window.hung)
    }

    /// The processes that are the app itself: the same program, and not
    /// what it has started besides.
    pub fn own(&self) -> Vec<&Process> {
        let path = &self.main().facts.path;
        let own = |one: &&Process| {
            one.key == self.main().key || (!path.is_empty() && one.facts.path == *path)
        };
        self.processes.iter().filter(own).collect()
    }

    pub fn load(&self) -> Load {
        Load::of(self.processes.iter())
    }
}

/// What a process, or several together, use.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Load {
    pub cpu: Option<f32>,
    pub memory: Option<u64>,
    pub io: Option<u64>,
    pub gpu: Option<f32>,
}

impl Load {
    /// What `processes` use together. What is known of none stays unknown.
    pub fn of<'a>(processes: impl Iterator<Item = &'a Process>) -> Self {
        fn add<T: std::ops::Add<Output = T>>(sum: &mut Option<T>, more: Option<T>) {
            *sum = match (sum.take(), more) {
                (Some(a), Some(b)) => Some(a + b),
                (a, b) => a.or(b),
            };
        }
        let mut load = Self::default();
        for one in processes {
            add(&mut load.cpu, one.cpu);
            add(&mut load.memory, one.memory);
            add(&mut load.io, one.io);
            add(&mut load.gpu, one.gpu);
        }
        load.gpu = load.gpu.map(|gpu| gpu.min(100.0));
        load
    }
}

/// What the whole PC uses.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Totals {
    pub cpu: Option<f32>,
    /// In use, and there is, in bytes.
    pub memory: (u64, u64),
    pub gpu: Option<f32>,
    /// The graphics card's own memory: in use, and there is.
    pub gpu_memory: Option<(u64, u64)>,
}

/// Everything that is running, at one moment.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct View {
    pub apps: Vec<App>,
    /// The same for what has no window.
    pub background: Vec<App>,
    pub totals: Totals,
    /// The moment, in the units of [`Key::born`].
    pub at: u64,
}

impl View {
    /// Every app, with a window and without.
    pub fn all(&self) -> impl Iterator<Item = &App> {
        self.apps.iter().chain(&self.background)
    }

    pub fn processes(&self) -> impl Iterator<Item = &Process> {
        self.all().flat_map(|app| &app.processes)
    }

    pub fn process(&self, key: Key) -> Option<&Process> {
        self.processes().find(|one| one.key == key)
    }

    /// The app that process number `id` belongs to.
    pub fn app_of(&self, id: u32) -> Option<&App> {
        self.all()
            .find(|app| app.processes.iter().any(|one| one.key.id == id))
    }
}

/// The Windows program that Store apps' windows sit in.
pub const FRAME_HOST: &str = "applicationframehost.exe";

/// Programs that start others without those being a part of them.
const STARTERS: [&str; 7] = [
    "explorer.exe",
    "svchost.exe",
    "services.exe",
    "sihost.exe",
    "userinit.exe",
    "winlogon.exe",
    "taskeng.exe",
];

/// A process's parent, if that is still the process that started it: a
/// parent younger than its child has only been given the number since.
fn parent_of<'a>(all: &HashMap<u32, &'a Process>, child: &Process) -> Option<&'a Process> {
    let parent = *all.get(&child.parent)?;
    let first = parent.key.born != 0 && parent.key.born <= child.key.born;
    (parent.key.id != child.key.id && first).then_some(parent)
}

/// Sorts the processes into apps: those with a window, and the rest.
/// `windows` gives each window with the number of its process.
pub fn group(processes: Vec<Process>, windows: Vec<(u32, Window)>) -> (Vec<App>, Vec<App>) {
    let all: HashMap<u32, &Process> = processes.iter().map(|one| (one.key.id, one)).collect();
    let windowed: HashSet<u32> = windows.iter().map(|(id, _)| *id).collect();
    // The process each one belongs to.
    let root = |one: &Process| {
        let mut at = *all.get(&one.key.id)?;
        // A ring of reused numbers cannot go on for ever.
        for _ in 0..32 {
            let Some(parent) = parent_of(&all, at) else {
                break;
            };
            let same = !at.facts.path.is_empty() && parent.facts.path == at.facts.path;
            let apart =
                parent.facts.never.is_some() || STARTERS.contains(&parent.facts.program.as_str());
            if !same && (apart || windowed.contains(&at.key.id)) {
                break;
            }
            at = parent;
        }
        Some(at.key.id)
    };
    let roots: HashMap<u32, u32> = processes
        .iter()
        .filter_map(|one| Some((one.key.id, root(one)?)))
        .collect();
    let mut apps: Vec<App> = Vec::new();
    let mut places: HashMap<u32, usize> = HashMap::new();
    let mut place = |id: u32, apps: &mut Vec<App>| {
        let root = roots.get(&id).copied().unwrap_or(id);
        let place = *places.entry(root).or_insert_with(|| {
            apps.push(App {
                windows: Vec::new(),
                processes: Vec::new(),
            });
            apps.len() - 1
        });
        (root, place)
    };
    for (id, window) in windows {
        if roots.contains_key(&id) {
            let (_, at) = place(id, &mut apps);
            apps[at].windows.push(window);
        }
    }
    for one in processes {
        let (root, at) = place(one.key.id, &mut apps);
        let own = &mut apps[at].processes;
        own.insert(if one.key.id == root { 0 } else { own.len() }, one);
    }
    apps.into_iter().partition(|app| !app.windows.is_empty())
}

/// `key` and everything that it started, directly or through others, the
/// first first. Only what is certain counts: see [`parent_of`].
pub fn tree(view: &View, key: Key) -> Vec<Process> {
    let all: HashMap<u32, &Process> = view.processes().map(|one| (one.key.id, one)).collect();
    let Some(first) = view.process(key) else {
        return Vec::new();
    };
    let mut found = vec![first.clone()];
    let mut at = 0;
    while at < found.len() {
        let above = found[at].key;
        let mut below: Vec<&Process> = view
            .processes()
            .filter(|one| parent_of(&all, one).is_some_and(|parent| parent.key == above))
            .filter(|one| !found.iter().any(|known| known.key == one.key))
            .collect();
        below.sort_by_key(|one| one.key);
        found.extend(below.into_iter().cloned());
        at += 1;
    }
    found
}

/// Programs that keep a PC secure, for those that Windows does not guard.
const SECURITY: [&str; 9] = [
    "msmpeng.exe",
    "nissrv.exe",
    "mpdefendercoreservice.exe",
    "securityhealthservice.exe",
    "securityhealthsystray.exe",
    "smartscreen.exe",
    "mbamservice.exe",
    "mbam.exe",
    "mbamtray.exe",
];

/// Programs of the anti-cheats games use, by how their names begin.
const ANTI_CHEAT: [&str; 11] = [
    "easyanticheat",
    "eaanticheat",
    "beservice",
    "bedaisy",
    "vgc.exe",
    "vgtray.exe",
    "faceit",
    "randgrid",
    "gamemon",
    "xhunter",
    "sguard",
];

/// The folders they are kept in.
const ANTI_CHEAT_FOLDERS: [&str; 5] = [
    r"\easyanticheat",
    r"\battleye\",
    r"\riot vanguard\",
    r"\faceit ac\",
    r"\anticheatexpert\",
];

/// RustyFiles draws the desktop where it is Windows' shell, and has a
/// program that watches over it.
const SHELLS: [&str; 2] = ["rustyfiles.exe", "rustyfiles-shellguard.exe"];

const OWN: [&str; 2] = ["tiddy.exe", "tiddy-helper.exe"];

/// Why a program is never ended, going by what it is. This only ever adds
/// to what Windows says of a process: a name can be anyone's, so it is
/// never a reason to end something.
pub fn never_by_program(path: &str, program: &str) -> Option<Why> {
    let path = path.to_lowercase();
    if OWN.contains(&program) {
        Some(Why::Tiddy)
    } else if SHELLS.contains(&program) {
        Some(Why::Shell)
    } else if program == FRAME_HOST {
        Some(Why::Frames)
    } else if SECURITY.contains(&program) {
        Some(Why::Security)
    } else if ANTI_CHEAT.iter().any(|name| program.starts_with(name))
        || ANTI_CHEAT_FOLDERS
            .iter()
            .any(|folder| path.contains(folder))
    {
        Some(Why::AntiCheat)
    } else {
        None
    }
}

/// What the list is sorted by.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Sort {
    Name,
    Cpu,
    #[default]
    Memory,
    Gpu,
    Io,
    /// How long it has been running.
    Age,
}

impl Sort {
    pub const ALL: [Sort; 6] = [
        Sort::Name,
        Sort::Cpu,
        Sort::Memory,
        Sort::Gpu,
        Sort::Io,
        Sort::Age,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Sort::Name => "Name",
            Sort::Cpu => "CPU",
            Sort::Memory => "Memory",
            Sort::Gpu => "GPU",
            Sort::Io => "Disk and I/O",
            Sort::Age => "Running for",
        }
    }

    pub fn next(self) -> Self {
        let at = Self::ALL.iter().position(|one| *one == self).unwrap_or(0);
        Self::ALL[(at + 1) % Self::ALL.len()]
    }
}

/// Which of two rows comes first. The most comes first, and the first
/// letter; `turned` is the other way round. What is not known comes last,
/// either way round.
pub fn order(
    sort: Sort,
    turned: bool,
    a: (&str, &Load, u64),
    b: (&str, &Load, u64),
) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    fn most<T: PartialOrd>(a: Option<T>, b: Option<T>, turned: bool) -> Ordering {
        // What is not a number is not known either. Sorting must never meet
        // one: it would end Tiddy.
        let number = |one: &T| one.partial_cmp(one).is_some();
        match (a.filter(number), b.filter(number)) {
            (Some(a), Some(b)) => {
                let order = b.partial_cmp(&a).unwrap_or(Ordering::Equal);
                if turned { order.reverse() } else { order }
            }
            (a, b) => b.is_some().cmp(&a.is_some()),
        }
    }
    let by_name = || a.0.to_lowercase().cmp(&b.0.to_lowercase());
    let known = |born: u64| (born != 0).then_some(u64::MAX - born);
    let first = match sort {
        Sort::Name if turned => by_name().reverse(),
        Sort::Name => by_name(),
        Sort::Cpu => most(a.1.cpu, b.1.cpu, turned),
        Sort::Memory => most(a.1.memory, b.1.memory, turned),
        Sort::Gpu => most(a.1.gpu, b.1.gpu, turned),
        Sort::Io => most(a.1.io, b.1.io, turned),
        Sort::Age => most(known(a.2), known(b.2), turned),
    };
    first.then_with(by_name).then(a.2.cmp(&b.2))
}

/// A size in memory, as in "312 MB" and "1.4 GB".
pub fn size(bytes: u64) -> String {
    let mb = bytes as f64 / 1_048_576.0;
    if mb >= 1000.0 {
        format!("{:.1} GB", mb / 1024.0)
    } else if mb >= 10.0 {
        format!("{mb:.0} MB")
    } else {
        format!("{mb:.1} MB")
    }
}

/// A share in percent. A little is still not nothing.
pub fn percent(share: f32) -> String {
    match share {
        s if s < 0.05 => "0%".to_owned(),
        s if s < 10.0 => format!("{s:.1}%"),
        s => format!("{s:.0}%"),
    }
}

/// How long something has been running, from its start to `now`.
pub fn age(born: u64, now: u64) -> String {
    let minutes = now.saturating_sub(born) / 600_000_000;
    match (born, minutes) {
        (0, _) => String::new(),
        (_, 0) => "< 1 min".to_owned(),
        (_, m) if m < 60 => format!("{m} min"),
        (_, m) if m < 48 * 60 => format!("{} h {} min", m / 60, m % 60),
        (_, m) => format!("{} days", m / 1440),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn one(id: u32, parent: u32, born: u64, path: &str) -> Process {
        let program = path.rsplit('\\').next().unwrap_or_default().to_lowercase();
        Process {
            key: Key { id, born },
            parent,
            facts: Arc::new(Facts {
                never: never_by_program(path, &program),
                name: program.clone(),
                path: path.to_owned(),
                program,
                ..Facts::default()
            }),
            cpu: Some(1.0),
            memory: Some(u64::from(id)),
            io: None,
            gpu: None,
        }
    }

    fn window(handle: isize) -> Window {
        Window {
            handle,
            title: format!("window {handle}"),
            hung: false,
            minimized: false,
            holder: 0,
        }
    }

    fn alone(processes: Vec<Process>) -> Vec<App> {
        processes
            .into_iter()
            .map(|one| App {
                windows: Vec::new(),
                processes: vec![one],
            })
            .collect()
    }

    fn mains(apps: &[App]) -> Vec<u32> {
        apps.iter().map(|app| app.main().key.id).collect()
    }

    fn ids(processes: &[Process]) -> Vec<u32> {
        processes.iter().map(|one| one.key.id).collect()
    }

    #[test]
    fn a_browser_is_one_app_with_its_windows_and_processes() {
        let all = vec![
            one(1, 0, 1, r"C:\Windows\explorer.exe"),
            one(11, 10, 6, r"C:\b\brave.exe"),
            one(10, 1, 5, r"C:\b\brave.exe"),
            one(12, 10, 7, r"C:\b\crash.exe"),
            one(20, 1, 8, r"C:\t\tray.exe"),
        ];
        let (apps, rest) = group(all, vec![(10, window(1)), (10, window(2))]);
        assert_eq!(apps.len(), 1);
        assert_eq!(ids(&apps[0].processes), [10, 11, 12]);
        assert_eq!(apps[0].windows.len(), 2);
        // The program beside it is not the browser itself.
        assert_eq!(apps[0].own().len(), 2);
        assert_eq!(mains(&rest), [1, 20]);
    }

    #[test]
    fn a_game_is_not_part_of_the_launcher_that_started_it() {
        let all = vec![
            one(10, 1, 5, r"C:\s\steam.exe"),
            one(11, 10, 6, r"C:\s\web.exe"),
            one(12, 10, 7, r"C:\g\game.exe"),
            one(13, 12, 8, r"C:\g\crash.exe"),
        ];
        let (apps, rest) = group(all, vec![(12, window(1)), (10, window(2))]);
        assert_eq!(ids(&apps[0].processes), [12, 13]);
        assert_eq!(ids(&apps[1].processes), [10, 11]);
        assert!(rest.is_empty());
    }

    #[test]
    fn what_tiddy_or_the_desktop_started_is_not_part_of_them() {
        let all = vec![
            one(1, 0, 1, r"C:\r\rustyfiles.exe"),
            one(2, 1, 2, r"C:\p\tiddy.exe"),
            one(3, 2, 3, r"C:\n\notes.exe"),
        ];
        let (apps, rest) = group(all, vec![(1, window(1))]);
        assert_eq!(ids(&apps[0].processes), [1]);
        assert_eq!(mains(&rest), [2, 3]);
    }

    #[test]
    fn a_reused_number_does_not_make_a_parent() {
        // 10 is younger than its "child": it only has the number of the
        // process that started 11.
        let all = vec![
            one(10, 1, 50, r"C:\a\new.exe"),
            one(11, 10, 6, r"C:\b\old.exe"),
        ];
        let (apps, rest) = group(all.clone(), vec![(10, window(1))]);
        assert_eq!(ids(&apps[0].processes), [10]);
        assert_eq!(mains(&rest), [11]);
        let view = View {
            background: alone(all),
            ..View::default()
        };
        assert_eq!(ids(&tree(&view, Key { id: 10, born: 50 })), [10]);
        // The number alone does not name a process either.
        assert!(tree(&view, Key { id: 10, born: 49 }).is_empty());
    }

    #[test]
    fn numbers_in_a_ring_come_to_an_end() {
        let all = vec![one(1, 2, 5, r"C:\a\a.exe"), one(2, 1, 5, r"C:\a\a.exe")];
        let (apps, rest) = group(all.clone(), vec![(1, window(1))]);
        assert_eq!(
            apps.iter()
                .chain(&rest)
                .map(|app| app.processes.len())
                .sum::<usize>(),
            2
        );
        let view = View {
            background: alone(all),
            ..View::default()
        };
        assert_eq!(tree(&view, Key { id: 1, born: 5 }).len(), 2);
    }

    #[test]
    fn a_tree_is_everything_below_and_nothing_beside() {
        let view = View {
            background: alone(vec![
                one(1, 0, 1, r"C:\a\shell.exe"),
                one(2, 1, 2, r"C:\a\a.exe"),
                one(3, 2, 3, r"C:\a\b.exe"),
                one(4, 3, 4, r"C:\a\c.exe"),
                one(5, 1, 5, r"C:\a\d.exe"),
            ]),
            ..View::default()
        };
        assert_eq!(ids(&tree(&view, Key { id: 2, born: 2 })), [2, 3, 4]);
    }

    #[test]
    fn the_programs_that_must_run_are_known() {
        let why = |path: &str| {
            let program = path.rsplit('\\').next().unwrap_or_default().to_lowercase();
            never_by_program(path, &program)
        };
        assert_eq!(why(r"C:\Program Files\Tiddy\tiddy.exe"), Some(Why::Tiddy));
        assert_eq!(why(r"C:\x\rustyfiles.exe"), Some(Why::Shell));
        assert_eq!(why(r"C:\x\MsMpEng.exe"), Some(Why::Security));
        assert_eq!(
            why(r"C:\Windows\System32\ApplicationFrameHost.exe"),
            Some(Why::Frames)
        );
        assert_eq!(why(r"C:\x\EasyAntiCheat_EOS.exe"), Some(Why::AntiCheat));
        assert_eq!(
            why(r"C:\Common Files\BattlEye\anything.exe"),
            Some(Why::AntiCheat)
        );
        assert_eq!(why(r"C:\x\notepad.exe"), None);
    }

    #[test]
    fn what_is_not_known_sorts_last_both_ways() {
        let load = |cpu| Load {
            cpu,
            ..Load::default()
        };
        let (much, little, unknown) = (load(Some(9.0)), load(Some(1.0)), load(None));
        for turned in [false, true] {
            let mut rows = [("u", &unknown, 1), ("l", &little, 1), ("m", &much, 1)];
            rows.sort_by(|a, b| order(Sort::Cpu, turned, *a, *b));
            assert_eq!(
                rows.map(|row| row.0),
                if turned {
                    ["l", "m", "u"]
                } else {
                    ["m", "l", "u"]
                }
            );
        }
        // The one that has run longest first.
        let mut rows = [("new", &much, 90), ("old", &much, 5), ("?", &much, 0)];
        rows.sort_by(|a, b| order(Sort::Age, false, *a, *b));
        assert_eq!(rows.map(|row| row.0), ["old", "new", "?"]);
    }

    #[test]
    fn several_together_add_up_and_the_unknown_stays_unknown() {
        let mut a = one(1, 0, 1, r"C:\a.exe");
        a.gpu = Some(80.0);
        let mut b = one(2, 0, 1, r"C:\a.exe");
        b.gpu = Some(70.0);
        let load = Load::of([a, b].iter());
        assert_eq!((load.cpu, load.memory), (Some(2.0), Some(3)));
        assert_eq!((load.gpu, load.io), (Some(100.0), None));
    }

    #[test]
    fn figures_are_short() {
        assert_eq!(size(312 << 20), "312 MB");
        assert_eq!(size(1434 << 20), "1.4 GB");
        assert_eq!(size(3 << 19), "1.5 MB");
        assert_eq!(
            (percent(0.01), percent(3.21), percent(41.6)),
            ("0%".into(), "3.2%".into(), "42%".into())
        );
        let minute = 600_000_000;
        assert_eq!(age(1, 1 + 30 * minute), "30 min");
        assert_eq!(age(1, 1 + 135 * minute), "2 h 15 min");
        assert_eq!(age(1, 1 + 4 * 1440 * minute), "4 days");
        assert_eq!(age(0, minute), "");
    }
}
