//! The Tasks tab: the apps that are open, what runs beside them, and what
//! they all use. Closing asks an app, as its own close button does; ending
//! is a choice of its own that shows what it does first.
//!
//! The thread that looks at the processes is there only while the tab is
//! on screen, and nothing of what it found is kept after that.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Vec2};

use super::hit::{Hit, Target};
use super::panel::{self, DesktopRow, Frame, lerp_color, row_edge};
use super::state::Phase;
use super::{DesktopAction, PillApp};
use crate::model::{App as Tile, Game, LaunchSpec};
use crate::pad::Nav;
use crate::peek::window;
use crate::settings::Settings;
use crate::tasks::act::{self, Chosen, Closing, Launch, Order};
use crate::tasks::prepare::{self, Entry, List, Lists, Stays};
use crate::tasks::reopen::{self, Came, Closed, Known, Seen};
use crate::tasks::service::Service;
use crate::tasks::{self, App, Key, Load, Process, Sort, View, Why};
use crate::ui::screens::Screen;
use crate::ui::theme::{radius, type_size};
use crate::ui::widgets::{self as w, Weight};
use crate::{launch, usage};

const ROW: f32 = 38.0;
const STEP: f32 = 42.0;
/// Where the rows begin, below the tab's name and the columns' names.
const TOP: f32 = 58.0;
/// The most rows shown at once; a longer list scrolls.
const ROOM: usize = 9;
/// Where each column of figures ends, from the end of a row.
const COLUMNS: [(Sort, &str, f32); 5] = [
    (Sort::Cpu, "CPU", 326.0),
    (Sort::Memory, "Memory", 250.0),
    (Sort::Gpu, "GPU", 194.0),
    (Sort::Io, "I/O", 118.0),
    (Sort::Age, "Running", 40.0),
];
/// How much of a row's end the figures and the close button take.
const FIGURES: f32 = 384.0;

/// Places among the tab's targets that are not rows.
const PAGES: usize = usize::MAX - 8;
const PAUSE: usize = usize::MAX - 9;
const HEADS: usize = usize::MAX - 24;
/// The names of the lists on the Prepare page, and its button.
const LISTS: usize = usize::MAX - 12;
const GO: usize = usize::MAX - 13;
/// The most apps a sheet names before it says how many more there are.
const NAMED: usize = 10;

/// Something needs a look: a program that does not respond.
pub(super) const AMBER: Color32 = Color32::from_rgb(240, 180, 70);
/// What cannot be taken back.
const RED: Color32 = Color32::from_rgb(236, 92, 92);

/// How many numbers of processes a sheet lists before it says how many
/// more there are.
const LISTED: usize = 150;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Page {
    #[default]
    Apps,
    Background,
    /// Choosing apps to close together before a game.
    Prepare,
    Overview,
}

impl Page {
    const ALL: [Page; 4] = [Page::Apps, Page::Background, Page::Prepare, Page::Overview];

    fn title(self) -> &'static str {
        match self {
            Page::Apps => "Apps",
            Page::Background => "Background",
            Page::Prepare => "Prepare",
            Page::Overview => "Overview",
        }
    }
}

/// What a row stands for. It stays the same while the list moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Id {
    App(Key),
    /// A window of an app.
    Window(Key, isize),
    /// A process of an app.
    Process(Key, Key),
    /// Opens and closes the list of what belongs to Windows.
    System,
    /// An app of the owner's lists that is not running, by its place among
    /// those: first the list in use, then the protected ones.
    Absent(usize),
    /// An app that Tiddy closed, by its place among those.
    Closed(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Spot {
    /// The names of the pages.
    Pages,
    /// The names of the lists, on the Prepare page.
    Lists,
    Row(Id),
    /// The button that closes what is chosen, on the Prepare page.
    Go,
}

#[derive(Debug, Clone, PartialEq)]
struct Row {
    id: Id,
    name: String,
    note: String,
    /// The program whose icon it has.
    icon: PathBuf,
    load: Load,
    born: u64,
    hung: bool,
    /// Whether what it holds is shown, if it holds anything.
    open: Option<bool>,
    /// Whether it is chosen, where it can be.
    tick: Option<bool>,
}

/// Something the menu of a row offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Choice {
    Switch(isize),
    Minimize(isize),
    Restore(isize),
    CloseWindow(isize),
    Close,
    Restart,
    End,
    EndTree,
    Location,
    Properties,
    CopyId,
    CopyPath,
    Pin,
    Protect,
    Unprotect,
    /// Takes an app off the list of what Tiddy closed.
    Forget,
    /// Leaves an app out of Home's row of open apps, or not any more.
    OnHome,
    /// From that row to the app on this tab.
    ShowInTasks,
}

struct Menu {
    id: Id,
    /// The program of an entry that Tiddy closed: its place in the list can
    /// go to another one while the menu is open.
    closed: Option<String>,
    rows: Vec<(Choice, String)>,
    focus: usize,
    at: Pos2,
}

/// A sheet over the list: what is about to happen, or what a program is.
struct Sheet {
    title: String,
    text: String,
    /// What it does on yes, to whom. Without one it only tells.
    order: Option<(String, Order)>,
    yes: &'static str,
    /// The focus is on the button that does it, and not on Cancel.
    on_yes: bool,
}

/// What the recovery page offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    Return,
    Close,
    End,
    Restart,
    TaskManager,
}

/// The app that was in front when the recovery shortcut was pressed.
struct Recovery {
    window: isize,
    /// The process that made the window, and the one whose app is in it.
    holder: u32,
    process: u32,
    /// The process itself, once it has been seen: its number alone could
    /// go to another one later.
    key: Option<Key>,
    name: String,
    path: String,
    focus: usize,
    /// Ending it waits for its second press.
    asked: bool,
}

type Said = (Option<Key>, String, bool);
/// What came of opening each of several apps again.
pub(super) type Reopened = Vec<(Closed, Came)>;

pub(super) struct TasksTab {
    service: Option<Service>,
    /// It looks for Home's row of open apps, and not for this tab.
    pub(super) home: bool,
    /// The app to begin on, when Home's row leads here.
    lead: Option<Key>,
    pub(super) view: Option<View>,
    /// A newer view, kept back while a menu or a sheet is open.
    next: Option<View>,
    page: Page,
    pub(super) query: String,
    sort: Sort,
    turned: bool,
    paused: bool,
    focus: Spot,
    rows: Vec<Row>,
    first: usize,
    /// The wheel moved the list last, not the focus.
    free: bool,
    /// The apps whose windows and processes are shown.
    opened: HashSet<Key>,
    system: bool,
    menu: Option<Menu>,
    sheet: Option<Sheet>,
    recovery: Option<Recovery>,
    /// What came of the orders given.
    done: (Sender<Said>, Receiver<Said>),
    /// The apps with an order under way, and what it is.
    pub(super) busy: HashMap<Key, &'static str>,
    /// The apps Tiddy knows how to start, by their program, and how many
    /// there were when that was worked out.
    pub(super) known: Known,
    known_of: Option<usize>,
    known_news: Option<Receiver<Known>>,
    /// The apps Tiddy has closed since it started, the last one first.
    closed: Vec<Closed>,
    closed_news: (Sender<Vec<Closed>>, Receiver<Vec<Closed>>),
    /// The Prepare page shows those instead of the lists.
    reopening: bool,
    /// Some of them are being opened, and what came of it.
    pub(super) opening: bool,
    pub(super) came: (Sender<Reopened>, Receiver<Reopened>),
    /// Where the rows' close buttons were last drawn.
    closes: Vec<(Id, Rect)>,
    /// The owner's lists for the Prepare page, once they have been read.
    lists: Option<Lists>,
    /// The apps that are games, or fill the screen as one.
    pub(super) games: HashSet<Key>,
}

impl Default for TasksTab {
    fn default() -> Self {
        Self {
            service: None,
            home: false,
            lead: None,
            view: None,
            next: None,
            page: Page::Apps,
            query: String::new(),
            sort: Sort::Memory,
            turned: false,
            paused: false,
            focus: Spot::Pages,
            rows: Vec::new(),
            first: 0,
            free: false,
            opened: HashSet::new(),
            system: false,
            menu: None,
            sheet: None,
            recovery: None,
            done: channel(),
            busy: HashMap::new(),
            known: HashMap::new(),
            known_of: None,
            known_news: None,
            closed: Vec::new(),
            closed_news: channel(),
            reopening: false,
            opening: false,
            came: channel(),
            closes: Vec::new(),
            lists: None,
            games: HashSet::new(),
        }
    }
}

impl TasksTab {
    /// A menu or a sheet has the input to itself.
    pub(super) fn covered(&self) -> bool {
        self.menu.is_some() || self.sheet.is_some()
    }

    /// Whether the panel stays when the pointer leaves it.
    pub(super) fn holds(&self) -> bool {
        self.covered() || self.recovery.is_some()
    }

    /// Whether typing searches the list.
    pub(super) fn takes_text(&self) -> bool {
        !self.holds() && self.page != Page::Overview
    }

    /// Gives an app the focus, for what is done from Home's row.
    pub(super) fn focus_on(&mut self, key: Key) {
        self.focus = Spot::Row(Id::App(key));
    }

    fn searched(&mut self) {
        self.first = 0;
        self.free = false;
        self.fill();
        self.focus = self
            .rows
            .first()
            .map_or(Spot::Pages, |row| Spot::Row(row.id));
    }

    /// Puts away what lies over the list.
    pub(super) fn leave(&mut self) {
        self.menu = None;
        self.sheet = None;
        self.recovery = None;
        if !std::mem::take(&mut self.query).is_empty() {
            self.fill();
        }
    }

    pub(super) fn type_text(&mut self, typed: &str, erase: bool, limit: usize) {
        if erase {
            self.query.pop();
        }
        let room = limit.saturating_sub(self.query.chars().count());
        self.query
            .extend(typed.chars().filter(|c| !c.is_control()).take(room));
        if self.query.trim().is_empty() {
            self.query.clear();
        }
        self.searched();
    }

    fn row(&self) -> Option<&Row> {
        match self.focus {
            Spot::Row(id) => self.rows.iter().find(|row| row.id == id),
            _ => None,
        }
    }

    /// Marks the apps that `order` is about as having it under way, and
    /// returns them, to be let go once it is done. `key` is the app of an
    /// order for one. `None` if that one has an order under way already.
    fn mark(&mut self, key: Option<Key>, order: &Order) -> Option<Vec<Key>> {
        let (what, keys): (_, Vec<Key>) = match order {
            // Whatever has the focus, it is about those chosen.
            Order::CloseAll(all) => {
                let first = |(_, closing): &(String, Closing)| Some(closing.app.first()?.key);
                ("Closing\u{2026}", all.iter().filter_map(first).collect())
            }
            Order::Close(_) => ("Closing\u{2026}", key.into_iter().collect()),
            Order::End(_) => ("Ending\u{2026}", key.into_iter().collect()),
            Order::Restart(..) => ("Restarting\u{2026}", key.into_iter().collect()),
            _ => return Some(Vec::new()),
        };
        let one = matches!(order, Order::Close(_) | Order::Restart(..));
        if one && keys.iter().any(|key| self.busy.contains_key(key)) {
            return None;
        }
        self.busy.extend(keys.iter().map(|key| (*key, what)));
        self.fill();
        Some(keys)
    }

    /// The app that the recovery page is about, while it runs.
    fn recovered(&self) -> Option<&App> {
        let key = self.recovery.as_ref()?.key?;
        self.view
            .as_ref()?
            .all()
            .find(|app| app.processes.iter().any(|one| one.key == key))
    }

    /// The app a row belongs to.
    fn app(&self, id: Id) -> Option<&App> {
        let key = match id {
            Id::App(key) | Id::Window(key, _) | Id::Process(key, _) => key,
            Id::System | Id::Absent(_) | Id::Closed(_) => return None,
        };
        self.view.as_ref()?.all().find(|app| app.main().key == key)
    }

    /// Works the rows out from the view, the search and the order.
    fn fill(&mut self) {
        let Some(view) = &self.view else { return };
        let mut rows = Vec::new();
        let query = self.query.trim().to_lowercase();
        let mut list = |apps: &mut Vec<&App>| {
            let mut apps: Vec<_> = apps
                .drain(..)
                .filter(|app| fits(app, &query))
                .map(|app| (app, app.load()))
                .collect();
            apps.sort_by(|(a, a_load), (b, b_load)| {
                let a = (a.name(), a_load, a.main().key.born);
                tasks::order(
                    self.sort,
                    self.turned,
                    a,
                    (b.name(), b_load, b.main().key.born),
                )
            });
            for (app, load) in apps {
                let key = app.main().key;
                let holds = app.windows.len() > 1 || app.processes.len() > 1;
                let open = holds.then(|| self.opened.contains(&key));
                rows.push(app_row(app, load, open, self.busy.get(&key).copied()));
                if open == Some(true) {
                    inside(app, &mut rows);
                }
            }
        };
        let page = if self.home { Page::Apps } else { self.page };
        match page {
            Page::Apps => list(&mut view.apps.iter().collect()),
            Page::Background => {
                let (system, own): (Vec<_>, Vec<_>) =
                    view.background.iter().partition(|app| app.is_system());
                list(&mut own.into_iter().collect());
                let system: Vec<_> = system.into_iter().filter(|app| fits(app, &query)).collect();
                if !system.is_empty() {
                    // A search looks there as well.
                    let open = self.system || !query.is_empty();
                    let mut under = Vec::new();
                    std::mem::swap(&mut under, &mut rows);
                    under.push(Row {
                        id: Id::System,
                        name: "Windows and services".to_owned(),
                        note: count(system.len(), "program", "programs"),
                        icon: PathBuf::new(),
                        load: Load::of(system.iter().flat_map(|app| &app.processes)),
                        born: 0,
                        hung: false,
                        open: Some(open),
                        tick: None,
                    });
                    rows = under;
                    if open {
                        let mut more = Vec::new();
                        std::mem::swap(&mut more, &mut rows);
                        self.fill_system(&system, &mut more);
                        rows = more;
                    }
                }
            }
            Page::Prepare if self.reopening => rows = self.rows_to_reopen(view, &query),
            Page::Prepare => rows = self.rows_to_prepare(view, &query),
            Page::Overview => {}
        }
        self.rows = rows;
        // What had the focus may be gone: its app is the next best.
        if let Spot::Row(id) = self.focus
            && !self.rows.iter().any(|row| row.id == id)
        {
            let app = match id {
                Id::App(key) | Id::Window(key, _) | Id::Process(key, _) => Some(Id::App(key)),
                Id::System | Id::Absent(_) | Id::Closed(_) => None,
            };
            let at = self.first.min(self.rows.len().saturating_sub(1));
            let near = self
                .rows
                .iter()
                .find(|row| Some(row.id) == app)
                .or(self.rows.get(at));
            self.focus = near.map_or(Spot::Pages, |row| Spot::Row(row.id));
        }
    }

    fn fill_system(&self, system: &[&App], rows: &mut Vec<Row>) {
        let mut apps: Vec<_> = system.iter().map(|app| (*app, app.load())).collect();
        apps.sort_by(|(a, a_load), (b, b_load)| {
            let a = (a.name(), a_load, a.main().key.born);
            tasks::order(
                self.sort,
                self.turned,
                a,
                (b.name(), b_load, b.main().key.born),
            )
        });
        for (app, load) in apps {
            let key = app.main().key;
            let open = (app.processes.len() > 1).then(|| self.opened.contains(&key));
            rows.push(app_row(app, load, open, self.busy.get(&key).copied()));
            if open == Some(true) {
                inside(app, rows);
            }
        }
    }

    fn walk(&mut self, step: isize) {
        self.free = false;
        let mut spots = vec![Spot::Pages];
        let prepares = self.page == Page::Prepare;
        spots.extend(prepares.then_some(Spot::Lists));
        spots.extend(self.rows.iter().map(|row| Spot::Row(row.id)));
        spots.extend(prepares.then_some(Spot::Go));
        let at = spots.iter().position(|spot| *spot == self.focus);
        let to = at.unwrap_or(0).saturating_add_signed(step);
        self.focus = spots[to.min(spots.len() - 1)];
    }

    /// Shows what a row holds, or puts it away. False if it holds nothing.
    fn unfold(&mut self, open: Option<bool>) -> bool {
        let Some((id, now)) = self.row().and_then(|row| Some((row.id, row.open?))) else {
            return false;
        };
        let to = open.unwrap_or(!now);
        if to == now {
            return false;
        }
        match id {
            Id::System => self.system = to,
            Id::App(key) if to => drop(self.opened.insert(key)),
            Id::App(key) => drop(self.opened.remove(&key)),
            _ => return false,
        }
        self.fill();
        true
    }

    /// How many rows the page has room for.
    fn room(&self) -> usize {
        match self.page {
            Page::Prepare => ROOM - 1,
            _ => ROOM,
        }
    }

    /// Why an app is not closed with others, if so.
    fn stays(&self, app: &App) -> Option<Stays> {
        let game = self.games.contains(&app.main().key);
        match &self.lists {
            Some(lists) => prepare::stays(app, lists, game),
            None => Some(Stays::Unknown),
        }
    }

    /// The apps that are chosen, open and may be closed.
    fn chosen(&self) -> Vec<&App> {
        let (Some(view), Some(lists)) = (&self.view, &self.lists) else {
            return Vec::new();
        };
        let on_list = |app: &App| lists.is_chosen(&prepare::identity(&app.main().facts.path));
        view.apps
            .iter()
            .filter(|app| on_list(app) && self.stays(app).is_none())
            // One that is being closed is not asked again.
            .filter(|app| !self.busy.contains_key(&app.main().key))
            .collect()
    }

    /// The apps on the owner's lists that have no window now, and whether
    /// each is there because it is protected.
    fn absent(&self) -> Vec<(&Entry, bool)> {
        let (Some(view), Some(lists)) = (&self.view, &self.lists) else {
            return Vec::new();
        };
        let here: HashSet<String> = view
            .apps
            .iter()
            .map(|app| prepare::identity(&app.main().facts.path))
            .collect();
        let chosen = lists
            .chosen()
            .iter()
            .filter(|one| !lists.is_protected(&one.program));
        chosen
            .map(|one| (one, false))
            .chain(lists.protected.iter().map(|one| (one, true)))
            .filter(|(one, _)| !here.contains(&one.program))
            .collect()
    }

    /// The Prepare page's rows: what can be chosen, then what stays open
    /// and why, then what is on the lists and not open.
    fn rows_to_prepare(&self, view: &View, query: &str) -> Vec<Row> {
        let Some(lists) = &self.lists else {
            return Vec::new();
        };
        let mut apps: Vec<_> = view
            .apps
            .iter()
            .filter(|app| fits(app, query))
            .map(|app| (app, app.load(), self.stays(app)))
            .collect();
        apps.sort_by(|(a, a_load, a_stays), (b, b_load, b_stays)| {
            a_stays.is_some().cmp(&b_stays.is_some()).then_with(|| {
                let a = (a.name(), a_load, a.main().key.born);
                let b = (b.name(), b_load, b.main().key.born);
                tasks::order(self.sort, self.turned, a, b)
            })
        });
        let mut rows = Vec::new();
        for (app, load, stays) in apps {
            let main = app.main();
            let mut row = app_row(app, load, None, self.busy.get(&main.key).copied());
            match stays {
                Some(stays) => row.note = format!("Stays open \u{b7} {}", stays.text()),
                None => row.tick = Some(lists.is_chosen(&prepare::identity(&main.facts.path))),
            }
            rows.push(row);
        }
        for (place, (entry, protected)) in self.absent().into_iter().enumerate() {
            if !entry.name.to_lowercase().contains(query) {
                continue;
            }
            rows.push(Row {
                id: Id::Absent(place),
                name: entry.name.clone(),
                note: match protected {
                    true => "Not open \u{b7} You protect it".to_owned(),
                    false => "Not open".to_owned(),
                },
                icon: PathBuf::new(),
                load: Load::default(),
                born: 0,
                hung: false,
                open: None,
                tick: (!protected).then_some(true),
            });
        }
        rows
    }

    /// The closed apps that are chosen, with how each is started.
    pub(super) fn can_reopen(&self) -> impl Iterator<Item = (&Closed, &Tile)> {
        let ticked = self.closed.iter().filter(|one| one.ticked);
        ticked.filter_map(|one| Some((one, reopen::way_to_start(&self.known, &one.seen)?)))
    }

    /// Those of them that are not open again, by what they are remembered by.
    fn to_reopen(&self) -> Vec<String> {
        let open = |one: &Closed| {
            let view = self.view.as_ref();
            view.is_some_and(|view| one.seen.is_open(view))
        };
        self.can_reopen()
            .filter(|(one, _)| !open(one))
            .map(|(one, _)| one.program())
            .collect()
    }

    /// The rows of what Tiddy closed: when, and whether it can be opened.
    fn rows_to_reopen(&self, view: &View, query: &str) -> Vec<Row> {
        let mut rows = Vec::new();
        for (place, one) in self.closed.iter().enumerate() {
            if !one.name.to_lowercase().contains(query) {
                continue;
            }
            let known = reopen::way_to_start(&self.known, &one.seen).is_some();
            let (note, tick) = if one.seen.is_open(view) {
                ("Open again".to_owned(), None)
            } else if !known {
                let why = "Tiddy does not know how to start it";
                (format!("Closed {} \u{b7} {why}", one.at), None)
            } else if self.opening && one.ticked {
                ("Opening\u{2026}".to_owned(), None)
            } else {
                (format!("Closed {}", one.at), Some(one.ticked))
            };
            rows.push(Row {
                id: Id::Closed(place),
                name: one.name.clone(),
                note,
                icon: PathBuf::from(&one.seen.path),
                load: Load::default(),
                born: 0,
                hung: false,
                open: None,
                tick,
            });
        }
        rows
    }

    /// Shows what Tiddy closed, on the Prepare page.
    pub(super) fn show_closed(&mut self) {
        self.reopening = true;
        self.query.clear();
        self.focus = Spot::Lists;
        self.show(Page::Prepare);
    }

    /// The names above the Prepare page's rows: the lists, and what Tiddy
    /// closed once there is something. Each with whether it is shown.
    fn tabs(&self) -> Vec<(Option<List>, String, bool)> {
        let list = self.lists.as_ref().map(|lists| lists.list);
        let on = |one| !self.reopening && list == Some(one);
        let mut tabs: Vec<_> = List::ALL
            .into_iter()
            .map(|one| (Some(one), one.title().to_owned(), on(one)))
            .collect();
        if self.reopening || !self.closed.is_empty() {
            let title = format!("Reopen ({})", self.closed.len());
            tabs.push((None, title, self.reopening));
        }
        tabs
    }

    /// What a row's app is remembered by, and what it is called.
    fn entry(&self, id: Id) -> Option<Entry> {
        if let Id::Absent(place) = id {
            return self.absent().get(place).map(|(one, _)| (*one).clone());
        }
        let app = self.app(id)?;
        let program = prepare::identity(&app.main().facts.path);
        let name = app.main().facts.name.clone();
        (!program.is_empty()).then_some(Entry { program, name })
    }

    fn show(&mut self, page: Page) {
        self.page = page;
        self.first = 0;
        self.free = false;
        self.fill();
    }

    fn sort_by(&mut self, sort: Sort) {
        self.turned = self.sort == sort && !self.turned;
        self.sort = sort;
        self.first = 0;
        self.fill();
    }
}

/// Whether an app is one that `query` looks for: by its name, its
/// program, a window or the number of a process.
fn fits(app: &App, query: &str) -> bool {
    let has = |text: &str| text.to_lowercase().contains(query);
    query.is_empty()
        || has(app.name())
        || app.windows.iter().any(|window| has(&window.title))
        || app.processes.iter().any(|one| {
            has(&one.facts.name) || has(&one.facts.program) || one.key.id.to_string() == query
        })
}

fn app_row(app: &App, load: Load, open: Option<bool>, busy: Option<&'static str>) -> Row {
    let main = app.main();
    let count = app.processes.len();
    let mut note = Vec::new();
    if let Some(busy) = busy {
        note.push(busy.to_owned());
    } else if app.hung() {
        note.push("Not responding".to_owned());
    }
    match &app.windows[..] {
        [] if count == 1 => note.push(format!("PID {}", main.key.id)),
        [] => {}
        [one] if one.minimized => note.push("Minimized".to_owned()),
        [one] if one.title != app.name() => note.push(one.title.clone()),
        [_] => {}
        more => note.push(format!("{} windows", more.len())),
    }
    if count > 1 {
        note.push(format!("{count} processes"));
    } else if app.windows.is_empty() && !main.facts.maker.is_empty() {
        note.push(main.facts.maker.clone());
    }
    Row {
        id: Id::App(main.key),
        name: app.name().to_owned(),
        note: note.join(" \u{b7} "),
        icon: PathBuf::from(&main.facts.path),
        load,
        born: main.key.born,
        hung: app.hung(),
        open,
        tick: None,
    }
}

/// The rows of an app's windows, and then of its processes.
fn inside(app: &App, rows: &mut Vec<Row>) {
    let key = app.main().key;
    for window in &app.windows {
        let state = match window {
            _ if window.hung => "Window, not responding",
            _ if window.minimized => "Window, minimized",
            _ => "Window",
        };
        rows.push(Row {
            id: Id::Window(key, window.handle),
            name: window.title.clone(),
            note: state.to_owned(),
            icon: PathBuf::new(),
            load: Load::default(),
            born: 0,
            hung: window.hung,
            open: None,
            tick: None,
        });
    }
    let mut processes: Vec<&Process> = app.processes.iter().collect();
    processes.sort_by_key(|one| std::cmp::Reverse(one.memory));
    for one in processes {
        rows.push(Row {
            id: Id::Process(key, one.key),
            name: one.facts.name.clone(),
            note: format!("PID {} \u{b7} {}", one.key.id, one.facts.program),
            icon: PathBuf::new(),
            load: Load::of(std::iter::once(one)),
            born: one.key.born,
            hung: false,
            open: None,
            tick: None,
        });
    }
}

/// What something uses, in words: its memory and its part of the processor.
fn uses(load: &Load) -> String {
    let mut parts = Vec::new();
    parts.extend(load.memory.map(tasks::size));
    parts.extend(load.cpu.map(|cpu| format!("{} CPU", tasks::percent(cpu))));
    match parts.is_empty() {
        true => "an unknown amount".to_owned(),
        false => parts.join(" and "),
    }
}

/// The box in front of an app that can be chosen.
fn tick_box(painter: &egui::Painter, at: Pos2, on: bool, frame: &Frame<'_>) {
    let rect = Rect::from_center_size(at, Vec2::splat(15.0));
    if !on {
        let stroke = egui::Stroke::new(1.4, frame.c(frame.theme.low));
        painter.rect_stroke(rect, 4.0, stroke, egui::StrokeKind::Inside);
        return;
    }
    painter.rect_filled(rect, 4.0, frame.c(frame.theme.ink));
    let ink = Color32::from_rgb(18, 18, 20);
    let points = [(-3.6, 0.2), (-1.0, 2.8), (3.8, -2.8)];
    let points = points.map(|(x, y)| at + Vec2::new(x, y)).to_vec();
    let stroke = egui::Stroke::new(1.8, frame.c(ink));
    painter.add(egui::Shape::line(points, stroke));
}

/// The processes of `app` that `key` stands for: all that are the app itself
/// if it is one of them. A program that `app` started, such as a game among
/// a launcher's processes, stands for itself and its like, and never for
/// what started it.
pub(super) fn concerned(app: &App, key: Key) -> Vec<&Process> {
    let own = app.own();
    if own.iter().any(|one| one.key == key) {
        return own;
    }
    let Some(first) = app.processes.iter().find(|one| one.key == key) else {
        return Vec::new();
    };
    let like = |one: &&Process| {
        one.key != key && !first.facts.path.is_empty() && one.facts.path == first.facts.path
    };
    std::iter::once(first)
        .chain(app.processes.iter().filter(like))
        .collect()
}

/// What closing the program `key` stands for asks: the windows of the app if
/// it is that, and always `window`, seen with the process beside it.
pub(super) fn closing_with(app: &App, key: Key, window: (isize, u32)) -> Closing {
    let itself = app.own().iter().any(|one| one.key == key);
    let mut asked = match itself {
        true => closing(app, None),
        false => Closing {
            app: concerned(app, key).into_iter().map(Chosen::from).collect(),
            ..Closing::default()
        },
    };
    if !asked.windows.contains(&window) {
        asked.windows.push(window);
    }
    asked
}

/// What closing an app asks: every window of it, or only `window`.
pub(super) fn closing(app: &App, window: Option<isize>) -> Closing {
    let windows = app
        .windows
        .iter()
        .filter(|one| window.is_none_or(|only| only == one.handle));
    Closing {
        windows: windows.map(|one| (one.handle, one.holder)).collect(),
        app: app.own().into_iter().map(Chosen::from).collect(),
        one_window: window.is_some() && app.windows.len() > 1,
    }
}

/// Processes by program, with every number, for a sheet.
fn listing<'a>(processes: impl Iterator<Item = &'a Process>) -> String {
    let mut programs: Vec<(&str, Vec<u32>)> = Vec::new();
    for one in processes {
        match programs
            .iter_mut()
            .find(|(program, _)| *program == one.facts.program)
        {
            Some((_, ids)) => ids.push(one.key.id),
            None => programs.push((&one.facts.program, vec![one.key.id])),
        }
    }
    let mut room = LISTED;
    let lines = programs.iter().map(|(program, ids)| {
        let shown = ids.len().min(room);
        room -= shown;
        let numbers: Vec<String> = ids[..shown].iter().map(u32::to_string).collect();
        let more = ids.len() - shown;
        let rest = if more > 0 {
            format!(" and {more} more")
        } else {
            String::new()
        };
        format!("{program} \u{b7} {}{rest}", numbers.join(", "))
    });
    lines.collect::<Vec<_>>().join("\n")
}

fn count(number: usize, one: &str, more: &str) -> String {
    if number == 1 {
        format!("1 {one}")
    } else {
        format!("{number} {more}")
    }
}

/// Whether `path` is `folder` or in it, whatever the case.
fn is_in(path: &str, folder: &Path) -> bool {
    let folder = folder
        .to_string_lossy()
        .trim_end_matches('\\')
        .to_lowercase();
    !folder.is_empty()
        && path
            .to_lowercase()
            .strip_prefix(&folder)
            .is_some_and(|rest| rest.starts_with('\\'))
}

/// The game a program belongs to.
pub(super) fn game_of<'a>(games: &'a [Game], path: &str) -> Option<&'a Game> {
    let is = |exe: &Path| exe.to_string_lossy().eq_ignore_ascii_case(path);
    let exact = games.iter().find(|game| match &game.launch {
        LaunchSpec::SteamShortcut { exe, .. } => is(exe),
        LaunchSpec::Exe { path, .. } => is(path),
        LaunchSpec::Open { target } => is(target),
        LaunchSpec::SteamApp { .. } => false,
    });
    exact.or_else(|| {
        games.iter().find(|game| {
            game.install_dir
                .as_deref()
                .is_some_and(|dir| is_in(path, dir))
        })
    })
}

/// One of the tab's two global shortcuts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Shortcut {
    Tasks,
    Recovery,
}

impl Shortcut {
    /// The chords offered, in the order Settings steps through them; after
    /// the last comes Off.
    fn choices(self) -> &'static [&'static str] {
        match self {
            Shortcut::Tasks => &["Ctrl+Shift+F10", "Ctrl+Alt+F10", "Ctrl+Shift+F9"],
            Shortcut::Recovery => &["Ctrl+Shift+F12", "Ctrl+Alt+F12", "Ctrl+Shift+F11"],
        }
    }

    fn next(self, current: &str) -> String {
        let choices = self.choices();
        let now = crate::hotkeys::canonical(current);
        match choices
            .iter()
            .position(|choice| Some(*choice) == now.as_deref())
        {
            Some(at) => choices.get(at + 1).copied().unwrap_or_default().to_owned(),
            None => choices[0].to_owned(),
        }
    }
}

/// The shortcuts to register: none while the tab is off.
pub(super) fn chords(settings: &Settings) -> [String; 2] {
    match settings.tasks {
        true => [
            settings.tasks_hotkey.clone(),
            settings.recovery_hotkey.clone(),
        ],
        false => Default::default(),
    }
}

/// How often the tab can look, in milliseconds.
const REFRESH: [(u64, &str); 4] = [
    (500, "Twice a second"),
    (1000, "Every second"),
    (2000, "Every 2 seconds"),
    (5000, "Every 5 seconds"),
];

/// How often Home's row looks for windows that came or went.
const HOME_REFRESH: Duration = Duration::from_secs(1);

impl PillApp {
    /// Has the thread there while the tab, or Home's row of open apps, is
    /// on screen, and takes what it
    /// and the orders under way have to say.
    pub(super) fn follow_tasks(&mut self, ctx: &egui::Context, now: f64) {
        while let Ok((key, text, well)) = self.tasks.done.1.try_recv() {
            if let Some(key) = key {
                self.tasks.busy.remove(&key);
            }
            if let Some(service) = &self.tasks.service {
                service.now();
            }
            // Several apps: a line for all, and one for each that did not
            // simply close, which needs more room than a toast.
            if let Some((first, rest)) = text.split_once('\n') {
                if self.browse.screen == Screen::Tasks && !self.tasks.holds() {
                    self.tasks.sheet = Some(Sheet {
                        title: first.to_owned(),
                        text: rest.to_owned(),
                        order: None,
                        yes: "Close",
                        on_yes: true,
                    });
                } else {
                    self.complain(first.to_owned(), now);
                }
            } else if well && !text.is_empty() {
                self.say(text, now);
            } else if !well {
                self.complain(text, now);
            }
            self.tasks.fill();
        }
        self.follow_closed(now);
        let open = self.shell.phase() != Phase::Closed && self.shell.wants_open();
        let on_home =
            self.browse.screen == Screen::Home && self.setup.is_none() && self.has_open_row();
        let showing = open && (self.browse.screen == Screen::Tasks || on_home);
        if !showing || self.tasks.home != on_home {
            if self.tasks.service.take().is_some() {
                // Nothing of it is kept, and the next opening starts fresh.
                self.drop_open_row();
                let tab = &mut self.tasks;
                if !showing {
                    tab.leave();
                }
                (tab.view, tab.next) = (None, None);
                tab.rows = Vec::new();
                tab.closes = Vec::new();
                tab.opened = HashSet::new();
                (tab.paused, tab.free, tab.first) = (false, false, 0);
                tab.focus = Spot::Pages;
            }
            self.tasks.home = showing && on_home;
        }
        if !showing {
            return;
        }
        if self.tasks.service.is_none() {
            let wake = ctx.clone();
            let every = Duration::from_millis(self.settings.tasks_refresh_ms.clamp(500, 10_000));
            self.tasks.service = Some(match on_home {
                true => Service::light(HOME_REFRESH, move || wake.request_repaint()),
                false => Service::start(every, move || wake.request_repaint()),
            });
            if on_home {
                self.start_open_row();
            }
            if self.tasks.lists.is_none() {
                self.tasks.lists = Some(crate::store::load(&self.data_dir, prepare::FILE));
            }
        }
        // The list of apps can still be loading when Home first opens.
        self.learn_programs(ctx);
        let tab = &mut self.tasks;
        if let Some(view) = tab
            .service
            .as_ref()
            .and_then(|service| service.news.try_iter().last())
        {
            tab.next = Some(view);
        }
        if let (Some(recovery), Some(view)) =
            (&mut tab.recovery, tab.next.as_ref().or(tab.view.as_ref()))
            && recovery.key.is_none()
            && window::process_id(recovery.window) == recovery.process
        {
            recovery.key = view
                .processes()
                .find(|one| one.key.id == recovery.process)
                .map(|one| one.key);
        }
        // The list stands still under a menu or a sheet.
        if !tab.covered()
            && let Some(view) = tab.next.take()
        {
            let front = self.win.as_ref().map_or(0, |win| win.previous_foreground());
            let front = match super::fullscreen::fills_display(front) {
                true => window::process_id(front),
                false => 0,
            };
            let games = &self.content.all_games;
            let is_game = |app: &&App| {
                game_of(games, &app.main().facts.path).is_some()
                    || app.processes.iter().any(|one| one.key.id == front)
            };
            tab.games = view
                .apps
                .iter()
                .filter(is_game)
                .map(|app| app.main().key)
                .collect();
            let fresh = tab.view.replace(view).is_none();
            tab.fill();
            if fresh {
                let lead = tab.lead.take().map(Id::App);
                let led = tab.rows.iter().position(|row| Some(row.id) == lead);
                if let Some(row) = tab.rows.get(led.unwrap_or(0)) {
                    tab.focus = Spot::Row(row.id);
                }
            }
            self.fill_open_row();
        }
    }

    /// Remembers what was closed, and what came of opening it again.
    fn follow_closed(&mut self, now: f64) {
        let known = self.tasks.known_news.as_ref();
        if let Some(known) = known.and_then(|news| news.try_recv().ok()) {
            self.tasks.known = known;
            self.tasks.known_news = None;
            self.tasks.fill();
            self.fill_open_row();
        }
        while let Ok(closed) = self.tasks.closed_news.1.try_recv() {
            for mut one in closed {
                // A game that was closed is not in the way of the next.
                if game_of(&self.content.all_games, &one.seen.path).is_some() {
                    continue;
                }
                if let Some(app) = reopen::way_to_start(&self.tasks.known, &one.seen) {
                    one.name = app.name.clone();
                }
                reopen::remember(&mut self.tasks.closed, one);
            }
            self.tasks.fill();
        }
        while let Ok(each) = self.tasks.came.1.try_recv() {
            self.tasks.opening = false;
            let open: Vec<String> = each
                .iter()
                .filter(|(_, came)| came.is_open())
                .map(|(one, _)| one.program())
                .collect();
            self.tasks
                .closed
                .retain(|one| !open.contains(&one.program()));
            self.tasks.fill();
            let each: Vec<_> = each
                .into_iter()
                .map(|(one, came)| (one.name, came))
                .collect();
            let (text, well) = reopen::say(&each);
            if !self.offer.has_come(&text, now) {
                let _ = self.tasks.done.0.send((None, text, well));
            }
        }
    }

    /// Opens the chosen ones of what Tiddy closed.
    fn reopen_chosen(&mut self, ctx: &egui::Context, now: f64) {
        if self.tasks.opening {
            return;
        }
        let programs = self.tasks.to_reopen();
        if programs.is_empty() {
            return self.say("Choose the apps to open first", now);
        }
        self.reopen(ctx, &programs);
        self.tasks.fill();
    }

    /// Works out which programs the apps in Tiddy's list start, on another
    /// thread, unless that is known.
    fn learn_programs(&mut self, ctx: &egui::Context) {
        let count = self.content.all_apps.len();
        if count == 0 || self.tasks.known_of == Some(count) {
            return;
        }
        let apps = self.content.all_apps.clone();
        self.tasks.known_of = Some(count);
        let (tell, news) = channel();
        self.tasks.known_news = Some(news);
        let wake = ctx.clone();
        crate::quiet::spawn("tiddy-tasks-apps", move || {
            crate::quiet::background_work();
            let known = reopen::learn(apps, |app| crate::admin::plan_app(app).ok());
            let _ = tell.send(known);
            wake.request_repaint();
        });
    }

    /// How Tiddy itself starts the program at `path`, if it does. Nothing
    /// is ever started from the command line of a running process.
    fn way_to_start(&self, path: &str) -> Option<Launch> {
        let data = self.data_dir.clone();
        if let Some(game) = game_of(&self.content.all_games, path).cloned() {
            return Some(Box::new(move || launch::game(&game, &data).map(drop)));
        }
        let seen = Seen {
            path: path.to_owned(),
            package: None,
        };
        let app = reopen::way_to_start(&self.tasks.known, &seen)?.clone();
        Some(Box::new(move || launch::app(&app, &data)))
    }

    /// Gives an order for `name` to a thread of its own.
    fn give(&mut self, ctx: &egui::Context, key: Option<Key>, name: String, mut order: Order) {
        let Some(marked) = self.tasks.mark(key, &order) else {
            return;
        };
        let tell = self.tasks.done.0.clone();
        let wake = ctx.clone();
        let closed = self.tasks.closed_news.0.clone();
        let rehearsal = self.launch.control.is_some();
        crate::quiet::spawn("tiddy-tasks-act", move || {
            let apps = reopen::before(&order, &name);
            let outcome = act::carry_out(&mut order, rehearsal);
            let at = crate::clock::Now::read().time_text();
            let _ = closed.send(reopen::after(apps, &outcome, &at));
            let (text, well) = order.say(&name, &outcome);
            for key in marked {
                let _ = tell.send((Some(key), String::new(), true));
            }
            let _ = tell.send((None, text, well));
            wake.request_repaint();
        });
    }

    /// Keeps the owner's lists for the Prepare page.
    fn save_lists(&mut self, now: f64) {
        self.tasks.fill();
        let Some(lists) = &self.tasks.lists else {
            return;
        };
        if let Err(error) = crate::store::save(&self.data_dir, prepare::FILE, lists) {
            self.complain(format!("The list could not be saved: {error}"), now);
        }
    }

    /// Chooses the focused app, or no longer.
    fn tick_task(&mut self, now: f64) {
        let Some(row) = self.tasks.row() else { return };
        let (id, note) = (row.id, row.note.clone());
        if row.tick.is_none() {
            return match id {
                Id::Absent(_) | Id::Closed(_) => self.open_task_menu(None),
                _ => self.say(note, now),
            };
        }
        if let Id::Closed(place) = id {
            if let Some(one) = self.tasks.closed.get_mut(place) {
                one.ticked = !one.ticked;
            }
            return self.tasks.fill();
        }
        let entry = self.tasks.entry(id);
        if let (Some(entry), Some(lists)) = (entry, &mut self.tasks.lists) {
            lists.choose(entry);
            self.save_lists(now);
        }
    }

    /// Shows one of the lists, or without one what Tiddy closed.
    fn use_list(&mut self, list: Option<List>, now: f64) {
        let turned = std::mem::replace(&mut self.tasks.reopening, list.is_none());
        if turned != self.tasks.reopening {
            // What a search leaves out would be chosen unseen.
            self.tasks.query.clear();
            self.tasks.first = 0;
            self.tasks.fill();
        }
        let Some(list) = list else { return };
        if let Some(lists) = &mut self.tasks.lists
            && lists.list != list
        {
            lists.list = list;
            self.tasks.first = 0;
            self.save_lists(now);
        }
    }

    fn protect_task(&mut self, id: Id, now: f64) {
        let entry = self.tasks.entry(id);
        let (Some(entry), Some(lists)) = (entry, &mut self.tasks.lists) else {
            return;
        };
        let name = entry.name.clone();
        let text = match lists.protect(entry) {
            true => format!("{name} is never closed with others now"),
            false => format!("{name} is no longer protected"),
        };
        self.say(text, now);
        self.save_lists(now);
    }

    /// Shows what closing the chosen apps means, before any is asked to.
    fn ask_to_close_chosen(&mut self, now: f64) {
        let apps = self.tasks.chosen();
        if apps.is_empty() {
            return self.say("Choose the apps to close first", now);
        }
        let mut text = Vec::new();
        for app in apps.iter().take(NAMED) {
            text.push(format!("\u{2022} {}   {}", app.name(), uses(&app.load())));
        }
        if apps.len() > NAMED {
            text.push(format!("and {} more", apps.len() - NAMED));
        }
        let all = Load::of(apps.iter().flat_map(|app| &app.processes));
        text.push(format!(
            "\nTogether they use {} now. Not all of that memory may become free, and a game may not run faster.",
            uses(&all)
        ));
        text.push(
            "Each is asked to close as by its own close button. One with unsaved work can ask you first, and none is forced."
                .to_owned(),
        );
        let keys: HashSet<Key> = apps.iter().map(|app| app.main().key).collect();
        let view = self.tasks.view.as_ref();
        let mut stay: Vec<&str> = view
            .into_iter()
            .flat_map(|view| &view.apps)
            .filter(|app| !keys.contains(&app.main().key))
            .filter(|app| app.main().facts.never != Some(Why::Tiddy))
            .map(App::name)
            .collect();
        let mut named = HashSet::new();
        stay.retain(|name| named.insert(*name));
        if !stay.is_empty() {
            let more = match stay.len().checked_sub(NAMED) {
                Some(more) if more > 0 => format!(" and {more} more"),
                _ => String::new(),
            };
            let names: Vec<&str> = stay.iter().take(NAMED).copied().collect();
            text.push(format!("\nStay open: {}{more}", names.join(", ")));
        }
        let order = apps
            .iter()
            .map(|app| (app.name().to_owned(), closing(app, None)))
            .collect();
        self.tasks.sheet = Some(Sheet {
            title: format!("Close {}?", count(apps.len(), "app", "apps")),
            text: text.join("\n"),
            order: Some((String::new(), Order::CloseAll(order))),
            yes: "Close Selected",
            on_yes: false,
        });
    }

    /// Asks the focused row's app, or its one window, to close.
    pub(super) fn close_task(&mut self, ctx: &egui::Context, now: f64) {
        let Some((id, app)) = self
            .tasks
            .row()
            .map(|row| row.id)
            .and_then(|id| Some((id, self.tasks.app(id)?.clone())))
        else {
            return;
        };
        let (name, key) = (app.name().to_owned(), app.main().key);
        let window = match id {
            Id::Window(_, at) => Some(at),
            _ => None,
        };
        if app.main().facts.never == Some(Why::Tiddy) {
            return self.say("Tiddy closes from the Power menu", now);
        }
        if app.windows.is_empty() {
            return self.say(
                format!("{name} has no window to close. End task ends it"),
                now,
            );
        }
        let order = Order::Close(closing(&app, window));
        // A stray click on Home's icons must not end a round.
        if self.tasks.home && self.tasks.games.contains(&key) {
            self.tasks.sheet = Some(Sheet {
                title: format!("Close {name}?"),
                text: "The game is asked to close. What it has not saved may be lost.".to_owned(),
                order: Some((name, order)),
                yes: "Close game",
                on_yes: false,
            });
            return;
        }
        if window.is_none() && app.windows.len() > 1 {
            let titles: Vec<&str> = app
                .windows
                .iter()
                .map(|window| window.title.as_str())
                .collect();
            self.tasks.sheet = Some(Sheet {
                title: format!("Close all {} windows of {name}?", app.windows.len()),
                text: titles.join("\n"),
                order: Some((name, order)),
                yes: "Close all",
                on_yes: true,
            });
            return;
        }
        self.give(ctx, Some(key), name, order);
    }

    /// Shows what ending the focused row would do, before it is done.
    pub(super) fn ask_to_end(&mut self, whole_tree: bool, now: f64) {
        let Some((id, app)) = self
            .tasks
            .row()
            .map(|row| row.id)
            .and_then(|id| Some((id, self.tasks.app(id)?.clone())))
        else {
            return;
        };
        let (first, name) = match id {
            Id::Process(_, key) => match app.processes.iter().find(|one| one.key == key) {
                Some(one) => (one.clone(), one.facts.name.clone()),
                None => return,
            },
            _ => (app.main().clone(), app.name().to_owned()),
        };
        if let Some(why) = first.facts.never {
            return self.complain(format!("Tiddy does not end {name}: {}", why.text()), now);
        }
        let all = if whole_tree {
            self.tasks
                .view
                .as_ref()
                .map(|view| tasks::tree(view, first.key))
                .unwrap_or_default()
        } else if matches!(id, Id::Process(..)) {
            vec![first.clone()]
        } else {
            app.own().into_iter().cloned().collect()
        };
        let (left, ends): (Vec<_>, Vec<_>) =
            all.into_iter().partition(|one| one.facts.never.is_some());
        let mut text = vec!["What is not saved is lost.".to_owned()];
        if first.facts.windows {
            text.push("It comes with Windows: parts of the desktop may stop working until you sign in again.".to_owned());
        }
        text.push(format!(
            "This ends {}:",
            count(ends.len(), "process", "processes")
        ));
        text.push(listing(ends.iter()));
        if !left.is_empty() {
            text.push(format!("Left alone:\n{}", listing(left.iter())));
        }
        self.tasks.sheet = Some(Sheet {
            title: if whole_tree {
                format!("End {name} and all it started?")
            } else {
                format!("End {name}?")
            },
            text: text.join("\n"),
            order: Some((name, Order::End(ends.iter().map(Chosen::from).collect()))),
            yes: if whole_tree {
                "End all of it"
            } else {
                "End task"
            },
            on_yes: false,
        });
    }

    fn about_task(&mut self) {
        let Some((id, app)) = self
            .tasks
            .row()
            .map(|row| row.id)
            .and_then(|id| Some((id, self.tasks.app(id)?)))
        else {
            return;
        };
        let one = match id {
            Id::Process(_, key) => app
                .processes
                .iter()
                .find(|one| one.key == key)
                .unwrap_or(app.main()),
            _ => app.main(),
        };
        let facts = &one.facts;
        let at = self.tasks.view.as_ref().map_or(0, |view| view.at);
        let or = |text: &str, other: &str| {
            if text.is_empty() {
                other.to_owned()
            } else {
                text.to_owned()
            }
        };
        let mut lines = vec![
            format!("Program: {}", or(&facts.path, "Windows does not say")),
            format!(
                "Made by, says its file: {}",
                or(&facts.maker, "nothing said")
            ),
            format!("Process ID: {}", one.key.id),
            format!(
                "Running for: {}",
                or(&tasks::age(one.key.born, at), "not known")
            ),
            format!(
                "Administrator rights: {}",
                if facts.elevated { "yes" } else { "no" }
            ),
        ];
        if app.processes.len() > 1 {
            lines.push(format!("Processes of the app: {}", app.processes.len()));
        }
        if let Some(why) = facts.never {
            lines.push(format!("Tiddy does not end this: {}", why.text()));
        }
        self.tasks.sheet = Some(Sheet {
            title: facts.name.clone(),
            text: lines.join("\n"),
            order: None,
            yes: "Close",
            on_yes: true,
        });
    }

    pub(super) fn open_task_menu(&mut self, at: Option<Pos2>) {
        let Some(id) = self
            .tasks
            .row()
            .map(|row| row.id)
            .filter(|id| *id != Id::System)
        else {
            return;
        };
        let place = self.tasks.rows.iter().position(|row| row.id == id);
        let drawn = self
            .hits
            .iter()
            .find(|hit| Some(hit.target) == place.map(Target::Item));
        let Some(at) = at.or(drawn.map(|hit| hit.rect.center())) else {
            return;
        };
        if matches!(id, Id::Closed(_)) {
            self.tasks.menu = Some(Menu {
                id,
                closed: match id {
                    Id::Closed(place) => self.tasks.closed.get(place).map(Closed::program),
                    _ => None,
                },
                rows: vec![(Choice::Forget, "Take off this list".to_owned())],
                focus: 0,
                at,
            });
            return;
        }
        let guards = |tab: &TasksTab| {
            let lists = tab.lists.as_ref()?;
            let entry = tab.entry(id)?;
            Some(match lists.is_protected(&entry.program) {
                true => (Choice::Unprotect, "Stop protecting".to_owned()),
                false => (Choice::Protect, "Protect from Prepare".to_owned()),
            })
        };
        let guard = guards(&self.tasks);
        if matches!(id, Id::Absent(_)) {
            let rows = guard.into_iter().collect();
            self.tasks.menu = Some(Menu {
                id,
                closed: None,
                rows,
                focus: 0,
                at,
            });
            return;
        }
        let Some(app) = self.tasks.app(id) else {
            return;
        };
        let path = app.main().facts.path.clone();
        let mut rows: Vec<(Choice, String)> = Vec::new();
        let window = match id {
            Id::Window(_, at) => app.windows.iter().find(|window| window.handle == at),
            Id::App(_) => app.windows.first(),
            _ => None,
        };
        let own = app.main().facts.never == Some(Why::Tiddy);
        if let Some(window) = window.filter(|_| !own) {
            let at = window.handle;
            rows.push((Choice::Switch(at), "Switch to".to_owned()));
            rows.push(if window.minimized {
                (Choice::Restore(at), "Restore".to_owned())
            } else {
                (Choice::Minimize(at), "Minimize".to_owned())
            });
            if matches!(id, Id::Window(..)) {
                rows.push((Choice::CloseWindow(at), "Close window".to_owned()));
            }
        }
        if matches!(id, Id::App(_)) {
            match app.windows.len() {
                0 => {}
                _ if own => {}
                1 => rows.push((Choice::Close, "Close".to_owned())),
                more => rows.push((Choice::Close, format!("Close all {more} windows\u{2026}"))),
            }
            if app.main().facts.never.is_none()
                && !app.windows.is_empty()
                && self.way_to_start(&path).is_some()
            {
                rows.push((Choice::Restart, "Restart".to_owned()));
            }
        }
        if !matches!(id, Id::Window(..)) {
            rows.push((Choice::End, "End task\u{2026}".to_owned()));
            rows.push((Choice::EndTree, "End process tree\u{2026}".to_owned()));
            if !path.is_empty() {
                rows.push((Choice::Location, "Open file location".to_owned()));
            }
            rows.push((Choice::Properties, "Properties".to_owned()));
            rows.push((Choice::CopyId, "Copy process ID".to_owned()));
            if !path.is_empty() {
                rows.push((Choice::CopyPath, "Copy program path".to_owned()));
            }
        }
        let known = self.tasks.known.get(&path.to_lowercase());
        if matches!(id, Id::App(_))
            && known.is_some_and(|app| !self.content.apps.iter().any(|pin| pin.id == app.id))
        {
            rows.push((Choice::Pin, "Pin to Home".to_owned()));
        }
        if matches!(id, Id::App(_)) && !app.is_system() && !own {
            rows.extend(guard);
        }
        let program = prepare::identity(&path);
        if matches!(id, Id::App(_)) && !own && !program.is_empty() && self.has_open_row() {
            let left_out = &self.settings.open_left_out;
            let left_out = left_out.iter().any(|one| one.program == program);
            let title = if left_out {
                "Show on Home"
            } else {
                "Leave off Home"
            };
            rows.push((Choice::OnHome, title.to_owned()));
        }
        if self.tasks.home {
            // The short menu: the rest is on the Tasks tab.
            let rare = [
                Choice::EndTree,
                Choice::CopyId,
                Choice::CopyPath,
                Choice::Protect,
                Choice::Unprotect,
            ];
            rows.retain(|(choice, _)| !rare.contains(choice));
            rows.push((Choice::ShowInTasks, "Show in Tasks".to_owned()));
        }
        self.tasks.menu = Some(Menu {
            id,
            closed: None,
            rows,
            focus: 0,
            at,
        });
    }

    fn choose_task(&mut self, ctx: &egui::Context, now: f64) {
        let Some(menu) = self.tasks.menu.take() else {
            return;
        };
        let Some((choice, _)) = menu.rows.get(menu.focus) else {
            return;
        };
        self.tasks.focus = Spot::Row(menu.id);
        if matches!(choice, Choice::Protect | Choice::Unprotect) {
            return self.protect_task(menu.id, now);
        }
        if let (Choice::Forget, Some(program)) = (choice, &menu.closed) {
            self.tasks.closed.retain(|one| one.program() != *program);
            return self.tasks.fill();
        }
        if *choice == Choice::OnHome {
            if let Some(entry) = self.tasks.entry(menu.id) {
                self.leave_off_home(entry, now);
            }
            return;
        }
        if *choice == Choice::ShowInTasks {
            self.go(Screen::Tasks, ctx);
            self.tasks.show(Page::Apps);
            if let Id::App(key) = menu.id {
                self.tasks.lead = Some(key);
            }
            return;
        }
        let Some(app) = self.tasks.app(menu.id) else {
            return;
        };
        let (name, key) = (app.name().to_owned(), app.main().key);
        let one = match menu.id {
            Id::Process(_, key) => app
                .processes
                .iter()
                .find(|one| one.key == key)
                .unwrap_or(app.main()),
            _ => app.main(),
        };
        let (path, number) = (one.facts.path.clone(), one.key.id);
        match *choice {
            Choice::Switch(at) => self.switch_to_task(ctx, name, at),
            Choice::Minimize(at) => self.give(ctx, None, name, Order::Minimize(at)),
            Choice::Restore(at) => self.give(ctx, None, name, Order::Restore(at)),
            Choice::CloseWindow(_) | Choice::Close => self.close_task(ctx, now),
            Choice::Restart => {
                let closing = closing(app, None);
                if let Some(start) = self.way_to_start(&path) {
                    self.give(ctx, Some(key), name, Order::Restart(closing, start));
                }
            }
            Choice::End => self.ask_to_end(false, now),
            Choice::EndTree => self.ask_to_end(true, now),
            Choice::Location => self.open_location(Path::new(&path).parent(), now),
            Choice::Properties => self.about_task(),
            Choice::CopyId => self.copy(&number.to_string(), "Copied the process ID", now),
            Choice::CopyPath => self.copy(&path, "Copied the program's path", now),
            Choice::Protect
            | Choice::Unprotect
            | Choice::Forget
            | Choice::OnHome
            | Choice::ShowInTasks => {}
            Choice::Pin => {
                if let Some(app) = self.tasks.known.get(&path.to_lowercase()).cloned() {
                    usage::set_pin(&self.data_dir, &app.id, true);
                    self.say(format!("Pinned {} to Home", app.name), now);
                    self.start_loading(ctx);
                }
            }
        }
    }

    fn copy(&mut self, text: &str, said: &str, now: f64) {
        if self.launch.control.is_some() {
            return self.say("A test copy leaves the clipboard alone", now);
        }
        if crate::win::set_clipboard_text(text) {
            self.say(said, now);
        } else {
            self.complain("Another program is using the clipboard".to_owned(), now);
        }
    }

    pub(super) fn switch_to_task(&mut self, ctx: &egui::Context, name: String, at: isize) {
        self.give(ctx, None, name, Order::Switch(at));
        // The window gets the keyboard, and not the one before it.
        self.close(false);
    }

    /// One step or action on the tab.
    pub(super) fn tasks_act(&mut self, nav: Nav, ctx: &egui::Context, now: f64) {
        if self.tasks.sheet.is_some() {
            return self.act_in_task_sheet(nav, ctx);
        }
        if let Some(menu) = &mut self.tasks.menu {
            match nav {
                Nav::Up => menu.focus = menu.focus.saturating_sub(1),
                Nav::Down => menu.focus = (menu.focus + 1).min(menu.rows.len().saturating_sub(1)),
                Nav::Accept if !self.enter_repeats => self.choose_task(ctx, now),
                Nav::Back | Nav::Menu | Nav::Next | Nav::Prev => self.tasks.menu = None,
                _ => {}
            }
            return;
        }
        if self.tasks.recovery.is_some() {
            return self.act_in_recovery(nav, ctx, now);
        }
        let page = |step: usize, tab: &TasksTab| {
            let at = Page::ALL
                .iter()
                .position(|page| *page == tab.page)
                .unwrap_or(0);
            Page::ALL[(at + step) % Page::ALL.len()]
        };
        match (nav, self.tasks.focus) {
            (Nav::Back, _) if !self.tasks.query.is_empty() => {
                self.tasks.query.clear();
                self.tasks.searched();
            }
            (Nav::Back, _) => self.close(true),
            (Nav::Up, _) => self.tasks.walk(-1),
            (Nav::Down, _) => self.tasks.walk(1),
            (Nav::Search, _) => {
                if let Some(service) = &self.tasks.service {
                    service.now();
                }
            }
            (Nav::Move, _) => {
                let next = self.tasks.sort.next();
                self.tasks.sort_by(next);
                self.say(format!("Sorted by {}", next.title()), now);
            }
            (Nav::Cover, _) => self.pause_tasks(now),
            (Nav::Right | Nav::Accept, Spot::Pages) => {
                let to = page(1, &self.tasks);
                self.tasks.show(to);
            }
            (Nav::Left, Spot::Pages) => {
                let to = page(Page::ALL.len() - 1, &self.tasks);
                self.tasks.show(to);
            }
            (Nav::Left | Nav::Right | Nav::Accept, Spot::Lists) => {
                let tabs = self.tasks.tabs();
                let at = tabs.iter().position(|(.., on)| *on).unwrap_or(0);
                let step = if nav == Nav::Left { tabs.len() - 1 } else { 1 };
                self.use_list(tabs[(at + step) % tabs.len()].0, now);
            }
            (Nav::Accept, Spot::Go) if !self.enter_repeats => self.press_go(ctx, now),
            (Nav::Accept, Spot::Row(_))
                if self.tasks.page == Page::Prepare && !self.enter_repeats =>
            {
                self.tick_task(now);
            }
            (Nav::Hide, _) if self.tasks.page == Page::Prepare => self.press_go(ctx, now),
            // Nothing is ended from the page that closes several.
            (Nav::AlwaysAdmin, _) if self.tasks.page == Page::Prepare => {}
            (Nav::Right, _) => drop(self.tasks.unfold(Some(true))),
            (Nav::Left, Spot::Row(id)) => {
                if !self.tasks.unfold(Some(false))
                    && let Id::Window(key, _) | Id::Process(key, _) = id
                {
                    self.tasks.focus = Spot::Row(Id::App(key));
                }
            }
            (Nav::Accept, Spot::Row(id)) if !self.enter_repeats => {
                let window = match id {
                    Id::Window(_, at) => Some(at),
                    Id::App(_) => self
                        .tasks
                        .app(id)
                        .and_then(|app| Some(app.windows.first()?.handle)),
                    _ => None,
                };
                match (
                    id,
                    window,
                    self.tasks.app(id).map(|app| app.name().to_owned()),
                ) {
                    (_, Some(at), Some(name)) => self.switch_to_task(ctx, name, at),
                    (Id::System, ..) => drop(self.tasks.unfold(None)),
                    _ => self.open_task_menu(None),
                }
            }
            (Nav::Menu, Spot::Row(_)) => self.open_task_menu(None),
            (Nav::Hide, Spot::Row(_)) => self.close_task(ctx, now),
            (Nav::AlwaysAdmin, Spot::Row(_)) => self.ask_to_end(false, now),
            _ => {}
        }
    }

    /// The button of the Prepare page.
    fn press_go(&mut self, ctx: &egui::Context, now: f64) {
        match self.tasks.reopening {
            true => self.reopen_chosen(ctx, now),
            false => self.ask_to_close_chosen(now),
        }
    }

    fn pause_tasks(&mut self, now: f64) {
        self.tasks.paused = !self.tasks.paused;
        if let Some(service) = &self.tasks.service {
            service.pause(self.tasks.paused);
        }
        self.say(
            if self.tasks.paused {
                "The list stands still"
            } else {
                "The list follows again"
            },
            now,
        );
    }

    /// Ctrl+F: starts a search anew.
    pub(super) fn search_tasks(&mut self) {
        if self.tasks.page == Page::Overview {
            self.tasks.show(Page::Apps);
        }
        self.tasks.query.clear();
        self.tasks.searched();
    }

    pub(super) fn task_menu_key(&mut self) {
        if self.tasks.takes_text() {
            self.open_task_menu(None);
        }
    }

    fn act_in_task_sheet(&mut self, nav: Nav, ctx: &egui::Context) {
        let Some(sheet) = &mut self.tasks.sheet else {
            return;
        };
        match nav {
            Nav::Left | Nav::Right | Nav::Up | Nav::Down => {
                sheet.on_yes = sheet.order.is_none() || !sheet.on_yes;
            }
            Nav::Accept if !self.enter_repeats => {
                let sheet = self.tasks.sheet.take();
                if let Some(Sheet {
                    order: Some((name, order)),
                    on_yes: true,
                    ..
                }) = sheet
                {
                    // Only the app itself is marked: one of its processes
                    // can end without it.
                    let key = match self.tasks.focus {
                        Spot::Row(Id::App(key)) => Some(key),
                        _ => None,
                    };
                    self.give(ctx, key, name, order);
                }
            }
            Nav::Back | Nav::Next | Nav::Prev => self.tasks.sheet = None,
            _ => {}
        }
    }

    /// The pointer on the tab. `pos` is where it is on the panel.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn tasks_pointer(
        &mut self,
        ctx: &egui::Context,
        target: Option<Target>,
        pos: Option<Pos2>,
        touched: bool,
        clicked: bool,
        menu_click: bool,
        middle: bool,
        scroll: f32,
        now: f64,
    ) {
        if self.tasks.covered() || self.tasks.recovery.is_some() {
            let on_row = match target {
                Some(Target::MenuItem(index)) => Some(index),
                _ => None,
            };
            if let Some(index) = on_row.filter(|_| touched || clicked) {
                if let Some(sheet) = &mut self.tasks.sheet {
                    sheet.on_yes = index == 1 || sheet.order.is_none();
                } else if let Some(menu) = &mut self.tasks.menu {
                    menu.focus = index;
                } else if let Some(recovery) = &mut self.tasks.recovery {
                    recovery.asked &= recovery.focus == index;
                    recovery.focus = index;
                }
            }
            if on_row.is_some() && clicked {
                self.enter_repeats = false;
                self.tasks_act(Nav::Accept, ctx, now);
            } else if (clicked || menu_click)
                && target != Some(Target::PowerMenu)
                && self.tasks.covered()
            {
                self.tasks.menu = None;
                self.tasks.sheet = None;
            } else {
                return;
            }
            if !menu_click {
                return;
            }
        }
        if scroll != 0.0 {
            self.wheel -= scroll;
            let steps = (self.wheel / super::WHEEL_STEP).trunc();
            self.wheel -= steps * super::WHEEL_STEP;
            let last = self.tasks.rows.len().saturating_sub(self.tasks.room());
            self.tasks.first = self
                .tasks
                .first
                .saturating_add_signed(steps as isize)
                .min(last);
            self.tasks.free = true;
            ctx.request_repaint();
        }
        let Some(Target::Item(index)) = target else {
            return;
        };
        if let Some(page) = index.checked_sub(PAGES).and_then(|at| Page::ALL.get(at)) {
            if clicked {
                self.tasks.show(*page);
                self.tasks.focus = Spot::Pages;
            }
            return;
        }
        let tabs = self.tasks.tabs();
        if let Some((list, ..)) = index.checked_sub(LISTS).and_then(|at| tabs.get(at)) {
            if clicked {
                self.tasks.focus = Spot::Lists;
                self.use_list(*list, now);
            }
            return;
        }
        if index == GO {
            if clicked {
                self.tasks.focus = Spot::Go;
                self.press_go(ctx, now);
            }
            return;
        }
        if index == PAUSE {
            if clicked {
                self.pause_tasks(now);
            }
            return;
        }
        if let Some(sort) = index.checked_sub(HEADS).and_then(|at| Sort::ALL.get(at)) {
            if clicked {
                self.tasks.sort_by(*sort);
            }
            return;
        }
        let Some(row) = self.tasks.rows.get(index) else {
            return;
        };
        let (id, holds) = (row.id, row.open.is_some());
        if !(touched || clicked || menu_click || middle) {
            return;
        }
        self.tasks.focus = Spot::Row(id);
        let Some(pos) = pos else { return };
        let on_close = self
            .tasks
            .closes
            .iter()
            .any(|(of, rect)| *of == id && rect.contains(pos));
        let at_start = self
            .hits
            .iter()
            .any(|hit| hit.target == Target::Item(index) && pos.x < hit.rect.left() + 26.0);
        if middle && self.tasks.page == Page::Prepare {
            return;
        }
        if middle || (clicked && on_close) {
            self.close_task(ctx, now);
        } else if menu_click {
            self.open_task_menu(Some(pos));
        } else if clicked && holds && at_start {
            self.tasks.unfold(None);
        } else if clicked {
            self.enter_repeats = false;
            self.tasks_act(Nav::Accept, ctx, now);
        }
    }

    /// The keys that work on the tab, for the footer.
    pub(super) fn tasks_hints(&self) -> Vec<(&'static str, &'static str, &'static str)> {
        let (choose, close, back) = (
            ("A", "Enter", "Choose"),
            ("B", "Esc", "Close panel"),
            ("B", "Esc", "Back"),
        );
        if self.tasks.covered() {
            return vec![choose, back];
        }
        if self.tasks.recovery.is_some() {
            return vec![choose, ("B", "Esc", "Return")];
        }
        let sort = ("L3", "F3", "Sort");
        if self.tasks.page == Page::Prepare {
            let does = match self.tasks.reopening {
                true => "Reopen Selected",
                false => "Close Selected",
            };
            let go = ("X", "Del", does);
            return match self.tasks.focus {
                Spot::Row(_) => vec![
                    ("A", "Enter", "Choose"),
                    go,
                    ("\u{2261}", "Shift+F10", "More"),
                    sort,
                    close,
                ],
                Spot::Go => vec![("A", "Enter", does), close],
                Spot::Lists => vec![("D-pad", "\u{2190} \u{2192}", "List"), go, close],
                Spot::Pages => vec![("D-pad", "\u{2190} \u{2192}", "Page"), go, close],
            };
        }
        match self.tasks.row().map(|row| row.id) {
            Some(Id::App(_)) if self.tasks.page == Page::Apps => vec![
                ("A", "Enter", "Switch to"),
                ("X", "Del", "Close"),
                ("LT", "Shift+Del", "End task"),
                ("\u{2261}", "Shift+F10", "More"),
                sort,
            ],
            Some(Id::Window(..)) => vec![
                ("A", "Enter", "Switch to"),
                ("X", "Del", "Close window"),
                close,
            ],
            Some(Id::System) => vec![("A", "Enter", "Show or hide"), sort, close],
            Some(_) => vec![
                ("A", "Enter", "Options"),
                ("LT", "Shift+Del", "End task"),
                sort,
                close,
            ],
            None => vec![("D-pad", "\u{2190} \u{2192}", "Page"), close],
        }
    }

    /// What has the focus, for the control hook's report.
    pub(super) fn tasks_focused_name(&self) -> Option<String> {
        let tab = &self.tasks;
        if let Some(sheet) = &tab.sheet {
            let on = if sheet.on_yes { sheet.yes } else { "Cancel" };
            return Some(format!(
                "Sheet: {} [{on}] {}",
                sheet.title,
                sheet.text.replace('\n', " | ")
            ));
        }
        if let Some(menu) = &tab.menu {
            return Some(format!("Menu: {}", menu.rows.get(menu.focus)?.1));
        }
        if let Some(recovery) = &tab.recovery {
            let way = self.ways().get(recovery.focus).copied();
            return Some(format!(
                "Recovery: {} {way:?} asked={}",
                recovery.name, recovery.asked
            ));
        }
        let Some(row) = tab.row() else {
            return Some(match tab.focus {
                Spot::Lists => {
                    let on = tab.tabs().into_iter().find(|(.., on)| *on);
                    format!("List {}", on.map_or(String::new(), |(_, title, _)| title))
                }
                Spot::Go if tab.reopening => format!("Reopen Selected: {}", tab.to_reopen().len()),
                Spot::Go => format!("Close Selected: {}", tab.chosen().len()),
                _ => format!("Page {}", tab.page.title()),
            });
        };
        let tick = match row.tick {
            Some(true) => "[x] ",
            Some(false) => "[ ] ",
            None => "",
        };
        Some(format!(
            "{tick}{} | {} | {} rows",
            row.name,
            row.note,
            tab.rows.len()
        ))
    }

    // ----- its settings ---------------------------------------------------

    pub(super) fn tasks_rows(&self) -> Vec<(DesktopAction, DesktopRow)> {
        let works = crate::hotkeys::tasks_keys_work();
        let key = |title: &'static str, chord: &str, works: bool| {
            let shown = match crate::hotkeys::canonical(chord) {
                None => "Off".to_owned(),
                Some(chord) if works || self.launch.control.is_some() => chord,
                Some(chord) => format!("{chord}, taken by another program"),
            };
            DesktopRow {
                title: title.into(),
                on: None,
                value: Some(shown.into()),
                disabled: false,
            }
        };
        let every = REFRESH
            .iter()
            .find(|(ms, _)| *ms == self.settings.tasks_refresh_ms);
        vec![
            (
                DesktopAction::TasksKey(Shortcut::Tasks),
                key("   Open Tasks", &self.settings.tasks_hotkey, works[0]),
            ),
            (
                DesktopAction::TasksKey(Shortcut::Recovery),
                key(
                    "   When a game hangs",
                    &self.settings.recovery_hotkey,
                    works[1],
                ),
            ),
            (DesktopAction::HangNotice, self.hang_row()),
            (DesktopAction::OfferReopen, self.offer_row()),
            self.open_apps_row(),
            (
                DesktopAction::TasksRefresh,
                DesktopRow {
                    title: "   Look again".into(),
                    on: None,
                    value: Some(every.map_or("Custom", |(_, name)| name).into()),
                    disabled: false,
                },
            ),
        ]
    }

    pub(super) fn change_tasks(&mut self, action: DesktopAction, now: f64) {
        match action {
            DesktopAction::Tasks => {
                self.settings.tasks = !self.settings.tasks;
                self.browse.tasks = self.settings.tasks;
                self.apply_hang_notice();
                if self.settings.tasks {
                    self.say("Tasks has its own screen on the rail", now);
                }
            }
            DesktopAction::TasksKey(shortcut) => {
                let chord = match shortcut {
                    Shortcut::Tasks => &mut self.settings.tasks_hotkey,
                    Shortcut::Recovery => &mut self.settings.recovery_hotkey,
                };
                *chord = shortcut.next(chord);
            }
            DesktopAction::HangNotice => self.step_hang_notice(),
            DesktopAction::OfferReopen => self.settings.offer_reopen = !self.settings.offer_reopen,
            DesktopAction::OpenApps => self.settings.open_apps = self.settings.open_apps.next(),
            DesktopAction::TasksRefresh => {
                let at = REFRESH
                    .iter()
                    .position(|(ms, _)| *ms == self.settings.tasks_refresh_ms);
                self.settings.tasks_refresh_ms =
                    REFRESH[at.map_or(1, |at| (at + 1) % REFRESH.len())].0;
            }
            _ => return,
        }
        self.save_settings();
        if self.launch.control.is_none() {
            crate::hotkeys::set_tasks_keys(chords(&self.settings));
        }
    }

    // ----- the recovery page ----------------------------------------------

    /// Opens the panel on the tab, as its shortcut asks; pressed again
    /// while the tab shows, it closes.
    pub(super) fn open_on_tasks(&mut self, ctx: &egui::Context, front: Option<isize>) {
        if !self.settings.tasks {
            return;
        }
        let there = self.shell.wants_open() && self.browse.screen == Screen::Tasks;
        if there && front.is_none() && self.tasks.recovery.is_none() {
            return self.close(true);
        }
        if let Some(win) = &self.win {
            win.show_quietly();
        }
        // A test copy never takes the keyboard from the program in use.
        let real = self.launch.control.is_none();
        if !self.shell.wants_open() {
            self.open_with(ctx, real);
        } else if let Some(win) = self.win.as_ref().filter(|_| real) {
            win.take_focus();
        }
        self.go(Screen::Tasks, ctx);
        self.opened_by_hover = false;
        let own = self.win.as_ref().map_or(0, |win| win.raw());
        let Some(front) = front else { return };
        // Over a window that hangs, Windows lays a picture of its own.
        let front = tasks::read::behind(front);
        // From the panel itself, it is about what was in front before.
        let front = match front == own {
            true => self.win.as_ref().map_or(0, |win| win.previous_foreground()),
            false => front,
        };
        let (holder, process) = (window::process_id(front), tasks::read::app_in(front));
        let nothing = process == 0
            || process == std::process::id()
            || super::fullscreen::is_shell_class(&window::class_name(front));
        if nothing {
            return self.say("No app was in front", self.time);
        }
        let path = window::program_of(process);
        let program = window::file_name(&path);
        let title = window::title(front);
        let name = match game_of(&self.content.all_games, &path) {
            Some(game) => game.name.clone(),
            None if title.is_empty() => crate::profiles::program_title(&program),
            None => title,
        };
        self.tasks.recovery = Some(Recovery {
            window: front,
            holder,
            process,
            key: None,
            name,
            path,
            focus: 0,
            asked: false,
        });
    }

    fn ways(&self) -> Vec<Way> {
        let mut ways = vec![Way::Return, Way::Close, Way::End];
        let path = self
            .tasks
            .recovery
            .as_ref()
            .map_or("", |recovery| &recovery.path);
        if self.way_to_start(path).is_some() {
            ways.push(Way::Restart);
        }
        ways.push(Way::TaskManager);
        ways
    }

    fn act_in_recovery(&mut self, nav: Nav, ctx: &egui::Context, now: f64) {
        let ways = self.ways();
        let Some(recovery) = &mut self.tasks.recovery else {
            return;
        };
        let (at, name) = (recovery.window, recovery.name.clone());
        let (seen, holder) = (recovery.key, recovery.holder);
        match nav {
            Nav::Up => {
                recovery.focus = recovery.focus.saturating_sub(1);
                recovery.asked = false;
            }
            Nav::Down => {
                recovery.focus = (recovery.focus + 1).min(ways.len() - 1);
                recovery.asked = false;
            }
            Nav::Back if recovery.asked => recovery.asked = false,
            Nav::Back => self.switch_to_task(ctx, name, at),
            Nav::Accept if !self.enter_repeats => {
                let way = ways[recovery.focus.min(ways.len() - 1)];
                match way {
                    Way::Return => return self.switch_to_task(ctx, name, at),
                    Way::TaskManager if self.launch.control.is_some() => {
                        return self.say("A test copy does not open Task Manager", now);
                    }
                    Way::TaskManager => {
                        return match launch::open_task_manager() {
                            Ok(()) => self.close(false),
                            Err(error) => self.complain(error, now),
                        };
                    }
                    _ => {}
                }
                let path = recovery.path.clone();
                let app = self.tasks.recovered().cloned();
                let Some((app, seen)) = app.zip(seen) else {
                    return self.complain(format!("{name} is no longer running"), now);
                };
                let key = Some(seen);
                let closing = closing_with(&app, seen, (at, holder));
                match way {
                    Way::Close => self.give(ctx, key, name, Order::Close(closing)),
                    Way::Restart => {
                        if let Some(start) = self.way_to_start(&path) {
                            self.give(ctx, key, name, Order::Restart(closing, start));
                        }
                    }
                    Way::End => {
                        let ends = concerned(&app, seen);
                        if let Some(why) = ends.first().and_then(|first| first.facts.never) {
                            return self.complain(
                                format!("Tiddy does not end {name}: {}", why.text()),
                                now,
                            );
                        }
                        let Some(recovery) = &mut self.tasks.recovery else {
                            return;
                        };
                        if !std::mem::replace(&mut recovery.asked, true) {
                            return;
                        }
                        recovery.asked = false;
                        let ends = ends.into_iter().filter(|one| one.facts.never.is_none());
                        let ends = ends.map(Chosen::from).collect();
                        self.give(ctx, key, name, Order::End(ends));
                    }
                    Way::Return | Way::TaskManager => {}
                }
            }
            _ => {}
        }
    }

    // ----- drawing --------------------------------------------------------

    pub(super) fn draw_tasks(&mut self, frame: &Frame<'_>, card: Rect) {
        let painter = frame.clipped();
        let theme = frame.theme;
        let area = frame.area;
        let title = if self.tasks.recovery.is_some() {
            "Was in front"
        } else {
            "Tasks"
        };
        w::text(
            &painter,
            Pos2::new(area.left(), area.top() + 14.0),
            Align2::LEFT_CENTER,
            title,
            w::font(type_size::TITLE, Weight::Semibold),
            frame.c(theme.ink),
        );
        self.tasks.closes.clear();
        if self.tasks.recovery.is_some() {
            return self.draw_recovery(frame);
        }
        self.draw_task_pages(frame);
        if self.tasks.view.is_none() {
            return;
        }
        if self.tasks.page == Page::Overview {
            self.draw_overview(frame);
        } else {
            self.draw_task_list(frame);
            if self.tasks.page == Page::Prepare {
                self.draw_prepare(frame);
            } else {
                self.draw_totals(frame);
            }
        }
        self.draw_task_menu(frame, card);
        self.draw_task_sheet(frame, card);
    }

    fn draw_task_pages(&mut self, frame: &Frame<'_>) {
        let painter = frame.clipped();
        let theme = frame.theme;
        let size = Vec2::new(98.0, 30.0);
        let y = frame.area.top() + 14.0;
        let mut button =
            |right: f32, width: f32, name: &str, on: bool, focused: bool, target: usize| {
                let rect = Rect::from_min_size(
                    Pos2::new(right - width, y - size.y / 2.0),
                    Vec2::new(width, size.y),
                );
                painter.rect_filled(
                    rect,
                    radius::ROW,
                    frame.c(if on { theme.selected } else { theme.raised }),
                );
                row_edge(&painter, frame, rect, if focused { 1.0 } else { 0.0 });
                w::text(
                    &painter,
                    rect.center(),
                    Align2::CENTER_CENTER,
                    name,
                    w::font(type_size::NOTE, Weight::Semibold),
                    frame.c(if on { theme.ink } else { theme.mid }),
                );
                self.hits.push(Hit {
                    rect,
                    target: Target::Item(target),
                });
            };
        let mut right = frame.area.right();
        for (place, page) in Page::ALL.into_iter().enumerate().rev() {
            let chosen = self.tasks.page == page;
            button(
                right,
                size.x,
                page.title(),
                chosen,
                chosen && self.tasks.focus == Spot::Pages,
                PAGES + place,
            );
            right -= size.x + 6.0;
        }
        let paused = self.tasks.paused;
        button(
            right - 12.0,
            72.0,
            if paused { "Paused" } else { "Pause" },
            paused,
            false,
            PAUSE,
        );
    }

    fn draw_task_list(&mut self, frame: &Frame<'_>) {
        let painter = frame.clipped();
        let theme = frame.theme;
        let area = frame.area;
        let tab = &mut self.tasks;
        let small = || w::font(type_size::SMALL, Weight::Regular);
        let at = match tab.focus {
            Spot::Row(id) => tab.rows.iter().position(|row| row.id == id),
            _ => None,
        };
        // The Prepare page has the names of the lists above it.
        let room = tab.room();
        let lower = if tab.page == Page::Prepare { STEP } else { 0.0 };
        let last = tab.rows.len().saturating_sub(room);
        tab.first = match at {
            Some(at) if !tab.free => tab.first.min(at).max((at + 1).saturating_sub(room)),
            _ => tab.first,
        }
        .min(last);

        // The columns' names, which sort by them.
        let y = area.top() + 43.0 + lower;
        let mut head = |at: Pos2, anchor: Align2, name: &str, sort: Sort| {
            let on = tab.sort == sort;
            let name = match (on, tab.turned) {
                (true, true) => format!("{name} \u{2191}"),
                (true, false) => format!("{name} \u{2193}"),
                _ => name.to_owned(),
            };
            let colour = frame.c(if on { theme.ink } else { theme.mid });
            let drawn = w::text(&painter, at, anchor, &name, small(), colour);
            let place = Sort::ALL.iter().position(|one| *one == sort).unwrap_or(0);
            self.hits.push(Hit {
                rect: drawn.expand2(Vec2::new(8.0, 5.0)),
                target: Target::Item(HEADS + place),
            });
        };
        let name = match (tab.rows.len() > room, tab.query.is_empty()) {
            (true, _) => format!("Name \u{b7} {} rows", tab.rows.len()),
            _ => "Name".to_owned(),
        };
        head(
            Pos2::new(area.left() + 14.0, y),
            Align2::LEFT_CENTER,
            &name,
            Sort::Name,
        );
        let closed = tab.reopening && tab.page == Page::Prepare;
        for (sort, name, from_end) in COLUMNS.into_iter().filter(|_| !closed) {
            head(
                Pos2::new(area.right() - from_end, y),
                Align2::RIGHT_CENTER,
                name,
                sort,
            );
        }

        if tab.rows.is_empty() {
            let text = if tab.reopening && tab.page == Page::Prepare {
                "Nothing that Tiddy closed is left to open."
            } else if tab.query.is_empty() {
                "No app has a window open."
            } else {
                "Nothing that runs has that name."
            };
            let at = Pos2::new(area.left() + 14.0, area.top() + TOP + lower + 20.0);
            w::text(
                &painter,
                at,
                Align2::LEFT_CENTER,
                text,
                w::font(type_size::BODY, Weight::Regular),
                frame.c(theme.mid),
            );
        }
        let moment = tab.view.as_ref().map_or(0, |view| view.at);
        for (place, (index, row)) in tab
            .rows
            .iter()
            .enumerate()
            .skip(tab.first)
            .take(room)
            .enumerate()
        {
            let min = Pos2::new(area.left(), area.top() + TOP + lower + place as f32 * STEP);
            let rect = Rect::from_min_size(min, Vec2::new(area.width(), ROW));
            let focused = at == Some(index);
            let key = w::key("task", place);
            let f = self
                .springs
                .value(key, if focused { 1.0 } else { 0.0 }, frame.dt);
            let within = matches!(row.id, Id::Window(..) | Id::Process(..));
            if !within || f > 0.0 {
                painter.rect_filled(
                    rect,
                    radius::ROW,
                    frame.c(lerp_color(theme.raised, theme.selected, f)),
                );
            }
            row_edge(&painter, frame, rect, f);
            self.hits.push(Hit {
                rect,
                target: Target::Item(index),
            });
            let middle = rect.center().y;
            let left = rect.left();
            if let Some(open) = row.open {
                chevron(
                    &painter,
                    Pos2::new(left + 13.0, middle),
                    open,
                    frame.c(theme.mid),
                );
            }
            if let Some(on) = row.tick {
                tick_box(&painter, Pos2::new(left + 14.0, middle), on, frame);
            }
            if !row.icon.as_os_str().is_empty() {
                let bounds =
                    Rect::from_center_size(Pos2::new(left + 38.0, middle), Vec2::splat(22.0));
                if let Some(icon) = self
                    .images
                    .icon(frame.ui.ctx(), &row.icon, frame.icon_cache)
                {
                    w::image_fill(
                        &painter,
                        &icon,
                        bounds,
                        4.0,
                        Color32::WHITE.gamma_multiply(frame.alpha),
                    );
                }
            }
            let start = left + if row.id == Id::System { 28.0 } else { 58.0 };
            let has_figures = row.load != Load::default() || row.born != 0;
            let room = rect.right() - start - if has_figures { FIGURES } else { 48.0 };
            let weight = if within {
                Weight::Regular
            } else {
                Weight::Semibold
            };
            let (up, down) = if row.note.is_empty() {
                (0.0, 0.0)
            } else {
                (-8.0, 9.0)
            };
            let at_name = Pos2::new(start, middle + up);
            w::text_elided(
                &painter,
                at_name,
                room,
                &row.name,
                w::font(type_size::NOTE, weight),
                frame.c(theme.ink),
            );
            let note = frame.c(if row.hung { AMBER } else { theme.mid });
            w::text_elided(
                &painter,
                Pos2::new(start, middle + down),
                room,
                &row.note,
                w::font(11.5, Weight::Regular),
                note,
            );
            if has_figures {
                for (sort, _, from_end) in COLUMNS {
                    let text = figure(sort, &row.load, row.born, moment);
                    let strong = sort == tab.sort;
                    w::text(
                        &painter,
                        Pos2::new(rect.right() - from_end, middle),
                        Align2::RIGHT_CENTER,
                        &text,
                        w::font(
                            type_size::SMALL,
                            if strong {
                                Weight::Semibold
                            } else {
                                Weight::Regular
                            },
                        ),
                        frame.c(if strong { theme.ink } else { theme.mid }),
                    );
                }
            }
            let closes = matches!(row.id, Id::Window(..))
                || (matches!(row.id, Id::App(_)) && tab.page == Page::Apps);
            if closes {
                let button = Rect::from_center_size(
                    Pos2::new(rect.right() - 18.0, middle),
                    Vec2::splat(30.0),
                );
                let arm = 4.5;
                let stroke =
                    egui::Stroke::new(1.4, frame.c(if focused { theme.ink } else { theme.low }));
                let c = button.center();
                painter.line_segment([c - Vec2::splat(arm), c + Vec2::splat(arm)], stroke);
                painter.line_segment([c + Vec2::new(-arm, arm), c + Vec2::new(arm, -arm)], stroke);
                tab.closes.push((row.id, button));
            }
        }
    }

    /// The names of the lists above the Prepare page's rows, and below them
    /// what is chosen and the button that closes it.
    fn draw_prepare(&mut self, frame: &Frame<'_>) {
        let painter = frame.clipped();
        let theme = frame.theme;
        let area = frame.area;
        let small = || w::font(type_size::SMALL, Weight::Regular);
        let reopening = self.tasks.reopening;
        let tabs = self.tasks.tabs();
        let mut left = area.left();
        for (place, (_, title, on)) in tabs.iter().enumerate() {
            let on = *on;
            let rect =
                Rect::from_min_size(Pos2::new(left, area.top() + 36.0), Vec2::new(118.0, 30.0));
            left = rect.right() + 6.0;
            let fill = if on { theme.selected } else { theme.raised };
            painter.rect_filled(rect, radius::ROW, frame.c(fill));
            let focused = on && self.tasks.focus == Spot::Lists;
            row_edge(&painter, frame, rect, if focused { 1.0 } else { 0.0 });
            w::text(
                &painter,
                rect.center(),
                Align2::CENTER_CENTER,
                title,
                w::font(type_size::NOTE, Weight::Semibold),
                frame.c(if on { theme.ink } else { theme.mid }),
            );
            self.hits.push(Hit {
                rect,
                target: Target::Item(LISTS + place),
            });
        }
        w::text(
            &painter,
            Pos2::new(left + 10.0, area.top() + 51.0),
            Align2::LEFT_CENTER,
            match (reopening, tabs.len()) {
                (true, _) => "Opens the app only: unsaved work cannot come back.",
                (false, 2) => "Tick the apps to close before a game. Each list is remembered.",
                (false, _) => "Tick the apps to close before a game.",
            },
            small(),
            frame.c(theme.mid),
        );
        let (some, uses) = match reopening {
            true => (self.tasks.to_reopen().len(), None),
            false => {
                let chosen = self.tasks.chosen();
                let load = Load::of(chosen.iter().flat_map(|app| &app.processes));
                (chosen.len(), Some(uses(&load)))
            }
        };
        let text = match (some, uses) {
            _ if reopening && self.tasks.opening => "Opening\u{2026}".to_owned(),
            (0, _) => "Nothing chosen".to_owned(),
            (some, Some(uses)) => format!("{some} chosen   \u{b7}   they use {uses} now"),
            (some, None) => format!("{some} chosen"),
        };
        let any = some > 0 && !(reopening && self.tasks.opening);
        let size = Vec2::new(148.0, 34.0);
        let rect = Rect::from_min_size(area.right_bottom() - size, size);
        w::text(
            &painter,
            Pos2::new(area.left(), rect.center().y),
            Align2::LEFT_CENTER,
            &text,
            small(),
            frame.c(theme.mid),
        );
        let fill = if any { theme.selected } else { theme.raised };
        painter.rect_filled(rect, radius::ROW, frame.c(fill));
        let focused = self.tasks.focus == Spot::Go;
        row_edge(&painter, frame, rect, if focused { 1.0 } else { 0.0 });
        w::text(
            &painter,
            rect.center(),
            Align2::CENTER_CENTER,
            match reopening {
                true => "Reopen Selected",
                false => "Close Selected\u{2026}",
            },
            w::font(type_size::NOTE, Weight::Semibold),
            frame.c(if any { theme.ink } else { theme.low }),
        );
        self.hits.push(Hit {
            rect,
            target: Target::Item(GO),
        });
    }

    /// One line on what the whole PC uses, under the list.
    fn draw_totals(&self, frame: &Frame<'_>) {
        let Some(view) = &self.tasks.view else { return };
        let totals = &view.totals;
        let gb = |bytes: u64| format!("{:.1}", bytes as f64 / f64::from(1 << 30));
        let mut parts = Vec::new();
        parts.extend(totals.cpu.map(|cpu| format!("CPU {}", tasks::percent(cpu))));
        parts.push(format!(
            "Memory {} of {} GB",
            gb(totals.memory.0),
            gb(totals.memory.1)
        ));
        parts.extend(totals.gpu.map(|gpu| format!("GPU {}", tasks::percent(gpu))));
        parts.extend(
            totals
                .gpu_memory
                .map(|(used, all)| format!("Graphics memory {} of {} GB", gb(used), gb(all))),
        );
        w::text(
            &frame.clipped(),
            Pos2::new(frame.area.left(), frame.area.bottom() - 8.0),
            Align2::LEFT_CENTER,
            &parts.join("   \u{b7}   "),
            w::font(type_size::SMALL, Weight::Regular),
            frame.c(frame.theme.mid),
        );
    }

    fn draw_overview(&self, frame: &Frame<'_>) {
        let Some(view) = &self.tasks.view else { return };
        let painter = frame.clipped();
        let theme = frame.theme;
        let area = frame.area;
        let gap = 12.0;
        let small = || w::font(type_size::SMALL, Weight::Regular);
        let gb = |bytes: u64| bytes as f64 / f64::from(1 << 30);
        let share = |(used, all): (u64, u64)| {
            if all == 0 {
                0.0
            } else {
                (used as f64 / all as f64 * 100.0) as f32
            }
        };
        let of = |(used, all): (u64, u64)| format!("{:.1} of {:.1} GB", gb(used), gb(all));
        let totals = &view.totals;
        let tiles = [
            ("Processor", totals.cpu, String::new()),
            ("Memory", Some(share(totals.memory)), of(totals.memory)),
            ("Graphics card", totals.gpu, String::new()),
            (
                "Graphics memory",
                totals.gpu_memory.map(share),
                totals.gpu_memory.map(of).unwrap_or_default(),
            ),
        ];
        let width = (area.width() - gap * 3.0) / 4.0;
        for (place, (name, value, note)) in tiles.into_iter().enumerate() {
            let min = Pos2::new(
                area.left() + place as f32 * (width + gap),
                area.top() + 46.0,
            );
            let rect = Rect::from_min_size(min, Vec2::new(width, 104.0));
            painter.rect_filled(rect, radius::ROW, frame.c(theme.raised));
            let left = rect.left() + 14.0;
            let say = |y: f32, text: &str, font: FontId, colour: Color32| {
                w::text(
                    &painter,
                    Pos2::new(left, rect.top() + y),
                    Align2::LEFT_CENTER,
                    text,
                    font,
                    frame.c(colour),
                );
            };
            say(20.0, name, small(), theme.mid);
            let figure = value.map_or("Not known".to_owned(), |value| format!("{value:.0}%"));
            say(47.0, &figure, w::font(24.0, Weight::Semibold), theme.ink);
            say(72.0, &note, small(), theme.mid);
            let track = Rect::from_min_size(
                Pos2::new(left, rect.bottom() - 14.0),
                Vec2::new(width - 28.0, 3.0),
            );
            painter.rect_filled(track, 1.5, frame.c(theme.line));
            let mut filled = track;
            filled.set_width(track.width() * value.unwrap_or(0.0).clamp(0.0, 100.0) / 100.0);
            painter.rect_filled(filled, 1.5, frame.c(frame.accent));
        }
        let y = area.top() + 172.0;
        let processes = view.processes().count();
        let counts = format!(
            "{} open   \u{b7}   {} in the background   \u{b7}   {processes} processes in all",
            count(view.apps.len(), "app", "apps"),
            count(view.background.len(), "program", "programs"),
        );
        w::text(
            &painter,
            Pos2::new(area.left(), y),
            Align2::LEFT_CENTER,
            &counts,
            small(),
            frame.c(theme.mid),
        );
        let width = (area.width() - gap * 2.0) / 3.0;
        for (place, (name, sort)) in [
            ("Most processor", Sort::Cpu),
            ("Most memory", Sort::Memory),
            ("Most graphics", Sort::Gpu),
        ]
        .into_iter()
        .enumerate()
        {
            let left = area.left() + place as f32 * (width + gap);
            w::text(
                &painter,
                Pos2::new(left, y + 32.0),
                Align2::LEFT_CENTER,
                name,
                w::font(type_size::BODY, Weight::Semibold),
                frame.c(theme.ink),
            );
            let mut apps: Vec<_> = view.all().map(|app| (app, app.load())).collect();
            apps.sort_by(|(a, a_load), (b, b_load)| {
                let a = (a.name(), a_load, a.main().key.born);
                tasks::order(sort, false, a, (b.name(), b_load, b.main().key.born))
            });
            for (row, (app, load)) in apps.iter().take(7).enumerate() {
                let y = y + 60.0 + row as f32 * 27.0;
                let figure = figure(sort, load, 0, 0);
                w::text_elided(
                    &painter,
                    Pos2::new(left, y),
                    width - 74.0,
                    app.name(),
                    small(),
                    frame.c(theme.ink),
                );
                let end = Pos2::new(left + width - 8.0, y);
                w::text(
                    &painter,
                    end,
                    Align2::RIGHT_CENTER,
                    &figure,
                    small(),
                    frame.c(theme.mid),
                );
            }
        }
    }

    pub(super) fn draw_task_menu(&mut self, frame: &Frame<'_>, card: Rect) {
        let Some(menu) = &self.tasks.menu else { return };
        use crate::ui::theme::size;
        const LINE: f32 = 32.0;
        let extent = Vec2::new(
            size::MENU_WIDTH,
            size::MENU_PAD * 2.0 + LINE * menu.rows.len() as f32,
        );
        let mut room = card.shrink(10.0);
        room.max.y = card.bottom() - size::FOOTER - 4.0;
        let min = Pos2::new(
            (menu.at.x + 2.0)
                .min(room.right() - extent.x)
                .max(room.left()),
            (menu.at.y + 2.0)
                .min(room.bottom() - extent.y)
                .max(room.top()),
        );
        let sheet = Rect::from_min_size(min, extent);
        let painter = frame.ui.painter();
        panel::popup(painter, sheet, &frame.theme, frame.alpha);
        self.hits.push(Hit {
            rect: sheet,
            target: Target::PowerMenu,
        });
        for (index, (_, title)) in menu.rows.iter().enumerate() {
            let row = Rect::from_min_size(
                sheet.min + Vec2::new(size::MENU_PAD, size::MENU_PAD + index as f32 * LINE),
                Vec2::new(sheet.width() - size::MENU_PAD * 2.0, LINE),
            );
            panel::popup_row(
                painter,
                row,
                title,
                index == menu.focus,
                false,
                &frame.theme,
                frame.accent,
                frame.alpha,
            );
            self.hits.push(Hit {
                rect: row,
                target: Target::MenuItem(index),
            });
        }
    }

    pub(super) fn draw_task_sheet(&mut self, frame: &Frame<'_>, card: Rect) {
        let Some(sheet) = &self.tasks.sheet else {
            return;
        };
        let painter = frame.ui.painter();
        let theme = frame.theme;
        let (width, pad) = (520.0, 22.0);
        let text = painter.layout(
            sheet.text.clone(),
            w::font(type_size::NOTE, Weight::Regular),
            frame.c(theme.mid),
            width - pad * 2.0,
        );
        let tall = text.size().y.min(330.0);
        let area = Rect::from_center_size(frame.area.center(), Vec2::new(width, tall + 128.0));
        // What is under it steps back.
        painter.rect_filled(
            card.shrink(1.0),
            radius::PANEL,
            frame.c(Color32::from_black_alpha(120)),
        );
        panel::popup(painter, area, &theme, frame.alpha);
        self.hits.push(Hit {
            rect: area,
            target: Target::PowerMenu,
        });
        w::text_elided(
            painter,
            Pos2::new(area.left() + pad, area.top() + 30.0),
            width - pad * 2.0,
            &sheet.title,
            w::font(type_size::TITLE, Weight::Semibold),
            frame.c(theme.ink),
        );
        let at = Pos2::new(area.left() + pad, area.top() + 56.0);
        let clip = Rect::from_min_size(at, Vec2::new(width, tall));
        painter
            .with_clip_rect(clip)
            .galley(at, text, frame.c(theme.mid));
        let ends = matches!(sheet.order, Some((_, Order::End(_))));
        let size = Vec2::new(128.0, 36.0);
        let mut right = area.right() - pad;
        let buttons = [(1, sheet.yes, true), (0, "Cancel", false)];
        for (index, name, yes) in
            buttons
                .into_iter()
                .take(if sheet.order.is_some() { 2 } else { 1 })
        {
            let rect = Rect::from_min_size(
                Pos2::new(right - size.x, area.bottom() - pad - size.y),
                size,
            );
            right -= size.x + 10.0;
            let focused = sheet.on_yes == yes;
            painter.rect_filled(
                rect,
                radius::ROW,
                frame.c(if focused {
                    theme.selected
                } else {
                    theme.raised
                }),
            );
            row_edge(painter, frame, rect, if focused { 1.0 } else { 0.0 });
            let colour = match (yes && ends, focused) {
                (true, _) => RED,
                (_, true) => theme.ink,
                _ => theme.mid,
            };
            let font = w::font(type_size::BODY, Weight::Semibold);
            w::text(
                painter,
                rect.center(),
                Align2::CENTER_CENTER,
                name,
                font,
                frame.c(colour),
            );
            self.hits.push(Hit {
                rect,
                target: Target::MenuItem(index),
            });
        }
    }

    fn draw_recovery(&mut self, frame: &Frame<'_>) {
        let ways = self.ways();
        let Some(recovery) = &self.tasks.recovery else {
            return;
        };
        let painter = frame.clipped();
        let theme = frame.theme;
        let area = frame.area;
        let app = self.tasks.recovered();
        let at = self.tasks.view.as_ref().map_or(0, |view| view.at);
        // The name and the icon are there before anything has been read.
        let icon =
            Rect::from_min_size(Pos2::new(area.left(), area.top() + 44.0), Vec2::splat(64.0));
        if let Some(picture) =
            self.images
                .icon(frame.ui.ctx(), Path::new(&recovery.path), frame.icon_cache)
        {
            w::image_fill(
                &painter,
                &picture,
                icon,
                10.0,
                Color32::WHITE.gamma_multiply(frame.alpha),
            );
        }
        let left = icon.right() + 20.0;
        let name = w::font(24.0, Weight::Semibold);
        let at_name = Pos2::new(left, icon.top() + 18.0);
        w::text_elided(
            &painter,
            at_name,
            area.right() - left,
            &recovery.name,
            name,
            frame.c(theme.ink),
        );
        let busy = app.and_then(|app| self.tasks.busy.get(&app.main().key).copied());
        let (state, colour) = match (app, busy) {
            _ if self.tasks.view.is_none() => ("Looking\u{2026}", theme.mid),
            (_, Some(busy)) => (busy, theme.ink),
            (None, _) => ("No longer running", theme.mid),
            (Some(app), _) if app.hung() => ("Not responding. It may still be loading", AMBER),
            (Some(_), _) => ("Responding", theme.mid),
        };
        let body = w::font(type_size::BODY, Weight::Regular);
        w::text(
            &painter,
            Pos2::new(left, icon.top() + 46.0),
            Align2::LEFT_CENTER,
            state,
            body.clone(),
            frame.c(colour),
        );
        if let Some(app) = app {
            let load = app.load();
            let mut parts = vec![format!("PID {}", recovery.process)];
            parts.extend(load.cpu.map(|cpu| format!("CPU {}", tasks::percent(cpu))));
            parts.extend(
                load.memory
                    .map(|memory| format!("Memory {}", tasks::size(memory))),
            );
            parts.extend(load.gpu.map(|gpu| format!("GPU {}", tasks::percent(gpu))));
            parts.push(format!(
                "Running for {}",
                tasks::age(app.main().key.born, at)
            ));
            let text = parts.join("   \u{b7}   ");
            let at = Pos2::new(area.left(), icon.bottom() + 24.0);
            w::text(
                &painter,
                at,
                Align2::LEFT_CENTER,
                &text,
                w::font(type_size::SMALL, Weight::Regular),
                frame.c(theme.mid),
            );
        }
        for (index, way) in ways.iter().enumerate() {
            let min = Pos2::new(area.left(), icon.bottom() + 48.0 + index as f32 * 58.0);
            let rect = Rect::from_min_size(min, Vec2::new(area.width(), 52.0));
            let focused = recovery.focus == index;
            let f = self.springs.value(
                w::key("recovery", index),
                if focused { 1.0 } else { 0.0 },
                frame.dt,
            );
            painter.rect_filled(
                rect,
                radius::ROW,
                frame.c(lerp_color(theme.raised, theme.selected, f)),
            );
            row_edge(&painter, frame, rect, f);
            let ends = app.map_or(1, |app| app.own().len());
            let ends = format!(
                "Ends {}. What is not saved is lost",
                count(ends, "process", "processes")
            );
            let (title, note) = match way {
                Way::Return => ("Return to it", "Goes back without changing anything"),
                Way::Close => (
                    "Close normally",
                    "Asks it to close, as its close button does",
                ),
                Way::End if recovery.asked && focused => ("Press again to end it", ends.as_str()),
                Way::End => ("End task", "Closes it by force. What is not saved is lost"),
                Way::Restart => (
                    "Restart",
                    "Asks it to close, and starts it again once it is gone",
                ),
                Way::TaskManager => ("Open Windows Task Manager", ""),
            };
            let ink = if *way == Way::End { RED } else { theme.ink };
            let middle = rect.center().y;
            let bold = w::font(type_size::BODY, Weight::Semibold);
            w::text(
                &painter,
                Pos2::new(rect.left() + 18.0, middle),
                Align2::LEFT_CENTER,
                title,
                bold,
                frame.c(ink),
            );
            let end = Pos2::new(rect.right() - 18.0, middle);
            let small = w::font(type_size::SMALL, Weight::Regular);
            w::text(
                &painter,
                end,
                Align2::RIGHT_CENTER,
                note,
                small,
                frame.c(theme.mid),
            );
            self.hits.push(Hit {
                rect,
                target: Target::MenuItem(index),
            });
        }
    }
}

/// The mark before a row that holds others.
fn chevron(painter: &egui::Painter, at: Pos2, open: bool, colour: Color32) {
    let turn = |x: f32, y: f32| {
        at + if open {
            Vec2::new(y, x)
        } else {
            Vec2::new(x, y)
        }
    };
    let points = vec![turn(-2.0, -4.0), turn(2.0, 0.0), turn(-2.0, 4.0)];
    painter.add(egui::Shape::line(points, egui::Stroke::new(1.4, colour)));
}

/// What a column says. A dash is what Windows does not say.
fn figure(sort: Sort, load: &Load, born: u64, now: u64) -> String {
    let dash = || "\u{2013}".to_owned();
    match sort {
        Sort::Cpu => load.cpu.map_or_else(dash, tasks::percent),
        Sort::Gpu => load.gpu.map_or_else(dash, tasks::percent),
        Sort::Memory => load.memory.map_or_else(dash, tasks::size),
        Sort::Io => load.io.map_or_else(dash, |io| match io {
            0..1024 => "0".to_owned(),
            1024..52_429 => "< 0.1 MB/s".to_owned(),
            _ => format!("{}/s", tasks::size(io)),
        }),
        Sort::Age => tasks::age(born, now),
        Sort::Name => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tasks::Window;
    use crate::tasks::tests::one;

    fn app(windows: &[(isize, &str)], processes: Vec<Process>) -> App {
        let window = |(handle, title): &(isize, &str)| Window {
            handle: *handle,
            title: (*title).to_owned(),
            holder: 0,
            hung: false,
            minimized: false,
        };
        App {
            windows: windows.iter().map(window).collect(),
            processes,
        }
    }

    fn tab() -> TasksTab {
        let browser = vec![
            one(10, 1, 5, r"C:\b\browser.exe"),
            one(11, 10, 6, r"C:\b\browser.exe"),
            one(12, 10, 7, r"C:\b\crash.exe"),
        ];
        let mut lsass = one(4, 1, 1, r"C:\w\lsass.exe");
        std::sync::Arc::make_mut(&mut lsass.facts).never = Some(Why::Critical);
        let mut tab = TasksTab {
            view: Some(View {
                apps: vec![
                    app(&[(1, "News"), (2, "Mail")], browser),
                    app(&[(3, "list.txt")], vec![one(20, 1, 8, r"C:\n\notes.exe")]),
                ],
                background: vec![
                    app(&[], vec![one(30, 1, 9, r"C:\t\tray.exe")]),
                    app(&[], vec![lsass]),
                ],
                ..View::default()
            }),
            ..TasksTab::default()
        };
        tab.fill();
        tab
    }

    fn names(tab: &TasksTab) -> Vec<&str> {
        tab.rows.iter().map(|row| row.name.as_str()).collect()
    }

    #[test]
    fn an_app_opens_to_its_windows_and_processes_and_shuts_again() {
        let mut tab = tab();
        assert_eq!(names(&tab), ["browser.exe", "notes.exe"]);
        assert_eq!(tab.rows[0].note, "2 windows \u{b7} 3 processes");
        tab.focus = Spot::Row(tab.rows[0].id);
        assert!(tab.unfold(Some(true)));
        assert_eq!(names(&tab)[1..3], ["News", "Mail"]);
        assert_eq!(tab.rows.len(), 7);
        // From inside, the focus goes to the app when it shuts.
        tab.walk(1);
        tab.opened.clear();
        tab.fill();
        assert_eq!(tab.row().map(|row| row.name.as_str()), Some("browser.exe"));
        // An app of one window and one process holds nothing.
        tab.walk(1);
        assert!(!tab.unfold(None));
    }

    fn to_prepare() -> TasksTab {
        let mut tab = tab();
        tab.lists = Some(Lists::default());
        tab.sort = Sort::Name;
        tab.show(Page::Prepare);
        tab
    }

    fn choose(tab: &mut TasksTab, place: usize) {
        let entry = tab.entry(tab.rows[place].id).expect("a program");
        tab.lists.as_mut().expect("the lists").choose(entry);
        tab.fill();
    }

    #[test]
    fn closing_the_chosen_goes_ahead_wherever_the_focus_is() {
        let mut tab = to_prepare();
        choose(&mut tab, 1);
        let app = tab.chosen()[0].clone();
        let key = app.main().key;
        let all = vec![(app.name().to_owned(), closing(&app, None))];
        // The focus is still on the row that was ticked.
        assert_eq!(tab.mark(Some(key), &Order::CloseAll(all)), Some(vec![key]));
        assert!(tab.busy.contains_key(&key));
        // One that is being closed is not asked twice, but can be ended.
        let again = Order::Close(closing(&app, None));
        assert_eq!(tab.mark(Some(key), &again), None);
        assert_eq!(
            tab.mark(Some(key), &Order::End(Vec::new())),
            Some(vec![key])
        );
    }

    #[test]
    fn a_game_among_a_launchers_processes_stands_for_itself() {
        let launcher = app(
            &[(1, "Launcher")],
            vec![
                one(10, 1, 5, r"C:\l\launcher.exe"),
                one(11, 10, 6, r"C:\l\launcher.exe"),
                one(12, 10, 7, r"C:\g\game.exe"),
                one(13, 12, 8, r"C:\g\game.exe"),
            ],
        );
        let ids = |key: Key| -> Vec<u32> {
            concerned(&launcher, key)
                .iter()
                .map(|one| one.key.id)
                .collect()
        };
        assert_eq!(ids(Key { id: 12, born: 7 }), [12, 13]);
        assert_eq!(ids(Key { id: 10, born: 5 }), [10, 11]);
        assert!(ids(Key { id: 12, born: 9 }).is_empty());
        let game = closing_with(&launcher, Key { id: 12, born: 7 }, (99, 12));
        assert_eq!(game.windows, [(99, 12)]);
        assert_eq!(game.app[0].key.id, 12);
        let itself = closing_with(&launcher, Key { id: 10, born: 5 }, (99, 10));
        assert_eq!(itself.windows, [(1, 0), (99, 10)]);
    }

    #[test]
    fn only_what_the_owner_ticks_is_closed_with_others() {
        let mut tab = to_prepare();
        // Only what has a window can be asked to close.
        assert_eq!(names(&tab), ["browser.exe", "notes.exe"]);
        assert!(tab.rows.iter().all(|row| row.tick == Some(false)));
        assert!(tab.chosen().is_empty());
        choose(&mut tab, 1);
        assert_eq!(tab.rows[1].tick, Some(true));
        let chosen: Vec<_> = tab.chosen().iter().map(|app| app.name()).collect();
        assert_eq!(chosen, ["notes.exe"]);
        // It is not asked a second time while it closes.
        let key = tab.chosen()[0].main().key;
        tab.busy.insert(key, "Closing");
        assert!(tab.chosen().is_empty());
    }

    #[test]
    fn a_game_and_a_protected_app_stay_though_they_are_ticked() {
        let mut tab = to_prepare();
        choose(&mut tab, 0);
        choose(&mut tab, 1);
        assert_eq!(tab.chosen().len(), 2);
        let entry = tab.entry(tab.rows[0].id).expect("a program");
        tab.lists.as_mut().expect("the lists").protect(entry);
        tab.fill();
        // What stays goes below what can be chosen, with the reason.
        assert_eq!(names(&tab), ["notes.exe", "browser.exe"]);
        assert_eq!(tab.rows[1].tick, None);
        assert!(tab.rows[1].note.contains("You protect it"));
        assert_eq!(tab.chosen().len(), 1);
        let key = tab.chosen()[0].main().key;
        tab.games.insert(key);
        assert!(tab.chosen().is_empty());
    }

    #[test]
    fn what_is_on_a_list_and_not_open_can_still_be_taken_off() {
        let mut tab = to_prepare();
        choose(&mut tab, 1);
        tab.view.as_mut().expect("a view").apps.pop();
        tab.fill();
        assert_eq!(tab.rows[1].id, Id::Absent(0));
        assert_eq!(tab.rows[1].tick, Some(true));
        assert!(tab.chosen().is_empty());
        choose(&mut tab, 1);
        assert_eq!(names(&tab), ["browser.exe"]);
    }

    #[test]
    fn what_tiddy_closed_is_listed_until_it_is_open_again() {
        let mut tab = to_prepare();
        assert_eq!(tab.tabs().len(), 2, "nothing was closed yet");
        let closed = |path: &str| Closed {
            seen: Seen {
                path: path.to_owned(),
                package: None,
            },
            name: window::file_name(path),
            at: "7:42 PM".to_owned(),
            ticked: true,
        };
        tab.closed = [r"C:\n\notes.exe", r"C:\p\paint.exe", r"C:\q\odd.exe"]
            .map(closed)
            .to_vec();
        for name in ["notes", "paint"] {
            let path = format!(r"c:\{}\{name}.exe", &name[..1]);
            let app = Tile {
                id: name.to_owned(),
                name: name.to_owned(),
                shortcut: PathBuf::new(),
                pinned: false,
                launches: 0,
            };
            tab.known.insert(path, app);
        }
        tab.show_closed();
        assert_eq!(tab.tabs()[2].1, "Reopen (3)");
        assert_eq!(tab.rows[0].note, "Open again");
        assert_eq!(tab.rows[1].tick, Some(true));
        // One that Tiddy cannot start says so, and cannot be chosen.
        assert_eq!(tab.rows[2].tick, None);
        assert!(tab.rows[2].note.contains("does not know how"));
        assert_eq!(tab.to_reopen(), [r"c:\p\paint.exe"]);
        tab.closed[1].ticked = false;
        assert!(tab.to_reopen().is_empty());
    }

    #[test]
    fn the_focus_passes_the_lists_and_ends_on_the_button() {
        let mut tab = to_prepare();
        tab.focus = Spot::Pages;
        tab.walk(1);
        assert!(tab.focus == Spot::Lists);
        for _ in 0..9 {
            tab.walk(1);
        }
        assert!(tab.focus == Spot::Go);
    }

    #[test]
    fn one_window_of_several_is_closed_alone() {
        let tab = tab();
        let browser = &tab.view.as_ref().expect("a view").apps[0];
        let one = closing(browser, Some(2));
        assert_eq!(
            one.windows.iter().map(|(at, _)| *at).collect::<Vec<_>>(),
            [2]
        );
        assert!(one.one_window);
        let all = closing(browser, None);
        assert_eq!((all.windows.len(), all.one_window), (2, false));
        // The program beside it is not what must be gone before a restart.
        assert_eq!(
            all.app.iter().map(|one| one.key.id).collect::<Vec<_>>(),
            [10, 11]
        );
    }

    #[test]
    fn a_search_finds_names_windows_and_numbers() {
        let mut tab = tab();
        for (query, found) in [
            ("mail", vec!["browser.exe"]),
            ("NOTES", vec!["notes.exe"]),
            ("20", vec!["notes.exe"]),
        ] {
            tab.query = query.to_owned();
            tab.searched();
            assert_eq!(names(&tab), found, "{query}");
        }
        tab.query = "nothing".to_owned();
        tab.searched();
        assert_eq!((tab.rows.len(), tab.focus), (0, Spot::Pages));
    }

    #[test]
    fn what_belongs_to_windows_is_set_apart_until_it_is_opened() {
        let mut tab = tab();
        tab.show(Page::Background);
        assert_eq!(names(&tab), ["tray.exe", "Windows and services"]);
        tab.focus = Spot::Row(Id::System);
        assert!(tab.unfold(None));
        assert_eq!(
            names(&tab),
            ["tray.exe", "Windows and services", "lsass.exe"]
        );
        tab.system = false;
        tab.query = "lsass".to_owned();
        tab.searched();
        assert_eq!(names(&tab), ["Windows and services", "lsass.exe"]);
    }

    #[test]
    fn the_same_column_twice_turns_the_order() {
        let mut tab = tab();
        tab.sort_by(Sort::Name);
        assert_eq!(names(&tab), ["browser.exe", "notes.exe"]);
        tab.sort_by(Sort::Name);
        assert_eq!(names(&tab), ["notes.exe", "browser.exe"]);
        tab.sort_by(Sort::Memory);
        assert!(!tab.turned);
    }

    #[test]
    fn a_sheet_names_every_process_and_says_when_it_does_not() {
        let few = [
            one(5, 0, 1, r"C:\a.exe"),
            one(7, 0, 1, r"C:\b.exe"),
            one(6, 0, 1, r"C:\a.exe"),
        ];
        assert_eq!(listing(few.iter()), "a.exe \u{b7} 5, 6\nb.exe \u{b7} 7");
        let many: Vec<_> = (0..200).map(|id| one(id, 0, 1, r"C:\a.exe")).collect();
        assert!(listing(many.iter()).ends_with("149 and 50 more"));
    }

    #[test]
    fn a_shortcut_steps_through_its_choices_to_off_and_round_again() {
        for shortcut in [Shortcut::Tasks, Shortcut::Recovery] {
            let mut chord = shortcut.choices()[0].to_owned();
            for choice in shortcut.choices() {
                assert_eq!(crate::hotkeys::canonical(&chord).as_deref(), Some(*choice));
                chord = shortcut.next(&chord);
            }
            assert_eq!(chord, "");
            assert_eq!(shortcut.next(&chord), shortcut.choices()[0]);
        }
        let mut settings = Settings::default();
        assert_eq!(chords(&settings), ["Ctrl+Shift+F10", "Ctrl+Shift+F12"]);
        settings.tasks = false;
        assert_eq!(chords(&settings), ["", ""]);
    }

    #[test]
    fn a_game_is_known_by_its_folder_and_not_by_one_that_begins_alike() {
        assert!(is_in(
            r"C:\Games\Portal\bin\portal.exe",
            Path::new(r"c:\games\portal")
        ));
        assert!(is_in(
            r"C:\Games\Portal\portal.exe",
            Path::new(r"C:\Games\Portal\")
        ));
        assert!(!is_in(
            r"C:\Games\Portal 2\portal2.exe",
            Path::new(r"C:\Games\Portal")
        ));
        assert!(!is_in(r"C:\a.exe", Path::new("")));
    }
}
