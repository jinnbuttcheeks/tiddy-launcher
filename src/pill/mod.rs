//! Tiddy as a pill: a small clock at the top of the desktop that opens into a
//! compact panel.

pub mod backdrop;
mod bench;
pub mod fullscreen;
pub mod geometry;
pub mod glass;
pub mod ghost;
pub mod hit;
mod hidden;
mod hung;
mod item_menu;
mod music_tab;
mod open_row;
mod opening;
mod others;
pub mod panel;
pub mod peek_screen;
mod picking;
mod quick;
mod reopen;
mod settings_page;
mod setup_page;
pub mod shell;
mod song;
mod sound_tab;
mod tasks_tab;
pub mod state;
mod update_row;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{self, Align2, Key, Pos2, Rect, Vec2};

use crate::clock::Now;
use crate::content::{self, Content, FILES_ID};
use crate::images::Images;
use crate::model::{App, Game};
use crate::monitors::{self, Monitor, Name};
use crate::pad::{self, Nav};
use crate::settings::Settings;
use crate::trimmer::helper::Request;
use crate::ui::optimize::{
    Accepted as OptimizeAccepted, Entry as OptimizeEntry, OptimizeRow, OptimizeState,
};
use crate::ui::screens::{self, Browse, LibraryItem, PowerEntry, Screen};
use crate::ui::search;
use crate::ui::widgets::{self, Springs, Weight};
use crate::ui::{fonts, grid};
use crate::win::Win;
use crate::{admin, autostart, desktop, hotkeys, launch, library, store, taskbar, trimmer, usage};
use hit::{Hit, Target};
use picking::Purpose;
use panel::{DesktopRow, Found, Frame, HomeFocus, INK, MUTED, Zone};
use state::{Phase, Shell};

/// How long the pointer may be off a panel it opened by resting, before
/// the panel closes again, in seconds.
const LEAVE: f64 = 0.05;
/// How soon to look at the pointer again while it is over the panel without
/// the window being told where it is.
const LOOK_AGAIN: Duration = Duration::from_millis(100);
/// How long after a search for covers that found no network the next one may
/// start.
const ARTWORK_RETRY: Duration = Duration::from_secs(600);
/// How long after the panel closes its pictures are let go, in seconds.
const FORGET_AFTER: f64 = 30.0;
/// Wheel travel (in points) that moves the focus by one step.
const WHEEL_STEP: f32 = 40.0;
/// How far a list scrolls for each point of wheel movement.
const WHEEL_SCROLL: f32 = 2.5;
/// How far the pointer must move with the button down on a pinned app
/// before the app is being dragged, in points.
const PIN_DRAG_START: f32 = 6.0;
/// The most characters Home's search field holds.
const SEARCH_LIMIT: usize = 40;

/// Whether a key press is the paste chord: Ctrl+V, or Shift+Insert as on
/// other Windows programs.
fn is_paste_chord(key: Key, modifiers: egui::Modifiers) -> bool {
    let ctrl_only = modifiers.ctrl && !modifiers.alt && !modifiers.shift;
    let shift_only = modifiers.shift && !modifiers.alt && !modifiers.ctrl;
    (key == Key::V && ctrl_only) || (key == Key::Insert && shift_only)
}

/// Tidies clipboard text for a one-line field: its first line with any
/// text, without control characters or the spaces around it, and at most
/// `limit` characters.
fn clean_paste(text: &str, limit: usize) -> String {
    text.split(['\n', '\r', '\u{85}', '\u{2028}', '\u{2029}'])
        .map(|line| {
            let kept: String = line.chars().filter(|c| !c.is_control()).collect();
            let cut: String = kept.trim().chars().take(limit).collect();
            cut.trim_end().to_owned()
        })
        .find(|line| !line.is_empty())
        .unwrap_or_default()
}

/// How the pill was started.
#[derive(Debug, Clone, Default)]
pub struct PillLaunch {
    /// Test hook: take commands from `cmd.txt` in this folder and report to
    /// `state.txt` there.
    pub control: Option<PathBuf>,
    /// Test hook: read `cmd.txt` only when Windows says a file appeared in
    /// the folder, instead of ten times a second, so the hook adds no
    /// wake-ups of its own to a measurement of the resting pill.
    pub control_quiet: bool,
    /// Test hook: show the bars on the other displays and follow the
    /// pointer to them, as the installed Tiddy does. A test copy leaves
    /// them out unless asked.
    pub control_ghosts: bool,
    /// Test hook: start on a display other than the primary one, out of
    /// the way of whoever is using the PC.
    pub control_second: bool,
    /// The primary display, in points.
    pub display: [f32; 2],
    /// Tiddy has just been set up on this PC: open the panel once and say so.
    pub welcome: bool,
    /// Tiddy was just updated, or put back: open the panel once and say so.
    pub updated: bool,
    /// Test hook: a folder that stands in for the latest release. Used only
    /// by a test copy.
    pub update_from: Option<PathBuf>,
}

/// The viewport the pill's window is created with: transparent, borderless,
/// always on top, sized for the closed pill in a look of `form`, and not
/// taking the focus.
pub fn viewport(display: [f32; 2], form: crate::ui::theme::Form) -> egui::ViewportBuilder {
    let rect = geometry::window_rect(display_rect(display), false, form);
    egui::ViewportBuilder::default()
        .with_title("Tiddy")
        .with_decorations(false)
        .with_transparent(true)
        .with_resizable(false)
        .with_taskbar(false)
        .with_always_on_top()
        .with_active(false)
        .with_position(rect.min)
        .with_inner_size(rect.size())
}

fn display_rect(display: [f32; 2]) -> Rect {
    Rect::from_min_size(Pos2::ZERO, Vec2::new(display[0], display[1]))
}

/// How long a first press of Tidy or Put back on RustyFiles' desktop waits
/// for the second, in seconds.
const DESKTOP_CONFIRM_SECONDS: f64 = 5.0;

/// What a row of the Desktop tab does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DesktopAction {
    Tidy,
    PutBack,
    KeepTidy,
    HideTaskbar,
    StartAtSignIn,
    RunAsAdmin,
    SteamAdmin,
    /// Settings: which look.
    Look,
    /// Settings: how much of the blurred screen shows through glass.
    Glass,
    /// Settings: how much moves.
    Animation,
    /// Settings: how long the pointer rests before the panel opens.
    HoverOpen,
    /// Settings: temperatures and frame rate on the pill during a game.
    Readings,
    /// Settings: the Library by name, or with the games played last first.
    LibraryOrder,
    /// Settings: the Library's covers large or small.
    CoverSize,
    /// Settings: out of the way over every full-screen program.
    HideOverGames,
    /// Settings: Tiddy's icon in the notification area.
    TrayIcon,
    /// Settings: Tiddy Peek on or off.
    Peek,
    /// Settings: one of Peek's shortcuts.
    PeekKey(crate::peek::keys::Action),
    /// Settings: how large the panel is on the Peek tab.
    PeekSize,
    /// Settings: the Tasks tab on or off.
    Tasks,
    /// Settings: one of its two shortcuts.
    TasksKey(tasks_tab::Shortcut),
    /// Settings: how often it looks.
    TasksRefresh,
    /// After how long the pill says that a game hangs.
    HangNotice,
    /// Whether it offers to open apps again after a game.
    OfferReopen,
    /// Whether Home shows the open apps.
    OpenApps,
    /// Settings: one of the readings, shown or not.
    ShowGpuTemp,
    ShowCpuTemp,
    ShowGpuLoad,
    ShowFps,
    ShowMusic,
    /// Settings: opens the page of hidden games and apps, or leaves it.
    HiddenItems,
    /// That page: brings one back, by its place among them.
    ShowAgain(usize),
    /// That page: on to the next of them.
    MoreHidden,
    /// Settings: installs the newer version there is.
    Update,
    /// Settings: whether to look for newer versions.
    CheckUpdates,
    /// Settings: looks for one now.
    CheckNow,
    /// Settings: back to the version before the last update.
    GoBack,
    /// Settings: opens the window for other makers' programs.
    Extras,
    /// Settings: every event written down as it happens.
    DiagnosticLog,
    /// Settings: opens the folder the events are in.
    ShowDiagnostics,
}

/// The choices for how long the pointer rests on the pill before the
/// panel opens, with what each is called. `None` is a click only.
const HOVER_CHOICES: [(Option<u32>, &str); 5] = [
    (Some(0), "At once"),
    (Some(200), "0.2 s"),
    (Some(400), "0.4 s"),
    (Some(800), "0.8 s"),
    (None, "Click only"),
];

/// Opens the window for other makers' programs, without administrator
/// rights whatever rights Tiddy has: it starts their installers.
fn open_extras() -> Result<(), String> {
    let program = std::env::current_exe().map_err(|error| error.to_string())?;
    let folder = program.parent().unwrap_or(Path::new("")).to_path_buf();
    crate::launch::start_program_as_user(
        &program,
        &[crate::setup_window::EXTRAS_FLAG.to_owned()],
        &folder,
    )
}

/// The value after `current` in `choices`, going round. A value that is
/// not among them is followed by the first.
fn next_choice<T: PartialEq + Copy>(choices: &[T], current: T) -> T {
    let at = choices.iter().position(|choice| *choice == current);
    choices[at.map_or(0, |at| (at + 1) % choices.len())]
}

/// What a background thread reports to the Optimize tab.
enum OptimizeNews {
    /// The PC was read: every catalog item's state, the process count and
    /// whether the admin helper is set up.
    Scanned {
        rows: Vec<OptimizeRow>,
        processes: Option<trimmer::windows::ProcessCount>,
        helper_ready: bool,
    },
    /// An Apply or an undo finished, with a line saying how it went.
    Done(String),
}

/// Reads every catalog item's state on this PC and counts the processes,
/// with `owner_apps` naming the owner's apps. Changes nothing.
fn scan_for_optimize(data_dir: &std::path::Path, owner_apps: &[String]) -> OptimizeNews {
    let catalog = trimmer::catalog::Catalog::shipped();
    let rows = trimmer::run::open(&catalog, data_dir)
        .scan()
        .iter()
        .map(OptimizeRow::from_scan)
        .collect();
    OptimizeNews::Scanned {
        rows,
        processes: trimmer::windows::process_count(owner_apps),
        helper_ready: trimmer::helper::is_installed(),
    }
}

/// What the blur behind a glass capsule was last set to: whether it
/// shows, its rectangle in screen pixels as `(x, y, width, height)`, and its
/// corner radius in pixels.
type BlurKey = (bool, Option<(i32, i32, i32, i32)>, i32);

/// Whether the live blur behind a glass capsule is running, as the Settings
/// screen tells the owner. An installed copy may run with administrator
/// rights, where nothing outside it can see whether the blur was made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlurState {
    /// Showing behind the capsule.
    On,
    /// Kept off because a full-screen program is in front.
    FullScreen,
    /// Making the blur's window failed, so there is none on this PC.
    Unavailable,
    /// Not showing for none of those reasons: not made yet, or the capsule
    /// is at rest.
    Off,
}

/// The Settings screen's summary line: Tiddy's name and version, and in a
/// glass look whether its live blur is running.
fn about_line(look: crate::ui::theme::Look, blur: BlurState) -> String {
    let about = concat!("Tiddy ", env!("CARGO_PKG_VERSION"));
    if look.theme().glass.is_none() {
        return about.to_owned();
    }
    let state = match blur {
        BlurState::On => "live blur on",
        BlurState::FullScreen => "live blur off: a full-screen program is in front",
        BlurState::Unavailable => "live blur unavailable on this PC",
        BlurState::Off => "live blur off",
    };
    format!("{about} · {state}")
}

/// The words shown when the pointer rests on the notification area's icon.
/// A copy run through the control test hook says so, so it is not taken
/// for the owner's own.
fn tray_tip(test_copy: bool) -> &'static str {
    if test_copy { "Tiddy (test copy)" } else { "Tiddy" }
}

/// Closes Tiddy: takes its icon out of the notification area and puts the
/// taskbar back as the owner had it, then ends the program.
fn quit() -> ! {
    crate::profiles::keeper::on_exit();
    crate::peek::on_exit();
    crate::spotifast_window::on_exit();
    fullscreen::on_exit();
    crate::tray::remove();
    taskbar::restore_on_exit();
    std::process::exit(0)
}

/// Whether the clock can be seen: in the pill grown under the pointer and in
/// the open panel, but not in the resting sliver, which is too small for it.
/// `peek` is how far the pill has grown and `progress` how far the panel has
/// opened.
fn clock_showing(peek: f32, progress: f32) -> bool {
    geometry::amount(peek, progress) > 0.5
}

/// How long after the panel closed for losing the keyboard a click on the
/// notification area's icon still counts as the click that closed it, in
/// seconds.
const TRAY_CLICK_CLOSED: f64 = 0.6;

/// What a left click on the notification area's icon does: `Some(true)`
/// opens the panel, `Some(false)` closes it, `None` leaves it. `open` says
/// whether the panel is open; `since_focus_close` is how long ago it closed
/// because another window took the keyboard, if it did.
fn tray_click(open: bool, since_focus_close: Option<f64>) -> Option<bool> {
    if open {
        Some(false)
    } else if since_focus_close.is_some_and(|since| since < TRAY_CLICK_CLOSED) {
        // The click itself closed the panel, by taking the keyboard to the
        // taskbar; opening it again would undo what the owner asked for.
        None
    } else {
        Some(true)
    }
}

/// A game or an app in the lists.
#[derive(Debug, Clone, Copy)]
enum ItemRef<'a> {
    Game(&'a Game),
    App(&'a App),
}

/// The focused item and the program behind it, for starting it with
/// administrator rights.
struct FocusedProgram {
    /// Names the item and the place it is shown in.
    key: String,
    id: String,
    name: String,
    game: bool,
    plan: Result<admin::Program, admin::Unavailable>,
}

/// Application state for the pill and its panel.
pub struct PillApp {
    launch: PillLaunch,
    data_dir: PathBuf,
    settings: Settings,
    win: Option<Win>,
    shell: Shell,
    springs: Springs,
    images: Images,
    /// What the window was last placed for: open or closed, on which
    /// display, and for which look's form.
    placed: Option<(bool, Option<Monitor>, crate::ui::theme::Form, [i32; 2])>,
    /// The size in points the window was last asked to have.
    window_points: Vec2,
    /// The live blur behind a glass capsule, made the first time a glass
    /// look is drawn.
    backdrop: Option<backdrop::Backdrop>,
    /// True once making the blur has been tried, so a failure is not
    /// retried on every frame.
    backdrop_tried: bool,
    /// What the blur was last set to: whether it shows, its rectangle in
    /// screen pixels, and its corner radius in pixels.
    blur_key: Option<BlurKey>,
    /// How many more frames the window's place is checked after it was
    /// moved to a display with another scale, where Windows resizes it.
    settle: u8,
    /// The display the pill is on. `None` is the primary one, where it
    /// starts.
    monitor: Option<Monitor>,
    /// The same, shared with the thread that shows the other displays' bars.
    monitor_shared: ghost::Current,
    /// Displays the pointer has asked the pill to come to.
    monitor_moves: Receiver<Name>,
    /// True once the open panel has held the keyboard, so that losing it
    /// afterwards closes the panel.
    had_focus: bool,
    /// Requests to open or close from the hotkey and the controller chord.
    toggles: Receiver<()>,
    /// Requests from the icon in the notification area, and where the icon
    /// sends them.
    tray: (
        Sender<crate::tray::TrayCommand>,
        Receiver<crate::tray::TrayCommand>,
    ),
    /// When the panel last closed because another window took the
    /// keyboard. A click on the notification area's icon does that before
    /// the icon hears the click, so a click that came just after means
    /// close, not open again.
    closed_by_focus_at: Option<f64>,
    /// The focused pin on Home is picked up: the arrows or the D-pad move
    /// it until it is put down again.
    moving_pin: bool,
    /// A pin on Home the pointer is dragging.
    pin_drag: Option<shell::PinDrag>,
    pad_input: Option<Receiver<Nav>>,
    /// Controller steps from the control test hook, kept apart from the
    /// controller's own so they are known to come from the hook.
    control_navs: Vec<Nav>,
    /// True for a frame whose keys include some from the control test hook.
    hook_frame: bool,
    /// Where the press being carried out came from.
    input_source: admin::InputSource,
    /// The first of the two presses that start something as administrator.
    admin_confirm: admin::Confirm,
    /// The line asking for the second press, while it shows.
    admin_prompt: Option<String>,
    /// The games and apps that start with administrator rights, by id.
    admin_marks: HashSet<String>,
    /// A new set of those, being worked out on another thread.
    admin_marks_news: Option<Receiver<HashSet<String>>>,
    frames: u64,

    content: Content,
    /// True once the library has been read from disk.
    loaded: bool,
    /// The start-up read of the library is waiting for the full-screen
    /// game in front to leave.
    load_when_game_leaves: bool,
    /// A read under way. It brings `None` when nothing had changed.
    loading: Option<Receiver<Option<Content>>>,
    /// What earlier reads found, so that a later one is quick.
    reader: Arc<Mutex<content::Reader>>,
    /// A search for missing covers that is under way. It sends once, when
    /// it is done; if it has downloaded something, the library is read
    /// again.
    artwork: Option<Receiver<crate::artwork::Fetched>>,
    /// The coverless games the last search was started for.
    artwork_asked: Vec<String>,
    /// When the last search ended without an answer for every game, for
    /// want of a network.
    artwork_unanswered: Option<Instant>,
    /// Afterburner's readings and when they were taken. They are read
    /// again once a second while the pill is showing them.
    stats: crate::afterburner::Line,
    /// When the pictures are let go after the panel closed, to free the
    /// graphics memory they hold while a game runs.
    forget_at: Option<f64>,
    /// The program the owner was just asked about giving administrator
    /// rights; opening the same game again is the yes.
    admin_ask: Option<PathBuf>,
    /// A change of one game's cover that is under way.
    cover_change: Option<Receiver<Result<String, String>>>,
    browse: Browse,
    home: HomeFocus,
    /// What has been typed into the search field.
    query: String,
    results: Vec<Found>,
    /// The names to search, made when the library was read.
    search_index: search::Index,
    result_focus: usize,
    /// The quick commands among the results.
    commands: Vec<crate::commands::Row>,
    /// The apps with a window open, while "close" is typed.
    running: Option<Vec<crate::commands::Running>>,
    /// The result waiting for a second press, and when it was asked.
    command_confirm: Option<(usize, f64)>,
    /// What a command that is still working will come to.
    command_news: Option<Receiver<Result<String, String>>>,
    /// What each search opened last.
    picks: crate::commands::Picks,
    /// The Enter key is being held, and this press is only its repeat.
    enter_repeats: bool,
    /// Clickable areas from the last frame drawn.
    hits: Vec<Hit>,
    last_pointer: Option<Pos2>,
    /// True while the pointer is on the closed pill, which makes it grow
    /// from its sliver.
    hovering: bool,
    /// Test hook: the pointer taken as on the closed pill, or as off it,
    /// whatever the real pointer does. It never opens the panel.
    peek_forced: Option<bool>,
    /// Test hook: the real pointer is not there for this copy, so that
    /// someone using the PC does not take part in the test.
    pointer_ignored: bool,
    /// The Sound tab, while it is on screen.
    sound: Option<sound_tab::SoundTab>,
    /// The Tasks tab, which reads nothing unless it is on screen.
    tasks: tasks_tab::TasksTab,
    /// What the closed pill says about a game that hangs.
    hang: hung::HangNotice,
    /// What it offers once a game is over.
    offer: reopen::ReopenOffer,
    /// The apps that are open, on Home.
    open_row: open_row::OpenRow,
    opening: opening::Opening,
    /// What the Tasks tab's hotkeys asked for.
    tasks_asked: Receiver<hotkeys::Asked>,
    /// What others hear: the Sound tab's other page, and the sending.
    others: others::Others,
    /// The menu of a game or an app, while it is open.
    item_menu: Option<item_menu::ItemMenu>,
    /// The player on this PC, while the pill or the panel is in use.
    music: Option<song::Music>,
    /// Test hook: made-up songs are playing. A test copy never asks
    /// Windows about real ones.
    made_up_songs: bool,
    /// Test hook: egui has yet to be told that the pointer is not there.
    pointer_leaves: bool,
    /// Test hook: how many pointer events have reached the window.
    pointer_events: u64,
    /// When the pointer came to rest on the closed pill.
    hover_since: Option<f64>,
    /// False from a close until the pointer has left the pill, so that a
    /// pointer still resting there does not open the panel straight again.
    dwell_armed: bool,
    /// True while the panel is open because the pointer rested on the pill;
    /// it then closes when the pointer leaves it.
    opened_by_hover: bool,
    /// When the pointer left a panel it had opened by resting.
    left_since: Option<f64>,
    /// Where the panel was on the desktop before a tab changed its size, in
    /// pixels. The pointer there still counts as on the panel, until it has
    /// come onto the panel as it is now.
    held_area: Option<(i32, i32, i32, i32)>,
    /// Test hook: where the pointer is on the desktop, for a test copy. It
    /// never looks at the real one.
    control_cursor: Option<(i32, i32)>,
    /// True when a controller, not the keyboard or mouse, was used last.
    pad_last: bool,
    /// Wheel movement not yet turned into a step.
    wheel: f32,
    /// Until when the wheel, not small movements of the pointer, decides
    /// what is focused.
    wheel_until: f64,
    /// A short message and the time it disappears.
    toast: Option<(String, f64)>,
    /// The rectangle the window was last cut to.
    shape: (i32, i32, i32, i32),
    /// The hole last cut in that rectangle for Peek's page, in pixels
    /// within the window.
    hole: Option<(i32, i32, i32, i32)>,
    /// The colour the panel is washed with, taken from the focused game's
    /// cover. It is kept when the focus moves to something with no cover.
    tint: [u8; 3],
    /// Which row of the Desktop tab has the focus.
    desktop_focus: DesktopAction,
    /// Set when a change needs the library read from disk again.
    reload: bool,
    /// Which games the Library lists, and the games it lists: the
    /// library's own lists with the filter applied.
    library_filter: screens::LibraryFilter,
    shown_games: Vec<Game>,
    /// The control in focus on the Settings screen.
    settings_focus: DesktopAction,
    /// The section of Settings in use, and whether the focus is on the
    /// sections rather than on the choices of that one.
    section: settings_page::Section,
    on_sections: bool,
    /// Settings shows the hidden games and apps instead, from this one on.
    hidden_page: Option<usize>,
    /// The window for choosing a file, while it is open.
    picking: Option<picking::Picking>,
    /// The name of what was just added to that tab, until it is listed there
    /// and gets the focus.
    added: Option<(Screen, String)>,
    /// Test hook: where the answer of that window goes, which a test copy
    /// does not open.
    control_choice: Option<Sender<Option<PathBuf>>>,
    /// What the Desktop tab says about the icons, or why it cannot tidy.
    desktop_summary: String,
    /// Which desktop the Desktop tab works on, as last looked at.
    desktop_backend: desktop::Backend,
    /// A Tidy or Put back waiting for its second press, and when it was
    /// first pressed.
    desktop_confirm: Option<(DesktopAction, f64)>,
    /// A tidy-up of RustyFiles' desktop under way on another thread.
    desktop_job: Option<Receiver<Result<String, String>>>,
    /// Newer versions of Tiddy.
    updates: update_row::Updates,
    /// Whether Tiddy is registered to start at sign-in, as last checked.
    starts_at_sign_in: bool,
    /// A check of that registration in progress.
    autostart_check: Option<Receiver<bool>>,
    /// What the Optimize tab shows and which items are ticked.
    optimize: OptimizeState,
    /// Results arriving from a scan or a change running on another thread.
    optimize_news: Option<Receiver<OptimizeNews>>,
    /// Tiddy Peek's screen, and its thread while Peek is on.
    peek: peek_screen::PeekUi,
    music_tab: music_tab::MusicTab,
    /// What the owner wants changed while each game runs, and the notes
    /// kept for it.
    profiles: crate::profiles::Profiles,
    /// A game's own page, while it is open over Home or the Library.
    setup: Option<setup_page::Setup>,
    /// When this frame began, in seconds since the start.
    time: f64,

    /// Input queued by the control test hook.
    control_events: Vec<egui::Event>,
    /// The test hook held a modifier down last frame; it is let go now.
    control_modifiers: bool,
    snapshots: (Sender<String>, Receiver<String>),
    /// Test hook: take the graphics device away, as a reset of the card does.
    lose_graphics: bool,
    /// A timing run asked for through the test hook.
    bench: Option<bench::Bench>,
}

impl PillApp {
    pub fn new(cc: &eframe::CreationContext<'_>, launch: PillLaunch) -> Self {
        crate::quiet::name_this_thread("tiddy-ui");
        fonts::install(&cc.egui_ctx);
        let data_dir = store::data_dir();
        let settings: Settings = store::load(&data_dir, "settings.json");
        crate::diagnostics::start(&data_dir, settings.diagnostic_log);
        crate::afterburner::set_shown(settings.readings);
        crate::afterburner::set_enabled(settings.show_readings);
        // A Brave window left behind by an older Tiddy is closed.
        crate::peek::close_old_window(&data_dir);
        // The sound a game's profile changed before a crash is put back.
        crate::profiles::keeper::start(&data_dir);

        let (toggle_tx, toggles) = channel();
        let win = Win::new(cc).map(|win| win.with_home_requests(toggle_tx));
        // Windows 11 draws its own border and rounded corners round every
        // window; the panel draws its own shape instead. The window's own
        // surface is kept black, which shows as see-through, so only what
        // the panel draws is seen.
        if let Some(win) = &win {
            win.remove_system_frame();
            win.keep_surface_black();
        }
        // Spotifast's window, left behind by the last Tiddy, is put away.
        let own = win.as_ref().map_or(0, Win::raw);
        let music_tab = music_tab::MusicTab::resume(&cc.egui_ctx, own, &data_dir);
        let mut pad_input = None;
        let (tasks_tx, tasks_asked) = channel();
        let hang = hung::HangNotice::default();
        let offer = reopen::ReopenOffer::default();
        if let Some(win) = &win {
            // The exit hotkey closes Tiddy; the home hotkey and the
            // controller chord ask the pill to open or close.
            // Those of the Tasks tab bring that up; a test copy leaves them
            // to the Tiddy in use.
            if launch.control.is_none() {
                hotkeys::set_tasks_keys(tasks_tab::chords(&settings));
            }
            let _ = hotkeys::spawn(win.clone(), &settings.home_hotkey, &settings.exit_hotkey, tasks_tx);
            let (tx, rx) = channel();
            pad::spawn(win.clone(), tx, settings.chord_hold_ms);
            pad_input = Some(rx);
            fullscreen::set_hide_over_games(settings.hide_over_games);
            fullscreen::watch(win.clone(), hang.teller(), offer.teller());
        }
        let monitor_shared = ghost::Current::default();
        let home = (launch.control.is_some() && launch.control_second)
            .then(monitors::second_display)
            .flatten()
            .map(|display| display.name);
        crate::placement::start(&cc.egui_ctx, home);
        let monitor = crate::placement::display().map(|display| display.monitor);
        let (move_tx, monitor_moves) = channel();
        if let Some(win) = &win
            && (launch.control.is_none() || launch.control_ghosts)
        {
            ghost::start(win.clone(), monitor_shared.clone(), move_tx);
        }
        if let Some(dir) = launch.control.as_ref().filter(|_| launch.control_quiet) {
            watch_control_folder(dir, cc.egui_ctx.clone());
        }
        let stats = {
            let ctx = cc.egui_ctx.clone();
            let shown = win.clone();
            crate::afterburner::watch(
                move || shown.as_ref().is_none_or(|win| !win.is_hidden()),
                // One frame for a new reading. A plain repaint request makes
                // egui draw two frames, the second to let layout settle,
                // which a line of text does not need.
                move || ctx.request_repaint_after(Duration::from_millis(1)),
            )
        };
        let tray = channel();
        // Switches the owner left on are applied again at start.
        if settings.hide_taskbar {
            taskbar::hide(settings.taskbar_auto_hide_before);
        } else if launch.control.is_none() {
            taskbar::undo_leftover();
        }
        if settings.keep_tidy {
            desktop::set_keep_tidy(true, data_dir.clone(), settings.clone());
        }
        let pretend = launch.update_from.clone().filter(|_| launch.control.is_some());
        let app = Self {
            launch,
            updates: update_row::Updates::load(&data_dir, pretend),
            picks: store::load(&data_dir, quick::PICKS_FILE),
            profiles: crate::profiles::Profiles::load(&data_dir),
            data_dir,
            settings,
            win,
            shell: Shell::new(),
            springs: Springs::default(),
            images: Images::default(),
            placed: None,
            window_points: Vec2::ZERO,
            backdrop: None,
            backdrop_tried: false,
            blur_key: None,
            settle: 0,
            monitor,
            monitor_shared,
            monitor_moves,
            had_focus: false,
            toggles,
            tray,
            closed_by_focus_at: None,
            moving_pin: false,
            pin_drag: None,
            pad_input,
            control_navs: Vec::new(),
            hook_frame: false,
            input_source: admin::InputSource::Hook,
            admin_confirm: admin::Confirm::default(),
            admin_prompt: None,
            admin_marks: HashSet::new(),
            admin_marks_news: None,
            frames: 0,
            content: Content::default(),
            loaded: false,
            load_when_game_leaves: false,
            loading: None,
            reader: Arc::default(),
            artwork: None,
            artwork_asked: Vec::new(),
            artwork_unanswered: None,
            cover_change: None,
            admin_ask: None,
            stats,
            forget_at: None,
            browse: Browse::default(),
            home: HomeFocus::default(),
            query: String::new(),
            results: Vec::new(),
            search_index: search::Index::default(),
            result_focus: 0,
            commands: Vec::new(),
            running: None,
            command_confirm: None,
            command_news: None,
            enter_repeats: false,
            hits: Vec::new(),
            last_pointer: None,
            hovering: false,
            peek_forced: None,
            pointer_ignored: false,
            sound: None,
            tasks: tasks_tab::TasksTab::default(),
            hang,
            offer,
            tasks_asked,
            others: others::Others::default(),
            item_menu: None,
            open_row: open_row::OpenRow::default(),
            opening: opening::Opening::default(),
            music: None,
            made_up_songs: false,
            pointer_leaves: false,
            pointer_events: 0,
            hover_since: None,
            dwell_armed: true,
            opened_by_hover: false,
            left_since: None,
            held_area: None,
            control_cursor: None,
            wheel: 0.0,
            pad_last: false,
            wheel_until: 0.0,
            toast: None,
            shape: (0, 0, 0, 0),
            hole: None,
            tint: [70, 70, 70],
            desktop_focus: DesktopAction::Tidy,
            reload: false,
            library_filter: screens::LibraryFilter::All,
            shown_games: Vec::new(),
            settings_focus: DesktopAction::Look,
            section: settings_page::Section::default(),
            on_sections: true,
            hidden_page: None,
            picking: None,
            control_choice: None,
            added: None,
            desktop_summary: String::new(),
            desktop_backend: desktop::Backend::Explorer,
            desktop_confirm: None,
            desktop_job: None,
            starts_at_sign_in: false,
            autostart_check: None,
            optimize: OptimizeState::default(),
            optimize_news: None,
            peek: peek_screen::PeekUi::default(),
            music_tab,
            setup: None,
            time: 0.0,
            control_events: Vec::new(),
            control_modifiers: false,
            snapshots: channel(),
            lose_graphics: false,
            bench: None,
        };
        app.place_tray_icon();
        let mut app = app;
        app.browse.tasks = app.settings.tasks;
        app.apply_hang_notice();
        if app.settings.peek {
            app.start_peek(&cc.egui_ctx);
        }
        app
    }

    /// Starts Tiddy Peek's thread and puts its screen on the rail. Nothing
    /// of Peek runs until this is called.
    fn start_peek(&mut self, ctx: &egui::Context) -> bool {
        let Some(own) = self.win.as_ref().map(Win::raw) else {
            return false;
        };
        let started =
            self.peek
                .start(ctx, own, &self.data_dir, &self.settings, &self.content.all_games);
        self.browse.peek = started;
        started
    }

    /// Stops Tiddy Peek: every window it moved is put back, its shortcuts
    /// are let go and its thread ends.
    fn stop_peek(&mut self, ctx: &egui::Context) {
        self.peek.stop();
        self.browse.peek = false;
        if self.browse.screen == Screen::Peek {
            self.go(Screen::Settings, ctx);
        }
    }

    /// Adds the icon to the notification area or takes it away, as the
    /// owner chose.
    fn place_tray_icon(&self) {
        match &self.win {
            Some(win) if self.settings.tray_icon => {
                crate::tray::add(
                    win.raw(),
                    tray_tip(self.launch.control.is_some()),
                    self.tray.0.clone(),
                    win.context().clone(),
                );
            }
            _ => crate::tray::remove(),
        }
    }

    /// Carries out what the notification area's icon asked for.
    fn take_tray_commands(&mut self, ctx: &egui::Context, now: f64) {
        use crate::tray::TrayCommand;
        let commands: Vec<TrayCommand> = self.tray.1.try_iter().collect();
        for command in commands {
            if command == TrayCommand::Quit {
                quit();
            }
            if let Some(win) = &self.win {
                // The pill may be hidden for a full-screen program.
                win.show_quietly();
            }
            match command {
                TrayCommand::Toggle => {
                    let since = self.closed_by_focus_at.map(|at| now - at);
                    match tray_click(self.shell.wants_open(), since) {
                        Some(true) => self.open(ctx),
                        Some(false) => self.close(true),
                        None => {}
                    }
                }
                TrayCommand::Open => self.open(ctx),
                TrayCommand::Settings => {
                    self.open(ctx);
                    self.go(Screen::Settings, ctx);
                }
                TrayCommand::Quit => {}
            }
        }
    }

    // ----- reading the library -------------------------------------------

    /// Starts reading the library on a background thread. If a read is
    /// already running, another follows it, since it may have read the disk
    /// before the change that asked for this one.
    fn start_loading(&mut self, ctx: &egui::Context) {
        self.load(ctx, false);
    }

    /// Starts reading the library, as [`Self::start_loading`] does. A read
    /// nobody is waiting for (`unasked`), such as the one at start-up, runs
    /// at background priority.
    fn load(&mut self, ctx: &egui::Context, unasked: bool) {
        self.load_when_game_leaves = false;
        if self.loading.is_some() {
            self.reload = true;
            return;
        }
        self.read_library(ctx, move |reader, data_dir, settings| {
            if unasked {
                crate::quiet::background_work();
            }
            Some(reader.load(data_dir, settings))
        });
    }

    /// Looks, on a background thread, whether anything the panel shows has
    /// changed since it was last read, and reads it again if so.
    fn load_if_changed(&mut self, ctx: &egui::Context) {
        if !self.loaded || self.loading.is_some() {
            return self.start_loading(ctx);
        }
        self.read_library(ctx, |reader, data_dir, settings| {
            reader.load_if_changed(data_dir, settings)
        });
    }

    fn read_library(
        &mut self,
        ctx: &egui::Context,
        read: impl FnOnce(&mut content::Reader, &Path, &Settings) -> Option<Content> + Send + 'static,
    ) {
        let (tx, rx) = channel();
        let reader = Arc::clone(&self.reader);
        let data_dir = self.data_dir.clone();
        let settings = self.settings.clone();
        let ctx = ctx.clone();
        crate::quiet::spawn("tiddy-library", move || {
            // Only one read runs at a time, so this never waits.
            let found = reader
                .lock()
                .ok()
                .and_then(|mut reader| read(&mut reader, &data_dir, &settings));
            let _ = tx.send(found);
            ctx.request_repaint();
        });
        self.loading = Some(rx);
    }

    /// Works out the games the Library lists from the filter.
    fn apply_library_filter(&mut self) {
        let filter = self.library_filter;
        self.shown_games = self
            .content
            .all_games
            .iter()
            .filter(|game| filter.keeps(game))
            .cloned()
            .collect();
    }

    /// Moves the Library on to its next filter.
    fn next_library_filter(&mut self, now: f64) {
        self.library_filter = self.library_filter.next();
        self.apply_library_filter();
        self.browse.library.focus = 0;
        self.browse.library.scroll = 0.0;
        self.browse.library.free = false;
        self.say(format!("Showing: {}", self.library_filter.title()), now);
    }

    /// Takes in a finished read, keeping the Home focus on the same items
    /// where they still exist.
    fn finish_loading(&mut self) {
        use std::sync::mpsc::TryRecvError;

        let loaded = match self.loading.as_ref().map(Receiver::try_recv) {
            Some(Ok(loaded)) => loaded,
            Some(Err(TryRecvError::Disconnected)) => None,
            Some(Err(TryRecvError::Empty)) | None => return,
        };
        self.loading = None;
        // Nothing has changed: what is shown stays as it is.
        let Some(loaded) = loaded else {
            return;
        };
        let game = self.content.games.get(self.home.game).map(|g| g.id.clone());
        let app = self.content.apps.get(self.home.app).map(|a| a.id.clone());
        self.content = loaded;
        self.loaded = true;
        self.apply_library_filter();
        self.home.game = game
            .and_then(|id| self.content.games.iter().position(|g| g.id == id))
            .unwrap_or(0);
        self.home.app = app
            .and_then(|id| self.content.apps.iter().position(|a| a.id == id))
            .unwrap_or(0);
        if self.content.games.is_empty() && !self.content.apps.is_empty() {
            self.home.zone = Zone::Apps;
        }
        self.focus_added();
        self.search_index = search::Index::new(
            self.content.all_games.iter().map(|game| game.name.as_str()),
            self.content.all_apps.iter().map(|app| app.name.as_str()),
        );
        self.update_results();
        self.look_for_music();
        self.peek.games_changed(&self.content.all_games);
        crate::profiles::keeper::update(&self.data_dir, &self.profiles, &self.content.all_games);
        self.refresh_admin_marks();
    }

    /// Looks for covers for the games that have none, on a background
    /// thread, and reads the library again once any has arrived.
    fn look_for_artwork(&mut self, ctx: &egui::Context) {
        use std::sync::mpsc::TryRecvError;

        match self.artwork.as_ref().map(Receiver::try_recv) {
            Some(Ok(fetched)) => {
                self.artwork = None;
                self.artwork_unanswered = fetched.again.then(Instant::now);
                if fetched.any {
                    self.start_loading(ctx);
                }
                return;
            }
            Some(Err(TryRecvError::Empty)) => return,
            Some(Err(TryRecvError::Disconnected)) => self.artwork = None,
            None => {}
        }
        // Hidden games are not seen, so nothing is looked up for them.
        let coverless = || self.content.all_games.iter().filter(|game| game.cover.is_none());
        if !self.loaded || self.loading.is_some() || coverless().next().is_none() {
            return;
        }
        // Asked once for each set of coverless games, not every frame; and
        // again a good while after a search that found no network.
        let asked = coverless().map(|game| &game.id).eq(self.artwork_asked.iter());
        let retry = self
            .artwork_unanswered
            .is_some_and(|since| since.elapsed() >= ARTWORK_RETRY);
        if asked && !(retry && self.shell.window_open()) {
            return;
        }
        self.artwork_unanswered = None;
        let games: Vec<crate::model::Game> = coverless().cloned().collect();
        let ids: Vec<String> = games.iter().map(|game| game.id.clone()).collect();
        self.artwork_asked = ids;
        let (tx, rx) = channel();
        let data_dir = self.data_dir.clone();
        let ctx = ctx.clone();
        crate::quiet::spawn("tiddy-artwork", move || {
            // Nobody waits for covers: they show when they arrive.
            crate::quiet::background_work();
            let fetched = crate::artwork::fetch_missing(&data_dir, &games);
            if tx.send(fetched).is_ok() && fetched.any {
                ctx.request_repaint();
            }
        });
        self.artwork = Some(rx);
    }

    // ----- opening and closing -------------------------------------------

    /// Resizes and moves the window to suit the shell's phase.
    ///
    /// The window's size depends on the look, since a floating capsule needs
    /// room round it, so a change of look while running places it again.
    fn place_window(&mut self, ctx: &egui::Context) {
        // The display may have changed since the last frame.
        if let Some(display) = crate::placement::display()
            && self.monitor.replace(display.monitor) != Some(display.monitor)
        {
            self.peek.send(crate::peek::service::Command::Displays);
        }
        let open = self.shell.window_open();
        let form = self.settings.look.theme().form;
        let notice = !open && (self.notice_is_up() || self.hang.grown > 0.0);
        let panel = if notice { geometry::NOTICE } else { self.panel_size(form) };
        let size = if open {
            geometry::open_window_size(panel, form)
        } else if notice {
            geometry::open_window_size(geometry::NOTICE, form)
        } else {
            geometry::window_size(false, form)
        };
        let key = [panel.x.round() as i32, panel.y.round() as i32];
        self.window_points = match self.monitor {
            Some(monitor) => size.min(crate::placement::points(monitor)),
            None => geometry::sized_window_rect(display_rect(self.launch.display), size).size(),
        };
        if self.placed == Some((open, self.monitor, form, key)) {
            // Moving to a display with another scale makes Windows resize
            // the window on its own; put it right for a few frames after.
            if self.settle > 0 {
                self.settle -= 1;
                if let Some(win) = &self.win {
                    win.check_place();
                }
                ctx.request_repaint();
            }
            return;
        }
        // A tab of another size: the edge may move away from under the
        // pointer that chose the tab, which must not close the panel.
        if open
            && let Some((true, monitor, _, _)) = self.placed
            && monitor == self.monitor
        {
            self.held_area = self.held_area.or_else(|| self.panel_area());
        }
        self.placed = Some((open, self.monitor, form, key));
        match &self.win {
            // Placed in the display's own pixels.
            Some(win) => {
                win.hang((size.x, size.y));
                self.settle = 6;
                ctx.request_repaint();
            }
            None => {
                let rect = geometry::sized_window_rect(display_rect(self.launch.display), size);
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(rect.size()));
                ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(rect.min));
            }
        }
    }

    /// Where the panel is drawn on the desktop, in pixels: left, top, right
    /// and bottom.
    fn panel_area(&self) -> Option<(i32, i32, i32, i32)> {
        let (x, y, _, _) = self.win.as_ref()?.screen_rect()?;
        let (left, top, right, bottom) = self.shape;
        Some((x + left, y + top, x + right, y + bottom))
    }

    /// Whether the pointer is over the open panel although the window has
    /// not been told so. Windows says the pointer has left when the window
    /// under it changes its size or gets a hole, and then says nothing more
    /// until the pointer moves.
    fn pointer_still_on_panel(&mut self) -> bool {
        let cursor = if self.launch.control.is_some() { self.control_cursor } else { crate::win::cursor() };
        let Some(cursor) = cursor else {
            return false;
        };
        let on_panel = self.panel_area().is_some_and(|area| geometry::holds(area, cursor));
        if on_panel && self.settle == 0 {
            self.held_area = None;
        }
        on_panel || self.held_area.is_some_and(|area| geometry::holds(area, cursor))
    }

    /// The open panel's size in points: larger on the Peek and Music tabs, as
    /// the owner chose and as the display allows, and the ordinary size
    /// elsewhere.
    fn panel_size(&self, form: crate::ui::theme::Form) -> Vec2 {
        let large = match self.browse.screen {
            Screen::Peek => self.peek.running(),
            Screen::Music => self.browse.music,
            _ => false,
        };
        if !large {
            return geometry::PANEL;
        }
        let display = match self.monitor {
            Some(monitor) => crate::placement::points(monitor),
            None => Vec2::new(self.launch.display[0], self.launch.display[1]),
        };
        geometry::peek_panel(self.settings.peek_size.index(), display, form)
    }

    /// Puts the live blur behind the `capsule`, drawn in `window` with
    /// corners of `radius` points, or hides it. It shows only for a glass
    /// look, while the capsule is more than the resting sliver (`amount`
    /// above zero), and while no full-screen program is in front. It is made
    /// the first time a glass look needs it.
    ///
    /// Windows is told only when one of those, the capsule's place or the
    /// window's place has changed, so an idle pill costs nothing here.
    fn place_blur(&mut self, ctx: &egui::Context, window: Rect, capsule: Rect, radius: f32, amount: f32) {
        let glass = self.settings.look.theme().glass.is_some();
        let scale = ctx.pixels_per_point();
        // From Windows itself: the toolkit's own note of it comes late after
        // a change of displays.
        let origin = self.win.as_ref().and_then(Win::screen_rect).map(|(x, y, _, _)| (x, y));
        let (left, top, right, bottom) = geometry::to_pixels(capsule, window, scale);
        let wanted = glass
            && amount > 0.0
            && !self.win.as_ref().is_some_and(Win::is_hidden)
            && !fullscreen::full_screen_in_front();
        let rect = origin.map(|(x, y)| (x + left, y + top, right - left, bottom - top));
        let key = (wanted, rect, (radius * scale).round() as i32);
        // The watching thread hides the blur too, without a word here.
        let as_wanted = self
            .backdrop
            .as_ref()
            .is_none_or(|blur| blur.is_showing() == (wanted && rect.is_some()));
        if self.blur_key == Some(key) && as_wanted {
            return;
        }
        self.blur_key = Some(key);
        if glass && self.backdrop.is_none() && !self.backdrop_tried {
            self.backdrop_tried = true;
            self.backdrop = self.win.as_ref().and_then(|win| backdrop::Backdrop::create(win.raw()));
        }
        let Some(blur) = &mut self.backdrop else {
            return;
        };
        match rect.filter(|_| wanted) {
            Some(rect) => {
                blur.set_rect(rect, radius * scale);
                blur.show();
            }
            None => blur.hide(),
        }
    }

    /// Whether the live blur is running, for the Settings screen.
    fn blur_state(&self) -> BlurState {
        match &self.backdrop {
            None if self.backdrop_tried => BlurState::Unavailable,
            _ if fullscreen::full_screen_in_front() => BlurState::FullScreen,
            Some(blur) if blur.is_showing() => BlurState::On,
            _ => BlurState::Off,
        }
    }

    /// Moves the pill to the display whose top edge the pointer went to.
    /// Only a closed pill moves.
    fn follow_pointer(&mut self) {
        let Some(to) = self.monitor_moves.try_iter().last() else {
            return;
        };
        if self.shell.phase() != Phase::Closed
            || crate::placement::display().is_some_and(|display| display.name == to)
        {
            return;
        }
        crate::placement::move_to(to);
        if let Ok(mut shared) = self.monitor_shared.lock() {
            *shared = Some(to);
        }
        // The bars move round: the one on the new display goes, and the
        // display the pill left gets one.
        crate::quiet::ring();
    }

    fn open(&mut self, ctx: &egui::Context) {
        self.open_with(ctx, true);
    }

    /// Opens the panel. With `take_keyboard` false the window in use keeps
    /// the keyboard, which is how the panel opens under a resting pointer:
    /// a full-screen game would minimize itself if it lost the keyboard.
    /// A click on the panel gives it the keyboard afterwards.
    fn open_with(&mut self, ctx: &egui::Context, take_keyboard: bool) {
        if self.shell.wants_open() {
            return;
        }
        self.shell.open();
        self.had_focus = false;
        // Start on Home with an empty search, and with fresh contents; or
        // on the Peek or Music tab again, if the panel was left there.
        let back_to_peek = self.browse.screen == Screen::Peek && self.peek.running();
        let back_to_music = self.browse.screen == Screen::Music && self.browse.music;
        self.browse.go(if back_to_peek {
            Screen::Peek
        } else if back_to_music {
            Screen::Music
        } else {
            Screen::Home
        });
        self.query.clear();
        self.update_results();
        self.load_if_changed(ctx);
        self.forget_at = None;
        if let Some(win) = &self.win {
            // Whether a game is in front decides whether the panel may have
            // the blur behind it. It is looked at now, before the panel
            // takes the keyboard, rather than up to a second late.
            fullscreen::check_now(win.raw());
            win.set_panel_open(true);
            if take_keyboard {
                win.take_focus();
            } else {
                win.note_foreground();
            }
        }
        self.look_for_update_if_due();
        // The page of a game is still open only when the panel opens over
        // that game again.
        if let Some(setup) = &self.setup {
            use crate::peek::{games, window};
            let front = self.win.as_ref().map_or(0, Win::previous_foreground);
            let matches: Vec<_> = self.content.all_games.iter().map(games::GameMatch::of).collect();
            let program = window::program_of(window::process_id(front));
            if games::game_for(&matches, &program).is_none_or(|game| game.id != setup.game) {
                self.leave_setup(self.time);
            }
        }
        if back_to_music {
            self.enter_music(ctx, false);
        }
        if back_to_peek {
            let front = self.win.as_ref().map_or(0, Win::previous_foreground);
            self.peek.refresh(front, &self.content.all_games, &self.profiles);
        }
    }

    /// Where `page` (in points within `window`) is on the desktop, in
    /// pixels; `None` until the window has the size it was asked to have,
    /// so the page is never placed for a panel that is about to change.
    fn page_on_desktop(&self, window: Rect, page: Rect, scale: f32) -> Option<crate::peek::window::Rect> {
        if (window.size() - self.window_points).abs().max_elem() > 1.0 {
            return None;
        }
        let (x, y, width, height) = self.win.as_ref()?.screen_rect()?;
        let near = |px: i32, points: f32| (px - (points * scale).round() as i32).abs() <= 2;
        if !near(width, window.width()) || !near(height, window.height()) {
            return None;
        }
        let (left, top, right, bottom) = geometry::to_pixels(page, window, scale);
        Some(crate::peek::window::Rect::new(x + left, y + top, x + right, y + bottom))
    }

    /// Puts Peek's page or Spotifast's window away, if one is shown, before the panel closes or
    /// leaves the Peek tab: the hole in the window is closed first, so the
    /// page is never seen through the panel, and the keyboard goes back to
    /// the window that had it if the page had taken it.
    fn put_page_away(&mut self) {
        if self.hole.take().is_some()
            && let Some(win) = &self.win
        {
            win.set_shape(self.shape);
        }
        let return_to = self.win.as_ref().map_or(0, Win::previous_foreground);
        self.peek.park(return_to);
        self.music_tab.park(return_to);
    }

    /// Cuts the window to `shape`, less `hole` for the page, both in
    /// pixels within the window, unless it is already cut so. Every frame
    /// `draw` draws ends in exactly one call, whatever it shows.
    fn cut_window(&mut self, shape: (i32, i32, i32, i32), hole: Option<(i32, i32, i32, i32)>) {
        if (shape, hole) == (self.shape, self.hole) {
            return;
        }
        self.shape = shape;
        self.hole = hole;
        if let Some(win) = &self.win {
            win.set_shape_with_hole(shape, hole);
        }
    }

    /// Opens the panel on the Peek tab with the keyboard, as the Peek
    /// shortcut asks; pressed again while the tab shows, it closes.
    fn open_on_peek(&mut self, ctx: &egui::Context) {
        if !self.peek.running() {
            return;
        }
        if self.shell.wants_open() && self.browse.screen == Screen::Peek {
            self.close(true);
            return;
        }
        if let Some(win) = &self.win
            && win.is_hidden()
        {
            win.show_quietly();
        }
        if self.shell.wants_open() {
            if let Some(win) = &self.win {
                win.take_focus();
            }
        } else {
            self.browse.screen = Screen::Peek;
            self.open(ctx);
        }
        self.go(Screen::Peek, ctx);
        self.opened_by_hover = false;
    }

    /// Closes the panel. `hand_back` returns the keyboard to the window that
    /// had it; it is false when something was just started, since that
    /// program should get the keyboard instead.
    fn close(&mut self, hand_back: bool) {
        if !self.shell.wants_open() {
            return;
        }
        self.shell.close();
        self.put_page_away();
        // The page of a game stays for the next opening, with its notes
        // saved.
        self.rest_setup(self.time);
        self.item_menu = None;
        self.opening.leave();
        self.tasks.leave();
        self.leave_hidden_page();
        self.admin_confirm.cancel();
        self.drop_admin_prompt();
        self.moving_pin = false;
        self.pin_drag = None;
        self.opened_by_hover = false;
        self.left_since = None;
        self.held_area = None;
        self.hover_since = None;
        self.dwell_armed = false;
        if let Some(win) = &self.win {
            win.set_panel_open(false);
            if hand_back {
                win.give_focus_back();
            }
        }
    }

    fn toggle(&mut self, ctx: &egui::Context) {
        if self.shell.wants_open() {
            self.close(true);
        } else {
            self.open(ctx);
        }
    }

    // ----- actions --------------------------------------------------------

    /// Shows `text` briefly in the panel's bottom row.
    fn say(&mut self, text: impl Into<String>, now: f64) {
        self.toast = Some((text.into(), now + 3.0));
    }

    fn complain(&mut self, error: String, now: f64) {
        self.toast = Some((error, now + 7.0));
    }

    /// Starts `game` and closes the panel. When Tiddy started the game's
    /// process itself, nothing more is needed; the pill is already there
    /// when the game ends.
    fn start_game(&mut self, game: &Game, now: f64) {
        if self.launch.control.is_some() {
            return self.say(format!("A test copy does not start {}", game.name), now);
        }
        // While Tiddy has administrator rights it passes them on only to
        // programs the owner has allowed, asked once per program.
        if let Some(exe) = launch::needs_approval(game) {
            if self.admin_ask.as_ref() != Some(&exe) {
                self.admin_ask = Some(exe);
                return self.complain(
                    format!(
                        "{} asks for administrator rights. Open it again to allow that from now on.",
                        game.name
                    ),
                    now,
                );
            }
            self.admin_ask = None;
            if let Err(error) = launch::allow(&exe) {
                return self.complain(error, now);
            }
            self.refresh_admin_marks();
        }
        let (wanted, data_dir) = (game.clone(), self.data_dir.clone());
        self.open_away(&game.name, move || launch::game(&wanted, &data_dir).map(drop), now);
    }

    /// Opens `app` and closes the panel.
    fn open_app(&mut self, app: &App, now: f64) {
        // Spotifast opens here, on its own tab.
        if self.browse.music
            && crate::spotifast::is_it(app)
            && let Some(ctx) = self.win.as_ref().map(|win| win.context().clone())
        {
            self.query.clear();
            self.update_results();
            return self.go(Screen::Music, &ctx);
        }
        if self.launch.control.is_some() {
            return self.say(format!("A test copy does not open {}", app.name), now);
        }
        let (wanted, data_dir) = (app.clone(), self.data_dir.clone());
        let job = move || {
            if wanted.id == FILES_ID {
                launch::open_as_user(wanted.shortcut.as_os_str())
                    .map_err(|_| format!("Files could not be opened: {}", wanted.shortcut.display()))
            } else {
                launch::app(&wanted, &data_dir)
            }
        };
        self.open_away(&app.name, job, now);
    }

    // ----- administrator rights -------------------------------------------

    /// The focused game or app on Home, the Library or Apps, with a key
    /// naming it and the place it is shown in.
    fn focused_item(&self) -> Option<(String, ItemRef<'_>)> {
        if self.setup.is_some() {
            return self.setup_admin_item();
        }
        let c = &self.content;
        let searching = self.browse.screen == Screen::Home && !self.query.is_empty();
        let item = match self.browse.screen {
            Screen::Home if searching => match *self.results.get(self.result_focus)? {
                Found::Game(i) => ItemRef::Game(c.all_games.get(i)?),
                Found::App(i) => ItemRef::App(c.all_apps.get(i)?),
                Found::Command(_) => return None,
            },
            Screen::Home => match self.home.zone {
                Zone::Games => ItemRef::Game(c.games.get(self.home.game)?),
                Zone::Apps => ItemRef::App(c.apps.get(self.home.app)?),
                Zone::Open => return None,
            },
            Screen::Library => match screens::library_item(&self.shown_games, self.browse.library.focus)? {
                LibraryItem::Game(game) => ItemRef::Game(game),
                _ => return None,
            },
            Screen::Apps => ItemRef::App(c.all_apps.get(self.browse.apps.focus)?),
            _ => return None,
        };
        let id = match item {
            ItemRef::Game(game) => &game.id,
            ItemRef::App(app) => &app.id,
        };
        Some((format!("{:?}:{searching}:{id}", self.browse.screen), item))
    }

    /// The focused item and the program behind it.
    fn focused_program(&self) -> Option<FocusedProgram> {
        let (key, item) = self.focused_item()?;
        Some(match item {
            ItemRef::Game(game) => FocusedProgram {
                key,
                id: game.id.clone(),
                name: game.name.clone(),
                game: true,
                plan: admin::plan_game(game),
            },
            ItemRef::App(app) => FocusedProgram {
                key,
                id: app.id.clone(),
                name: app.name.clone(),
                game: false,
                plan: admin::plan_app(app),
            },
        })
    }

    /// Run as administrator, once: the first press asks, and a second on
    /// the same item within a few seconds starts it with administrator
    /// rights. Nothing is remembered.
    fn admin_once(&mut self, now: f64) {
        let Some(focused) = self.focused_program() else {
            return;
        };
        let program = match focused.plan {
            Ok(program) => program,
            Err(why) => {
                self.admin_confirm.cancel();
                return self.say(why.reason(&focused.name), now);
            }
        };
        let press = self.admin_confirm.press(
            &focused.key,
            admin::Intent::RunOnce,
            &program.exe,
            now,
            self.input_source,
            trimmer::windows::is_elevated(),
        );
        match press {
            admin::Press::Armed => self.ask_again(
                format!("Press again to run {} as administrator", program.shown()),
                now,
            ),
            admin::Press::Refused => self.refuse_admin(now),
            admin::Press::Confirmed => {
                self.drop_admin_prompt();
                match admin::start(&program) {
                    Ok(_) => {
                        if focused.game {
                            let unix = std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .map_or(0, |since| since.as_secs());
                            usage::record_game(&self.data_dir, &focused.id, unix);
                        } else {
                            usage::record_app(&self.data_dir, &focused.id);
                        }
                        self.close(false);
                    }
                    Err(error) => self.complain(error, now),
                }
            }
        }
    }

    /// Always run as administrator: puts the focused item's program on the
    /// list of programs that start with administrator rights, after two
    /// presses, or takes it off at once. The list is under Program Files,
    /// so only Tiddy running as administrator can change it.
    fn admin_always(&mut self, now: f64) {
        let Some(focused) = self.focused_program() else {
            return;
        };
        let program = match focused.plan {
            Ok(program) => program,
            Err(why) => {
                self.admin_confirm.cancel();
                return self.say(why.reason(&focused.name), now);
            }
        };
        let elevated = trimmer::windows::is_elevated();
        if !elevated {
            self.admin_confirm.cancel();
            return self.complain(
                "Only Tiddy running as administrator can change this: turn on Run as administrator in Settings."
                    .to_owned(),
                now,
            );
        }
        if launch::is_always_admin(&program.exe) {
            self.admin_confirm.cancel();
            match launch::disallow(&program.exe) {
                Ok(()) => self.say(
                    format!("{} will start with your ordinary rights again", focused.name),
                    now,
                ),
                Err(error) => self.complain(format!("The list could not be changed: {error}"), now),
            }
            return self.refresh_admin_marks();
        }
        let press = self.admin_confirm.press(
            &focused.key,
            admin::Intent::Always,
            &program.exe,
            now,
            self.input_source,
            elevated,
        );
        match press {
            admin::Press::Armed => self.ask_again(
                format!("Press again to always run {} as administrator", program.name()),
                now,
            ),
            admin::Press::Refused => self.refuse_admin(now),
            admin::Press::Confirmed => {
                self.drop_admin_prompt();
                match launch::allow(&program.exe) {
                    Ok(()) => self.say(
                        format!("{} will always start as administrator", focused.name),
                        now,
                    ),
                    Err(error) => {
                        self.complain(format!("The list could not be changed: {error}"), now);
                    }
                }
                self.refresh_admin_marks();
            }
        }
    }

    /// Shows the line asking for the second press, for as long as the
    /// first one waits.
    fn ask_again(&mut self, text: String, now: f64) {
        self.toast = Some((text.clone(), now + admin::CONFIRM_SECONDS));
        self.admin_prompt = Some(text);
    }

    /// Takes away the line asking for the second press, if it shows.
    fn drop_admin_prompt(&mut self) {
        if let Some(prompt) = self.admin_prompt.take()
            && self.toast.as_ref().is_some_and(|(text, _)| *text == prompt)
        {
            self.toast = None;
        }
    }

    fn refuse_admin(&mut self, now: f64) {
        self.drop_admin_prompt();
        self.complain(
            "Starting something as administrator takes a press of a real key or button.".to_owned(),
            now,
        );
    }

    /// Once a frame: lets a waiting first press go when the focus moves or
    /// its time is up, shows what Windows said about a request that
    /// finished, and takes in a new set of items marked as starting with
    /// administrator rights.
    fn follow_admin(&mut self, now: f64) {
        self.follow_item_menu();
        self.follow_opening(now);
        if self.admin_confirm.is_armed() {
            let focused = self.focused_item().map(|(key, _)| key);
            if self.admin_confirm.follow(focused.as_deref(), now) {
                self.drop_admin_prompt();
            }
        }
        for notice in admin::take_notices() {
            self.complain(notice, now);
        }
        if let Some(marks) = self.admin_marks_news.as_ref().and_then(|news| news.try_recv().ok()) {
            self.admin_marks = marks;
            self.admin_marks_news = None;
        }
    }

    /// Works out, on another thread, which games and apps start with
    /// administrator rights, for the marks on them. Nothing is followed
    /// while the list is empty.
    fn refresh_admin_marks(&mut self) {
        let list = launch::allowed_list();
        if list.is_empty() {
            self.admin_marks.clear();
            self.admin_marks_news = None;
            return;
        }
        let c = &self.content;
        let games: Vec<Game> = c.all_games.clone();
        let apps: Vec<App> = c.all_apps.clone();
        let (tx, rx) = channel();
        crate::quiet::spawn("tiddy-admin-marks", move || {
            crate::quiet::background_work();
            let listed = |plan: Result<admin::Program, admin::Unavailable>| {
                plan.is_ok_and(|program| launch::is_listed(&list, &program.exe))
            };
            let mut marks = HashSet::new();
            for game in &games {
                if listed(admin::plan_game(game)) {
                    marks.insert(game.id.clone());
                }
            }
            for app in &apps {
                if listed(admin::plan_app(app)) {
                    marks.insert(app.id.clone());
                }
            }
            let _ = tx.send(marks);
        });
        self.admin_marks_news = Some(rx);
    }

    /// Pin on Home: keep the focused game or app on Home, or stop keeping it.
    fn home_pin(&mut self, ctx: &egui::Context, now: f64) {
        match self.home.zone {
            Zone::Games => {
                let Some(game) = self.content.games.get(self.home.game).cloned() else {
                    return;
                };
                self.set_game_pin(&game, now);
            }
            Zone::Apps => {
                let Some(app) = self.content.apps.get(self.home.app).cloned() else {
                    return;
                };
                if app.id == FILES_ID {
                    return self.say("Files always stays on Home".to_owned(), now);
                }
                usage::set_pin(&self.data_dir, &app.id, !app.pinned);
                if app.pinned {
                    self.say(format!("Unpinned {}", app.name), now);
                } else {
                    self.say(format!("Pinned {} to Home", app.name), now);
                }
            }
            Zone::Open => return,
        }
        self.start_loading(ctx);
    }

    /// How many apps at the start of Home's grid can be moved: the pinned
    /// ones. Files always stays last, and apps that only stand in until
    /// something is pinned have no place of their own to keep.
    fn movable_pins(&self) -> usize {
        self.content
            .apps
            .iter()
            .take_while(|app| app.pinned && app.id != FILES_ID)
            .count()
    }

    /// Moves the pin at `from` on Home to `to`, shifting the ones between,
    /// and keeps the new order.
    fn move_home_pin(&mut self, from: usize, to: usize, now: f64) {
        let count = self.movable_pins();
        if from >= count {
            let files = self
                .content
                .apps
                .get(from)
                .is_some_and(|app| app.id == FILES_ID);
            let message = if files {
                "Files always stays last"
            } else {
                "Pin an app to Home to arrange it"
            };
            return self.say(message.to_owned(), now);
        }
        let to = to.min(count - 1);
        if !usage::move_item(&mut self.content.apps, from, to) {
            return;
        }
        self.home.zone = Zone::Apps;
        self.home.app = to;
        let order: Vec<String> = self.content.apps[..count]
            .iter()
            .map(|app| app.id.clone())
            .collect();
        usage::set_pin_order(&self.data_dir, &order);
        // A read of the library already under way may have the old order.
        if self.loading.is_some() {
            self.reload = true;
        }
    }

    /// Moves the focused pin on Home by `step` places, if there is room.
    fn step_home_pin(&mut self, step: isize, now: f64) {
        let from = self.home.app;
        let count = self.movable_pins();
        match from.checked_add_signed(step) {
            Some(to) if to < count || from >= count => self.move_home_pin(from, to, now),
            _ => {}
        }
    }

    /// Picks up the focused pin on Home so the arrows or the D-pad move it,
    /// or puts it down.
    fn toggle_moving_pin(&mut self, now: f64) {
        if self.moving_pin {
            self.moving_pin = false;
        } else if self.home.app < self.movable_pins() {
            self.moving_pin = true;
        } else {
            // Says why this one cannot move.
            self.move_home_pin(self.home.app, self.home.app, now);
        }
    }

    /// Pins `game` to Home if it is not pinned, and unpins it if it is.
    fn set_game_pin(&mut self, game: &Game, now: f64) {
        let pinned = self.content.game_pins.contains(&game.id);
        usage::set_game_pin(&self.data_dir, &game.id, !pinned);
        if pinned {
            self.say(format!("Unpinned {}", game.name), now);
        } else {
            self.say(format!("Pinned {} to Home", game.name), now);
        }
    }

    /// Hide on Home: hide the focused game or app.
    fn home_hide(&mut self, ctx: &egui::Context, now: f64) {
        match self.home.zone {
            Zone::Games => return self.hide_home_game(ctx, now),
            Zone::Open => return,
            Zone::Apps => {}
        }
        let Some(app) = self.content.apps.get(self.home.app).cloned() else {
            return;
        };
        if app.id == FILES_ID {
            return self.say("Files always stays on Home".to_owned(), now);
        }
        crate::apps::set_hidden(&self.data_dir, &app.id, true);
        usage::set_pin(&self.data_dir, &app.id, false);
        self.say(item_menu::hidden_line(&app.name), now);
        self.start_loading(ctx);
    }

    /// Pin on the Library tab: keep the game on Home, or stop keeping it.
    fn library_toggle_pin(&mut self, ctx: &egui::Context, now: f64) {
        let focus = self.browse.library.focus;
        let Some(LibraryItem::Game(game)) = screens::library_item(&self.shown_games, focus) else {
            return;
        };
        let game = game.clone();
        self.set_game_pin(&game, now);
        self.start_loading(ctx);
    }

    /// Cover on the Library tab: change the focused game's cover to the
    /// next of the covers found for its title. The download runs on a
    /// background thread; the library is read again when it is done.
    fn library_change_cover(&mut self, ctx: &egui::Context, now: f64) {
        let focus = self.browse.library.focus;
        let Some(LibraryItem::Game(game)) = screens::library_item(&self.shown_games, focus) else {
            return;
        };
        let game = game.clone();
        self.change_cover(&game, ctx, now);
    }

    fn change_cover(&mut self, game: &Game, ctx: &egui::Context, now: f64) {
        if game.id.starts_with("steam:") {
            return self.say("Steam games keep Steam's own cover", now);
        }
        if self.cover_change.is_some() {
            return;
        }
        let (id, name) = (game.id.clone(), game.name.clone());
        let (tx, rx) = channel();
        let data_dir = self.data_dir.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(crate::artwork::change(&data_dir, &id, &name));
            ctx.request_repaint();
        });
        self.cover_change = Some(rx);
        self.say("Looking for another cover\u{2026}", now);
    }

    /// Shift+F4 on the Library tab: asks for a picture file with the
    /// Windows file picker and makes it the focused game's cover.
    fn library_own_cover(&mut self, ctx: &egui::Context, now: f64) {
        let focus = self.browse.library.focus;
        let Some(LibraryItem::Game(game)) = screens::library_item(&self.shown_games, focus) else {
            return;
        };
        let game = game.clone();
        self.choose_cover(&game, ctx, now);
    }

    /// Takes in a finished cover change: says what the cover is now and
    /// reads the library again so it shows.
    fn finish_cover_change(&mut self, ctx: &egui::Context, now: f64) {
        use std::sync::mpsc::TryRecvError;
        match self.cover_change.as_ref().map(Receiver::try_recv) {
            Some(Ok(Ok(text))) => {
                self.cover_change = None;
                self.say(text, now);
                self.start_loading(ctx);
            }
            Some(Ok(Err(error))) => {
                self.cover_change = None;
                self.complain(error, now);
            }
            Some(Err(TryRecvError::Disconnected)) => self.cover_change = None,
            Some(Err(TryRecvError::Empty)) | None => {}
        }
    }

    /// Move on the Library tab: send a game that came from Apps back there.
    fn library_move_to_apps(&mut self, ctx: &egui::Context, now: f64) {
        let focus = self.browse.library.focus;
        let Some(LibraryItem::Game(game)) = screens::library_item(&self.shown_games, focus) else {
            return;
        };
        let game = game.clone();
        self.move_to_apps(&game, now);
        self.start_loading(ctx);
    }

    fn move_to_apps(&mut self, game: &Game, now: f64) {
        let Some(app_id) = game.id.strip_prefix("app:") else {
            return self.say("Only games that came from Apps can go back there".to_owned(), now);
        };
        crate::apps::set_game(&self.data_dir, app_id, false);
        usage::set_game_pin(&self.data_dir, &game.id, false);
        self.say(format!("Moved {} to Apps", game.name), now);
    }

    /// Move on the Apps tab: the app is a game, so it goes to the Library.
    fn apps_move_to_library(&mut self, ctx: &egui::Context, now: f64) {
        let focus = self.browse.apps.focus;
        let Some(app) = self.content.all_apps.get(focus).cloned() else {
            return;
        };
        self.move_to_library(&app, now);
        self.start_loading(ctx);
    }

    fn move_to_library(&mut self, app: &App, now: f64) {
        crate::apps::set_game(&self.data_dir, &app.id, true);
        crate::apps::set_hidden(&self.data_dir, &app.id, false);
        usage::set_pin(&self.data_dir, &app.id, false);
        self.say(format!("Moved {} to Library", app.name), now);
    }

    /// Hides the focused Home game from the library.
    fn hide_home_game(&mut self, ctx: &egui::Context, now: f64) {
        if self.home.zone != Zone::Games {
            return;
        }
        let Some(game) = self.content.games.get(self.home.game) else {
            return;
        };
        library::set_hidden(&self.data_dir, &game.id, true);
        self.say(item_menu::hidden_line(&game.name), now);
        self.start_loading(ctx);
    }

    /// Accept on the Library tab: play the game, or add one.
    fn library_accept(&mut self, ctx: &egui::Context, now: f64) {
        let focus = self.browse.library.focus;
        match screens::library_item(&self.shown_games, focus) {
            Some(LibraryItem::Game(game)) => {
                let game = game.clone();
                self.start_game(&game, now);
            }
            Some(LibraryItem::Add) => self.pick(Purpose::Game, ctx),
            None => {}
        }
    }

    /// Hide on the Library tab: take the focused game out of Tiddy.
    fn library_hide(&mut self, ctx: &egui::Context, now: f64) {
        let focus = self.browse.library.focus;
        let Some(LibraryItem::Game(game)) = screens::library_item(&self.shown_games, focus) else {
            return;
        };
        library::set_hidden(&self.data_dir, &game.id, true);
        self.say(item_menu::hidden_line(&game.name), now);
        self.start_loading(ctx);
    }

    /// Menu on the Apps tab: pin the app to Home, or take it off.
    fn toggle_pin(&mut self, ctx: &egui::Context, now: f64) {
        let Some(app) = self.content.all_apps.get(self.browse.apps.focus).cloned() else {
            return;
        };
        usage::set_pin(&self.data_dir, &app.id, !app.pinned);
        if app.pinned {
            self.say(format!("Removed {} from Home", app.name), now);
        } else {
            self.say(format!("Pinned {} to Home", app.name), now);
        }
        self.start_loading(ctx);
    }

    /// X on the Apps tab: take the app out of Tiddy. It is left out of Home
    /// and search too, and comes off Home if pinned.
    fn hide_app(&mut self, ctx: &egui::Context, now: f64) {
        let Some(app) = self.content.all_apps.get(self.browse.apps.focus).cloned() else {
            return;
        };
        crate::apps::set_hidden(&self.data_dir, &app.id, true);
        if app.pinned {
            usage::set_pin(&self.data_dir, &app.id, false);
        }
        self.say(item_menu::hidden_line(&app.name), now);
        self.start_loading(ctx);
    }

    /// What is known about games, for telling game shortcuts from the rest.
    fn game_index(&self) -> desktop::group::GameIndex {
        let folders: Vec<PathBuf> = self
            .settings
            .game_folders
            .iter()
            .map(PathBuf::from)
            .collect();
        desktop::group::GameIndex::new(
            self.content
                .all_games
                .iter()
                .chain(&self.content.hidden_games),
            &folders,
        )
    }

    /// The rows of the list screen that is showing: Desktop or Settings.
    fn list_rows(&self) -> Vec<(DesktopAction, DesktopRow)> {
        if self.browse.screen == Screen::Settings {
            self.settings_rows()
        } else {
            self.desktop_rows()
        }
    }

    /// The control in focus on the list screen that is showing.
    fn list_focus(&self) -> DesktopAction {
        if self.browse.screen == Screen::Settings {
            self.settings_focus
        } else {
            self.desktop_focus
        }
    }

    fn set_list_focus(&mut self, action: DesktopAction) {
        if self.browse.screen == Screen::Settings {
            self.settings_focus = action;
            self.on_sections = false;
        } else {
            self.desktop_focus = action;
        }
    }

    /// The rows of the Settings screen: those of the section in use, or the
    /// page of hidden items.
    fn settings_rows(&self) -> Vec<(DesktopAction, DesktopRow)> {
        match self.hidden_page {
            Some(from) => self.hidden_rows(from),
            None => settings_page::rows_of(self.section, self.all_settings()),
        }
    }

    /// The rows of every section, in the order each section shows its own.
    fn all_settings(&self) -> Vec<(DesktopAction, DesktopRow)> {
        let choice = |title: &'static str, value: &'static str| DesktopRow {
            title: title.into(),
            on: None,
            value: Some(value.into()),
            disabled: false,
        };
        let switch = |title: &'static str, on: bool| DesktopRow {
            title: title.into(),
            on: Some(on),
            value: None,
            disabled: false,
        };
        let hover = HOVER_CHOICES
            .iter()
            .find(|(ms, _)| *ms == self.settings.hover_open_ms)
            .map_or("Custom", |(_, name)| name);
        let mut rows: Vec<_> = self.newer_version_row().into_iter().collect();
        rows.extend([
            (DesktopAction::Look, choice("Look", self.settings.look.title())),
            // Listed in every look, though only a glass look uses it.
            (DesktopAction::Glass, choice("Glass", self.settings.glass.title())),
            (
                DesktopAction::Animation,
                choice("Animation", self.settings.animation.title()),
            ),
            (DesktopAction::HoverOpen, choice("Open on hover", hover)),
            (
                DesktopAction::Readings,
                switch("Readings in games", self.settings.show_readings),
            ),
            (
                DesktopAction::ShowGpuTemp,
                switch("   GPU temperature", self.settings.readings.gpu_temp),
            ),
            (
                DesktopAction::ShowCpuTemp,
                switch("   CPU temperature", self.settings.readings.cpu_temp),
            ),
            (
                DesktopAction::ShowGpuLoad,
                switch("   GPU load", self.settings.readings.gpu_load),
            ),
            (
                DesktopAction::ShowFps,
                switch("   Frame rate", self.settings.readings.fps),
            ),
            (
                DesktopAction::ShowMusic,
                switch("Show music", self.settings.show_music),
            ),
            (
                DesktopAction::HideOverGames,
                switch("Hide over games", self.settings.hide_over_games),
            ),
            (
                DesktopAction::LibraryOrder,
                choice(
                    "Library order",
                    if self.settings.library_recent_first { "Played last" } else { "By name" },
                ),
            ),
            (
                DesktopAction::CoverSize,
                choice(
                    "Library covers",
                    if self.settings.small_covers { "Small" } else { "Large" },
                ),
            ),
            (
                DesktopAction::TrayIcon,
                switch("Tray icon", self.settings.tray_icon),
            ),
            (
                DesktopAction::StartAtSignIn,
                switch("Start at sign-in", self.starts_at_sign_in),
            ),
            (
                DesktopAction::RunAsAdmin,
                switch("Run as administrator", self.settings.run_as_admin),
            ),
        ]);
        if self.settings.run_as_admin {
            rows.push((
                DesktopAction::SteamAdmin,
                switch("Steam as administrator", self.settings.steam_as_admin),
            ));
        }
        rows.push((DesktopAction::Extras, choice("Extras", "Open")));
        rows.extend(self.update_rows());
        // Only there while something is hidden.
        let hidden = self.hidden_items().len();
        if hidden > 0 {
            rows.push((
                DesktopAction::HiddenItems,
                DesktopRow {
                    title: "Hidden items".into(),
                    on: None,
                    value: Some(hidden.to_string().into()),
                    disabled: false,
                },
            ));
        }
        rows.push((DesktopAction::Tasks, switch("Tasks", self.settings.tasks)));
        if self.settings.tasks {
            rows.extend(self.tasks_rows());
        }
        rows.push((DesktopAction::Peek, switch("Tiddy Peek", self.settings.peek)));
        if self.settings.peek {
            let status = self.peek.status();
            for (action, chord) in peek_screen::chords(&self.settings) {
                let problem = status
                    .keys
                    .iter()
                    .find(|(other, shown, _)| *other == action && *shown == chord)
                    .and_then(|(_, _, problem)| problem.as_ref());
                rows.push((
                    DesktopAction::PeekKey(action),
                    DesktopRow {
                        title: action.title().into(),
                        on: None,
                        value: Some(crate::peek::keys::describe(&chord, problem).into()),
                        disabled: false,
                    },
                ));
            }
        }
        if self.settings.peek || self.browse.music {
            rows.push((
                DesktopAction::PeekSize,
                DesktopRow {
                    title: match (self.settings.peek, self.browse.music) {
                        (true, true) => "   Peek and Music panel size",
                        (true, false) => "   Peek panel size",
                        _ => "Music panel size",
                    }
                    .into(),
                    on: None,
                    value: Some(self.settings.peek_size.title().into()),
                    disabled: false,
                },
            ));
        }
        rows.push((DesktopAction::DiagnosticLog, switch("Diagnostic log", self.settings.diagnostic_log)));
        rows.push((DesktopAction::ShowDiagnostics, choice("   Diagnostic file", "Show")));
        rows
    }

    /// The rows of the Desktop tab, in order.
    fn desktop_rows(&self) -> Vec<(DesktopAction, DesktopRow)> {
        let backend = &self.desktop_backend;
        let unsupported = matches!(backend, desktop::Backend::Unsupported(_));
        let mut rows = vec![(
            DesktopAction::Tidy,
            DesktopRow {
                title: "Tidy desktop now".into(),
                on: None,
                value: None,
                disabled: unsupported,
            },
        )];
        if desktop::can_put_back(backend, &self.data_dir) {
            rows.push((
                DesktopAction::PutBack,
                DesktopRow {
                    title: "Put icons back".into(),
                    on: None,
                    value: None,
                    disabled: false,
                },
            ));
        }
        rows.push((
            DesktopAction::KeepTidy,
            DesktopRow {
                title: "Keep tidy".into(),
                on: Some(self.settings.keep_tidy),
                value: None,
                // Keeping tidy reacts to new icons by itself; anywhere but
                // on Explorer's desktop that would mean restarting a shell
                // nobody asked to restart.
                disabled: *backend != desktop::Backend::Explorer,
            },
        ));
        rows.push((
            DesktopAction::HideTaskbar,
            DesktopRow {
                title: "Hide taskbar".into(),
                on: Some(self.settings.hide_taskbar),
                value: None,
                disabled: false,
            },
        ));
        rows
    }

    /// Where the focused control is among the Desktop tab's rows. The focus
    /// is kept by control, not by position, so it stays on the same control
    /// when the "Put icons back" row appears or goes. If the focused control
    /// has gone, the first row has it.
    fn desktop_focus_index(&self) -> usize {
        let focus = self.list_focus();
        self.list_rows()
            .iter()
            .position(|(action, _)| *action == focus)
            .unwrap_or(0)
    }

    /// Reads the desktop and says what a tidy-up would do. Changes nothing.
    fn refresh_desktop_summary(&mut self) {
        // Asking Task Scheduler takes a few hundred milliseconds, so it is
        // done on another thread and the switch updates when the answer
        // arrives.
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(autostart::method().is_some());
        });
        self.autostart_check = Some(rx);
        self.desktop_backend = desktop::backend();
        self.desktop_confirm = None;
        self.desktop_summary = desktop::summary(&self.desktop_backend, &self.game_index());
    }

    /// Tidy and Put back on RustyFiles' desktop restart it, so each asks
    /// for a second press within a few seconds. True when this press is
    /// the second.
    fn desktop_confirmed(&mut self, action: DesktopAction, now: f64) -> bool {
        if let Some((asked, at)) = self.desktop_confirm.take()
            && asked == action
            && now - at < DESKTOP_CONFIRM_SECONDS
        {
            return true;
        }
        self.desktop_confirm = Some((action, now));
        self.say(
            "Press again: RustyFiles' desktop restarts for a moment.",
            now,
        );
        false
    }

    /// Tidies or puts back RustyFiles' desktop on another thread, since it
    /// waits for the desktop to restart.
    fn start_desktop_job(&mut self, action: DesktopAction, now: f64) {
        if self.desktop_job.is_some() {
            return self.say("Tidy is still working on the desktop.", now);
        }
        let (tx, rx) = channel();
        let data_dir = self.data_dir.clone();
        let games = self.game_index();
        let explorer = self.desktop_backend == desktop::Backend::Explorer;
        std::thread::spawn(move || {
            let result = match (explorer, action == DesktopAction::PutBack) {
                (true, true) => {
                    desktop::put_back_now(&data_dir).map(|count| format!("Put {count} icons back"))
                }
                (true, false) => {
                    desktop::tidy(&data_dir, &games).map(|_| "Desktop tidied".to_owned())
                }
                (false, true) => desktop::put_back_rustyfiles(&data_dir),
                (false, false) => desktop::tidy_rustyfiles(&data_dir, &games),
            };
            let _ = tx.send(result);
        });
        self.desktop_job = Some(rx);
        self.say("Tidying the desktop", now);
    }

    fn save_settings(&mut self) {
        if store::save_kept(&self.data_dir, "settings.json", &mut self.settings).is_err() {
            self.say("Your settings could not be saved. Another program may have the file open", self.time);
        }
    }

    /// Carries out a row of the Desktop tab.
    fn run_desktop(&mut self, action: DesktopAction, now: f64) {
        let tidying = matches!(
            action,
            DesktopAction::Tidy | DesktopAction::PutBack | DesktopAction::KeepTidy
        );
        if tidying && action != DesktopAction::KeepTidy {
            match self.desktop_backend.clone() {
                desktop::Backend::Explorer => self.start_desktop_job(action, now),
                desktop::Backend::RustyFiles => {
                    if self.desktop_confirmed(action, now) {
                        self.start_desktop_job(action, now);
                    }
                }
                desktop::Backend::Unsupported(reason) => self.say(reason, now),
            }
            return;
        }
        if action == DesktopAction::KeepTidy && self.desktop_backend != desktop::Backend::Explorer {
            return self.say(
                "Keep tidy works only on Explorer's desktop: elsewhere it would restart the desktop by itself.",
                now,
            );
        }
        match action {
            // Started above.
            DesktopAction::Tidy | DesktopAction::PutBack => {}
            DesktopAction::KeepTidy => {
                self.settings.keep_tidy = !self.settings.keep_tidy;
                self.save_settings();
                desktop::set_keep_tidy(
                    self.settings.keep_tidy,
                    self.data_dir.clone(),
                    self.settings.clone(),
                );
            }
            DesktopAction::StartAtSignIn => {
                if self.starts_at_sign_in {
                    autostart::disable();
                    self.starts_at_sign_in = false;
                    self.say("Tiddy will not start at sign-in", now);
                } else {
                    // Register a copy in the per-user programs folder, so
                    // sign-in does not depend on where this copy was run from.
                    match autostart::install() {
                        Ok(_) => {
                            self.starts_at_sign_in = true;
                            self.say("Tiddy will start at sign-in", now);
                        }
                        Err(error) => self.complain(error, now),
                    }
                }
            }
            DesktopAction::Look => {
                self.settings.look = next_choice(&crate::ui::theme::Look::ALL, self.settings.look);
                self.save_settings();
            }
            DesktopAction::Glass => {
                self.settings.glass =
                    next_choice(&crate::ui::theme::GlassStrength::ALL, self.settings.glass);
                self.save_settings();
            }
            DesktopAction::Animation => {
                self.settings.animation =
                    next_choice(&crate::ui::theme::Animation::ALL, self.settings.animation);
                self.save_settings();
            }
            DesktopAction::HoverOpen => {
                let choices = HOVER_CHOICES.map(|(ms, _)| ms);
                self.settings.hover_open_ms = next_choice(&choices, self.settings.hover_open_ms);
                self.save_settings();
            }
            DesktopAction::Readings => {
                self.settings.show_readings = !self.settings.show_readings;
                self.save_settings();
                crate::afterburner::set_enabled(self.settings.show_readings);
            }
            DesktopAction::ShowGpuTemp
            | DesktopAction::ShowCpuTemp
            | DesktopAction::ShowGpuLoad
            | DesktopAction::ShowFps => {
                let shown = &mut self.settings.readings;
                let which = match action {
                    DesktopAction::ShowGpuTemp => &mut shown.gpu_temp,
                    DesktopAction::ShowCpuTemp => &mut shown.cpu_temp,
                    DesktopAction::ShowGpuLoad => &mut shown.gpu_load,
                    _ => &mut shown.fps,
                };
                *which = !*which;
                crate::afterburner::set_shown(self.settings.readings);
                self.save_settings();
            }
            DesktopAction::ShowMusic => {
                self.settings.show_music = !self.settings.show_music;
                self.save_settings();
            }
            DesktopAction::HideOverGames => {
                self.settings.hide_over_games = !self.settings.hide_over_games;
                self.save_settings();
                fullscreen::set_hide_over_games(self.settings.hide_over_games);
            }
            DesktopAction::TrayIcon => {
                self.settings.tray_icon = !self.settings.tray_icon;
                self.save_settings();
                self.place_tray_icon();
            }
            DesktopAction::LibraryOrder => {
                self.settings.library_recent_first = !self.settings.library_recent_first;
                self.save_settings();
                // The Library is read again with the new order.
                self.reload = true;
            }
            DesktopAction::CoverSize => {
                self.settings.small_covers = !self.settings.small_covers;
                self.save_settings();
            }
            DesktopAction::SteamAdmin => {
                // For games that need administrator rights and a controller
                // through Steam Input: Steam cannot pass a controller to a
                // game with more rights than it has.
                let on = !self.settings.steam_as_admin;
                self.settings.steam_as_admin = on;
                self.save_settings();
                if on {
                    launch::keep_steam_admin();
                    self.say("Steam will be kept running as administrator", now);
                } else {
                    launch::stop_keeping_steam_admin();
                    self.say("Steam goes back to ordinary rights when it next restarts", now);
                }
            }
            DesktopAction::RunAsAdmin => {
                // Windows asks the owner once; after that Tiddy starts with
                // (or without) administrator rights at every sign-in.
                let on = !self.settings.run_as_admin;
                self.settings.run_as_admin = on;
                self.save_settings();
                match autostart::install() {
                    Ok(_) => {
                        self.starts_at_sign_in = true;
                        // Start again through the task, so it takes effect now.
                        if autostart::restart_through_task() {
                            quit();
                        }
                        self.say("This takes effect the next time you sign in", now);
                    }
                    Err(error) => {
                        self.settings.run_as_admin = !on;
                        self.save_settings();
                        self.complain(error, now);
                    }
                }
            }
            DesktopAction::Peek => {
                let on = !self.settings.peek;
                self.settings.peek = on;
                self.save_settings();
                let ctx = self.win.as_ref().map(|win| win.context().clone());
                match ctx {
                    Some(ctx) if on => {
                        if self.start_peek(&ctx) {
                            self.say("Tiddy Peek is on: it has its own screen on the rail", now);
                        } else {
                            self.complain("Tiddy Peek could not start".to_owned(), now);
                        }
                    }
                    Some(ctx) => self.stop_peek(&ctx),
                    None => {}
                }
            }
            DesktopAction::PeekKey(action) => {
                let chord = peek_screen::chord_mut(&mut self.settings, action);
                *chord = crate::peek::keys::next_choice(action, chord);
                self.save_settings();
                self.peek.keys_changed(&self.settings);
            }
            DesktopAction::Tasks | DesktopAction::TasksKey(_) | DesktopAction::TasksRefresh | DesktopAction::HangNotice | DesktopAction::OfferReopen | DesktopAction::OpenApps => {
                self.change_tasks(action, now);
            }
            DesktopAction::DiagnosticLog => {
                self.settings.diagnostic_log = !self.settings.diagnostic_log;
                self.save_settings();
                crate::diagnostics::set_logging(self.settings.diagnostic_log);
            }
            DesktopAction::ShowDiagnostics => match crate::diagnostics::save() {
                Some(folder) => {
                    self.open_away("the folder", move || launch::open_as_user_anyway(folder.as_os_str()), now);
                }
                None => self.say("The diagnostic file could not be written", now),
            },
            DesktopAction::Extras => self.open_away("the extras", open_extras, now),
            DesktopAction::Update
            | DesktopAction::CheckUpdates
            | DesktopAction::CheckNow
            | DesktopAction::GoBack => self.change_updates(action, now),
            DesktopAction::PeekSize => {
                let all = crate::settings::PeekSize::ALL;
                let next = (self.settings.peek_size.index() + 1) % all.len();
                self.settings.peek_size = all[next];
                self.save_settings();
            }
            DesktopAction::HiddenItems | DesktopAction::ShowAgain(_) | DesktopAction::MoreHidden => {
                self.run_hidden(action, now);
            }
            DesktopAction::HideTaskbar => {
                if self.settings.hide_taskbar {
                    taskbar::show();
                    self.settings.hide_taskbar = false;
                } else {
                    // Remember the owner's own auto-hide setting before
                    // changing it, so turning the switch off restores it.
                    self.settings.taskbar_auto_hide_before = taskbar::auto_hide();
                    taskbar::hide(self.settings.taskbar_auto_hide_before);
                    self.settings.hide_taskbar = true;
                }
                self.save_settings();
            }
        }
    }

    /// Reads the trimmer's items on another thread; asking Task Scheduler
    /// about each task takes a moment. Changes nothing.
    fn refresh_optimize(&mut self, ctx: &egui::Context) {
        if self.optimize.busy {
            return;
        }
        let (tx, rx) = channel();
        let data_dir = self.data_dir.clone();
        let owner_apps = self.settings.owner_apps.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(scan_for_optimize(&data_dir, &owner_apps));
            ctx.request_repaint();
        });
        self.optimize_news = Some(rx);
    }

    /// Makes `background` the baseline, saves the settings and says so.
    /// Nothing on the PC changes.
    fn take_baseline(&mut self, background: usize, now: f64, ctx: &egui::Context) {
        self.settings.baseline = crate::settings::Baseline {
            background,
            taken: trimmer::windows::today(),
            estimated: false,
        };
        self.save_settings();
        self.refresh_optimize(ctx);
        self.say(
            format!("Baseline set to {background} background processes"),
            now,
        );
    }

    /// Makes the changes the owner confirmed on the Optimize tab, on another
    /// thread, then reads the PC again. If a change needs the admin helper
    /// and it is not set up yet, it is set up first, which is the one time
    /// Windows asks for admin rights.
    fn run_optimize(&mut self, requests: Vec<Request>, ctx: &egui::Context) {
        let needs_admin = self.optimize.needs_admin(&requests);
        self.optimize.busy = true;
        let (tx, rx) = channel();
        let data_dir = self.data_dir.clone();
        let owner_apps = self.settings.owner_apps.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            // The first change of all also goes through the helper, because
            // only it can make the restore point.
            let first_change =
                !trimmer::journal::Journal::in_data_folders(&data_dir).has_restore_point();
            let ready = if trimmer::helper::setup_wanted(
                trimmer::windows::is_elevated(),
                needs_admin,
                first_change,
                trimmer::helper::is_installed,
            ) {
                trimmer::helper::install().map(|_| ())
            } else {
                Ok(())
            };
            let said = match ready {
                Err(error) => format!("Nothing was changed. {error}"),
                Ok(()) => {
                    let done = trimmer::run::carry_out(&data_dir, &requests);
                    match (done.lines.len(), done.failures.first()) {
                        (0, None) => "Nothing needed changing".to_owned(),
                        (made, None) => {
                            format!("Done: {made} change{}", if made == 1 { "" } else { "s" })
                        }
                        (made, Some(failure)) => {
                            format!("{made} done, {} not done. {failure}", done.failures.len())
                        }
                    }
                }
            };
            let _ = tx.send(OptimizeNews::Done(said));
            let _ = tx.send(scan_for_optimize(&data_dir, &owner_apps));
            ctx.request_repaint();
        });
        self.optimize_news = Some(rx);
    }

    /// Takes in whatever the Optimize tab's background thread has reported.
    fn take_optimize_news(&mut self, now: f64) {
        let news: Vec<OptimizeNews> = self
            .optimize_news
            .as_ref()
            .map(|rx| rx.try_iter().collect())
            .unwrap_or_default();
        for item in news {
            match item {
                OptimizeNews::Scanned {
                    rows,
                    processes,
                    helper_ready,
                } => {
                    self.optimize.take_scan(rows);
                    self.optimize.processes = processes;
                    self.optimize.helper_ready = helper_ready;
                }
                OptimizeNews::Done(said) => {
                    self.optimize.busy = false;
                    self.optimize.last_result = said.clone();
                    self.complain(said, now);
                }
            }
        }
    }

    /// Carries out a choice from the Power menu, and closes the menu. A copy
    /// run through the control test hook never sleeps, restarts, shuts down
    /// or signs out: it only says what it would have done.
    fn run_power(&mut self, entry: PowerEntry, now: f64) {
        self.browse.close_power();
        match entry {
            PowerEntry::CloseTiddy => quit(),
            PowerEntry::Pc(action) if self.launch.control.is_some() => {
                self.say(
                    format!("Test copy: would {}", PowerEntry::Pc(action).title()),
                    now,
                );
            }
            PowerEntry::Pc(action) => match crate::power::run(action) {
                Ok(()) => self.close(true),
                Err(error) => self.complain(error, now),
            },
        }
    }

    /// One step or action in the open Power menu.
    fn act_in_power_menu(&mut self, nav: Nav, now: f64) {
        let Some(power) = self.browse.power.as_mut() else {
            return;
        };
        match nav {
            Nav::Up => power.move_by(-1),
            Nav::Down => power.move_by(1),
            Nav::Accept => {
                if let Some(entry) = power.accept() {
                    self.run_power(entry, now);
                }
            }
            // Back cancels a pending confirmation first, then closes the
            // menu; the panel stays open.
            Nav::Back => {
                if !power.back() {
                    self.browse.close_power();
                }
            }
            _ => {}
        }
    }

    /// Carries out one step or action on whichever tab is showing. The
    /// keyboard, the controller and mouse clicks all end up here.
    fn act(&mut self, nav: Nav, ctx: &egui::Context, now: f64) {
        if let Some(press) = song::press_of(nav) {
            return self.press_song(press);
        }
        if self.item_menu.is_some() {
            return self.act_in_item_menu(nav, ctx, now);
        }
        // What lies over the Tasks list, or over Home's open apps, has every
        // key to itself.
        if self.task_covers() && !self.browse.power_open() {
            return self.tasks_act(nav, ctx, now);
        }
        if matches!(nav, Nav::Next | Nav::Prev) {
            self.moving_pin = false;
            return match self.browse.bumper(nav == Nav::Next) {
                screens::Bumper::Go(to) => self.go(to, ctx),
                screens::Bumper::OpenPower => self.browse.open_power(),
            };
        }
        if self.browse.power_open() {
            return self.act_in_power_menu(nav, now);
        }
        if self.setup.is_some() {
            return self.setup_act(nav, now);
        }
        if self.in_open_row() && self.act_in_open_row(nav, ctx, now) {
            return;
        }
        let on_home = self.browse.screen == Screen::Home;
        if (nav == Nav::Setup || (nav == Nav::Search && on_home)) && self.setup_offered() {
            return self.open_setup(ctx, now);
        }
        if matches!(nav, Nav::Admin | Nav::AlwaysAdmin)
            && matches!(self.browse.screen, Screen::Home | Screen::Library | Screen::Apps)
        {
            self.moving_pin = false;
            return if nav == Nav::Admin {
                self.admin_once(now)
            } else {
                self.admin_always(now)
            };
        }
        let directional = matches!(nav, Nav::Up | Nav::Down | Nav::Left | Nav::Right);
        if directional {
            // The keyboard or a controller is moving the focus: the lists
            // follow it again.
            self.browse.library.free = false;
            self.browse.apps.free = false;
            self.optimize.list.free = false;
        }
        match self.browse.screen {
            Screen::Home if !self.query.is_empty() => match nav {
                Nav::Up => self.result_focus = self.result_focus.saturating_sub(1),
                Nav::Down => {
                    self.result_focus =
                        (self.result_focus + 1).min(self.results.len().saturating_sub(1));
                }
                Nav::Accept => self.open_result(self.result_focus, ctx, now),
                // Back takes back a first press, then clears the search,
                // before it closes the panel.
                Nav::Back if self.command_waits(now) => {
                    self.command_confirm = None;
                    self.toast = None;
                }
                Nav::Back => {
                    self.query.clear();
                    self.update_results();
                }
                _ => {}
            },
            // A picked-up pin moves with the D-pad or the arrows, and any
            // button puts it down.
            Screen::Home if self.moving_pin => match nav {
                Nav::Left => self.step_home_pin(-1, now),
                Nav::Right => self.step_home_pin(1, now),
                Nav::Up => self.step_home_pin(-(content::HOME_APP_COLUMNS as isize), now),
                Nav::Down => self.step_home_pin(content::HOME_APP_COLUMNS as isize, now),
                _ => self.moving_pin = false,
            },
            Screen::Home => match nav {
                Nav::Left | Nav::Right | Nav::Up | Nav::Down => self.home_step(nav),
                Nav::Move if self.home.zone == Zone::Apps => self.toggle_moving_pin(now),
                Nav::Accept => match self.home.zone {
                    Zone::Games => {
                        if let Some(game) = self.content.games.get(self.home.game).cloned() {
                            self.start_game(&game, now);
                        }
                    }
                    Zone::Apps => {
                        if let Some(app) = self.content.apps.get(self.home.app).cloned() {
                            self.open_app(&app, now);
                        }
                    }
                    // Taken care of before.
                    Zone::Open => {}
                },
                Nav::Menu => self.home_pin(ctx, now),
                Nav::Hide => self.home_hide(ctx, now),
                Nav::Back => self.close(true),
                _ => {}
            },
            Screen::Library => {
                let len = screens::library_len(&self.shown_games);
                let state = &mut self.browse.library;
                match nav {
                    _ if directional => state.focus = grid::step(state.focus, len, state.cols, nav),
                    Nav::Accept => self.library_accept(ctx, now),
                    Nav::Menu => self.library_toggle_pin(ctx, now),
                    Nav::Hide => self.library_hide(ctx, now),
                    Nav::Move => self.library_move_to_apps(ctx, now),
                    Nav::Cover => self.library_change_cover(ctx, now),
                    Nav::Search => self.next_library_filter(now),
                    Nav::Back => self.close(true),
                    _ => {}
                }
            }
            Screen::Apps => {
                let len = self.content.all_apps.len() + 1;
                let state = &mut self.browse.apps;
                match nav {
                    _ if directional => state.focus = grid::step(state.focus, len, state.cols, nav),
                    Nav::Accept => {
                        if let Some(app) = self.content.all_apps.get(state.focus).cloned() {
                            self.open_app(&app, now);
                        } else {
                            self.pick(Purpose::App, ctx);
                        }
                    }
                    Nav::Menu => self.toggle_pin(ctx, now),
                    Nav::Hide => self.hide_app(ctx, now),
                    Nav::Move => self.apps_move_to_library(ctx, now),
                    Nav::Back => self.close(true),
                    _ => {}
                }
            }
            Screen::Sound => self.sound_act(nav, now),
            Screen::Tasks => self.tasks_act(nav, ctx, now),
            Screen::Peek => {
                let after = self.peek.act(nav, &self.data_dir);
                self.peek_after(after, now);
            }
            Screen::Music => match nav {
                Nav::Accept => self.music_accept(),
                Nav::Back => self.close(true),
                _ => {}
            },
            Screen::Settings if self.has_sections() && self.on_sections => match nav {
                Nav::Up | Nav::Down => self.show_section(self.section.step(nav == Nav::Down)),
                Nav::Right | Nav::Accept => {
                    if let Some((action, _)) = self.list_rows().first() {
                        self.set_list_focus(*action);
                    }
                }
                Nav::Back => self.close(true),
                _ => {}
            },
            Screen::Settings if self.has_sections() && nav == Nav::Left => self.on_sections = true,
            Screen::Desktop | Screen::Settings => {
                let rows = self.list_rows();
                let at = self.desktop_focus_index();
                let step = |to: usize| rows.get(to).map(|(action, _)| *action);
                match nav {
                    Nav::Up => {
                        if let Some(action) = step(at.saturating_sub(1)) {
                            self.set_list_focus(action);
                        }
                    }
                    Nav::Down => {
                        if let Some(action) = step(at + 1) {
                            self.set_list_focus(action);
                        }
                    }
                    Nav::Accept => {
                        // Act on the row that is actually showing the focus.
                        if let Some(action) = step(at) {
                            self.set_list_focus(action);
                            self.run_desktop(action, now);
                        }
                    }
                    Nav::Back if self.hidden_page.is_some() => self.leave_hidden_page(),
                    Nav::Back => self.close(true),
                    _ => {}
                }
            }
            Screen::Optimize => match nav {
                Nav::Up => self.optimize.move_by(-1),
                Nav::Down => self.optimize.move_by(1),
                Nav::Accept => match self.optimize.accept() {
                    Ok(OptimizeAccepted::Run(requests)) => self.run_optimize(requests, ctx),
                    Ok(OptimizeAccepted::TakeBaseline(background)) => {
                        self.take_baseline(background, now, ctx);
                    }
                    Ok(OptimizeAccepted::Nothing) => {}
                    Err(message) => self.say(message, now),
                },
                Nav::Back => {
                    if !self.optimize.back() {
                        self.close(true);
                    }
                }
                _ => {}
            },
        }
    }

    fn peek_after(&mut self, after: peek_screen::After, now: f64) {
        match after {
            peek_screen::After::Nothing => {}
            peek_screen::After::Say(text) => self.say(text, now),
            peek_screen::After::Close => self.close(true),
        }
    }

    /// Switches tab, closing the Power menu.
    fn go(&mut self, screen: Screen, ctx: &egui::Context) {
        // Both list screens show switches whose state is read from Windows.
        if matches!(screen, Screen::Desktop | Screen::Settings) && self.browse.screen != screen {
            self.refresh_desktop_summary();
        }
        if screen == Screen::Optimize && self.browse.screen != Screen::Optimize {
            self.optimize.confirming = None;
            self.refresh_optimize(ctx);
        }
        if screen == Screen::Peek && self.browse.screen != Screen::Peek {
            let front = self.win.as_ref().map_or(0, Win::previous_foreground);
            self.peek.refresh(front, &self.content.all_games, &self.profiles);
        }
        if screen != self.browse.screen {
            self.put_page_away();
            if screen == Screen::Music {
                self.enter_music(ctx, true);
            }
        }
        self.leave_setup(self.time);
        self.tasks.leave();
        self.close_item_menu();
        if screen != self.browse.screen {
            self.springs.reset(widgets::key("tab-fade", 0), 0.0);
        }
        self.moving_pin = false;
        self.pin_drag = None;
        self.leave_hidden_page();
        self.on_sections = true;
        self.browse.go(screen);
    }

    /// Moves the Home focus one step between and along its two rows.
    fn home_step(&mut self, nav: Nav) {
        let games = self.content.games.len();
        let apps = self.content.apps.len();
        let open = self.open_row.len();
        let focus = &mut self.home;
        match (focus.zone, nav) {
            // The games are a list; the pinned apps are a grid under it.
            (Zone::Games, Nav::Up) => focus.game = focus.game.saturating_sub(1),
            (Zone::Games, Nav::Down) if focus.game + 1 < games => focus.game += 1,
            (Zone::Games, Nav::Down) if apps > 0 => focus.zone = Zone::Apps,
            // The open apps are one row under them all.
            (Zone::Games | Zone::Apps, Nav::Down)
                if open > 0
                    && (focus.zone == Zone::Games
                        || row_below(focus.app, content::HOME_APP_COLUMNS, apps).is_none()) =>
            {
                focus.zone = Zone::Open;
            }
            (Zone::Open, Nav::Left) => focus.open = focus.open.saturating_sub(1),
            (Zone::Open, Nav::Right) => focus.open = (focus.open + 1).min(open.saturating_sub(1)),
            (Zone::Open, Nav::Up) if apps > 0 => focus.zone = Zone::Apps,
            (Zone::Open, Nav::Up) if games > 0 => {
                focus.zone = Zone::Games;
                focus.game = games - 1;
            }
            (Zone::Apps, Nav::Left) => focus.app = focus.app.saturating_sub(1),
            (Zone::Apps, Nav::Right) => focus.app = (focus.app + 1).min(apps.saturating_sub(1)),
            // The pinned apps wrap onto more rows; the games are above the first.
            (Zone::Apps, Nav::Up) if focus.app >= content::HOME_APP_COLUMNS => {
                focus.app -= content::HOME_APP_COLUMNS;
            }
            (Zone::Apps, Nav::Down) => {
                if let Some(below) = row_below(focus.app, content::HOME_APP_COLUMNS, apps) {
                    focus.app = below;
                }
            }
            (Zone::Apps, Nav::Up) if games > 0 => {
                focus.zone = Zone::Games;
                focus.game = games - 1;
            }
            _ => {}
        }
    }

    // ----- input ----------------------------------------------------------

    fn handle_input(&mut self, ctx: &egui::Context, window: Rect, now: f64) {
        if self.toggles.try_iter().count() % 2 == 1 {
            self.toggle(ctx);
        }
        // Each step carries where it came from: the controller, or the
        // control test hook.
        let mut pad: Vec<(Nav, admin::InputSource)> = self
            .pad_input
            .as_ref()
            .map(|input| input.try_iter().map(|nav| (nav, admin::InputSource::Pad)).collect())
            .unwrap_or_default();
        pad.extend(
            self.control_navs
                .drain(..)
                .map(|nav| (nav, admin::InputSource::Hook)),
        );

        // Peek's page, shown through a hole in the panel, counts as the
        // panel: the pointer on it is on the panel.
        let pointer_on = peek_screen::pointer_on_panel(
            ctx.input(|i| i.pointer.hover_pos().is_some()),
            self.hole.is_some(),
            self.peek.pointer_on_page() || self.music_tab.pointer_on_page(),
        );
        if !self.shell.accepts_input() {
            // Closed: the pill grows under the pointer, and the panel opens
            // on a click, or once the pointer has rested there a moment.
            self.hovering = self.peek_forced.unwrap_or(pointer_on) && self.picking.is_none();
            if self.picking.is_some() {
                // The pill stays small and out of the way of the window for
                // choosing a file; a click still opens the panel.
                self.hover_since = None;
                self.dwell_armed = false;
            } else if !pointer_on {
                self.hover_since = None;
                self.dwell_armed = true;
            }
            if self.shell.phase() != Phase::Closed {
                return;
            }
            if self.notice_is_up() || self.hang.grown > 0.0 {
                // The notice has buttons of its own, and once it is gone
                // the panel does not open under a pointer left there.
                self.hover_since = None;
                self.dwell_armed = false;
                return;
            }
            if ctx.input(|i| i.pointer.primary_clicked()) {
                self.open(ctx);
            } else if pointer_on
                && self.dwell_armed
                && let Some(rest) = self.settings.hover_open_ms
            {
                let rest = f64::from(rest) / 1000.0;
                let since = *self.hover_since.get_or_insert(now);
                if now - since >= rest {
                    self.open_with(ctx, false);
                    self.opened_by_hover = true;
                } else {
                    ctx.request_repaint_after(Duration::from_secs_f64(rest - (now - since)));
                }
            }
            return;
        }
        self.hovering = false;
        let still_on = self.pointer_still_on_panel();
        if still_on && !pointer_on {
            // Nothing will say when it leaves, so look again shortly.
            ctx.request_repaint_after(LOOK_AGAIN);
        }
        let pointer_on = pointer_on || still_on;

        // Once the pointer has been on the panel, however it was opened, the
        // panel closes when the pointer goes away. Using the keyboard or
        // the controller while the pointer is elsewhere keeps it open.
        if pointer_on {
            self.opened_by_hover = true;
            self.left_since = None;
        } else if !pad.is_empty() {
            self.opened_by_hover = false;
        }
        // Notes being typed keep it open too.
        if self.opened_by_hover
            && !(matches!(self.browse.screen, Screen::Tasks | Screen::Home) && self.tasks.holds())
            && !self.writing_notes()
            && !self.dragging_volume()
            && self.shell.phase() == Phase::Open {
            if pointer_on {
                self.left_since = None;
            } else {
                let since = *self.left_since.get_or_insert(now);
                if now - since >= LEAVE {
                    self.close(true);
                    return;
                }
                ctx.request_repaint_after(Duration::from_secs_f64(LEAVE - (now - since)));
            }
        }

        for (nav, source) in pad {
            self.pad_last = true;
            self.input_source = source;
            self.act(nav, ctx, now);
        }
        self.input_source = if self.hook_frame {
            admin::InputSource::Hook
        } else {
            admin::InputSource::Keyboard
        };
        self.handle_keys(ctx, now);
        self.input_source = admin::InputSource::Pointer;
        self.handle_pointer(ctx, window, now);
        // Anything acted on outside this function is not known to come
        // from the owner, so it is taken as the hook's.
        self.input_source = admin::InputSource::Hook;

        // Clicking any other window takes the keyboard away, and that closes
        // the panel. It only counts once the panel has actually had it.
        if self.shell.wants_open() {
            if ctx.input(|i| i.focused) {
                self.had_focus = true;
            } else if self.had_focus
                && !self.peek.keeps_panel_open()
                && !self.music_tab.keeps_panel_open()
            {
                self.close(false);
                self.closed_by_focus_at = Some(now);
            }
        }
    }

    /// The middle of the focused game or app, as it was last drawn.
    fn focused_hit(&self) -> Option<Pos2> {
        let focused = match self.browse.screen {
            Screen::Home if !self.query.is_empty() => Target::Item(self.result_focus),
            Screen::Home if self.home.zone == Zone::Games => Target::Game(self.home.game),
            Screen::Home if self.home.zone == Zone::Open => Target::Open(self.home.open),
            Screen::Home => Target::App(self.home.app),
            Screen::Library => Target::Item(self.browse.library.focus),
            Screen::Apps => Target::Item(self.browse.apps.focus),
            _ => return None,
        };
        let hit = self.hits.iter().find(|hit| hit.target == focused)?;
        Some(hit.rect.center())
    }

    fn handle_keys(&mut self, ctx: &egui::Context, now: f64) {
        if !self.menu_open() && self.type_notes(ctx, now) {
            return;
        }
        let mut actions: Vec<Nav> = Vec::new();
        let mut typed = String::new();
        let mut erase = false;
        let mut own_cover = false;
        let mut menu_key = false;
        let mut pin_steps: Vec<isize> = Vec::new();
        let mut pasted: Option<String> = None;
        let mut paste_chord = false;
        let mut find = false;
        let tasks = self.browse.screen == Screen::Tasks && self.setup.is_none();
        let searching = self.browse.screen == Screen::Home && self.setup.is_none();
        let arranging = searching
            && self.query.is_empty()
            && !self.menu_open()
            && self.home.zone == Zone::Apps;
        let open_apps = self.in_open_row();
        self.enter_repeats = false;
        let music = self.song().is_some();
        ctx.input(|i| {
            self.enter_repeats = i.events.iter().any(|event| {
                matches!(event, egui::Event::Key { key: Key::Enter, pressed: true, repeat: true, .. })
            });
            // Shift+F4 chooses a picture file; plain F4 steps through covers.
            own_cover = i.key_pressed(Key::F4) && i.modifiers.shift;
            // On Home's pinned apps, Alt and an arrow moves the focused pin
            // instead of the focus.
            let alt_moves = arranging && i.modifiers.alt;
            if alt_moves {
                let row = content::HOME_APP_COLUMNS as isize;
                for (key, step) in [
                    (Key::ArrowLeft, -1),
                    (Key::ArrowRight, 1),
                    (Key::ArrowUp, -row),
                    (Key::ArrowDown, row),
                ] {
                    if i.key_pressed(key) {
                        pin_steps.push(step);
                    }
                }
            }
            // Ctrl+Enter runs the focused item as administrator once, and
            // Ctrl+Delete has it always do so, or stop.
            let ctrl = i.modifiers.ctrl && !i.modifiers.alt && !i.modifiers.shift;
            // Ctrl with the arrows and the space bar are the player's
            // buttons while there is a song. Held down is one press.
            let song_keys = ctrl && music;
            if song_keys {
                for event in &i.events {
                    if let egui::Event::Key { key, pressed: true, repeat: false, .. } = event {
                        actions.extend(match key {
                            Key::ArrowLeft => Some(Nav::SongBack),
                            Key::ArrowRight => Some(Nav::SongNext),
                            Key::Space => Some(Nav::SongToggle),
                            _ => None,
                        });
                    }
                }
            }
            // The open apps on Home take the keys of the Tasks tab.
            let tasks = tasks || open_apps;
            let (enter, delete) = if tasks {
                // Delete closes, and with Shift it ends. Neither pins.
                let ends = i.modifiers.shift;
                (Nav::Accept, if ends { Nav::AlwaysAdmin } else { Nav::Hide })
            } else if ctrl {
                (Nav::Admin, Nav::AlwaysAdmin)
            } else {
                (Nav::Accept, Nav::Menu)
            };
            for (key, nav) in [
                (Key::ArrowLeft, Nav::Left),
                (Key::ArrowRight, Nav::Right),
                (Key::ArrowUp, Nav::Up),
                (Key::ArrowDown, Nav::Down),
                (Key::Enter, enter),
                (Key::Escape, Nav::Back),
                (Key::Delete, delete),
                (Key::F2, Nav::Hide),
                (Key::F3, Nav::Move),
                (Key::F4, Nav::Cover),
                (Key::F5, Nav::Search),
                (Key::F6, Nav::Setup),
            ] {
                let arrow = matches!(nav, Nav::Left | Nav::Right | Nav::Up | Nav::Down);
                let taken = (tasks && key == Key::F2) || arrow
                    && (alt_moves || (song_keys && matches!(nav, Nav::Left | Nav::Right)));
                if i.key_pressed(key) && !(nav == Nav::Cover && own_cover) && !taken {
                    actions.push(nav);
                }
            }
            // The keyboard's own way to ask for an item's menu.
            menu_key = i.modifiers.shift && i.key_pressed(Key::F10);
            find = tasks && !open_apps && i.modifiers.ctrl && i.key_pressed(Key::F);
            if i.key_pressed(Key::Tab) {
                actions.push(if i.modifiers.shift {
                    Nav::Prev
                } else {
                    Nav::Next
                });
            }
            erase = i.key_pressed(Key::Backspace);
            for event in &i.events {
                match event {
                    egui::Event::Text(text) => typed.push_str(text),
                    // A clipboard backend in egui would hand the paste over
                    // as text; Tiddy is built without one, so this only
                    // happens if one is ever added.
                    egui::Event::Paste(text) => pasted = Some(text.clone()),
                    // Ctrl+V or Shift+Insert, once per press. Ctrl+V types
                    // no "v": a key held with Ctrl gives no text.
                    egui::Event::Key {
                        key,
                        pressed: true,
                        repeat: false,
                        modifiers,
                        ..
                    } if is_paste_chord(*key, *modifiers) => paste_chord = true,
                    _ => {}
                }
            }
        });
        // The clipboard is read only for the paste keys, and only while a
        // field takes typing: Home's search, or a Peek field being edited.
        let field_limit = if self.menu_open() {
            None
        } else if searching || (tasks && self.tasks.takes_text()) {
            Some(SEARCH_LIMIT)
        } else if self.browse.screen == Screen::Peek {
            self.peek.field_limit()
        } else {
            None
        };
        if let Some(limit) = field_limit {
            // An egui paste and the keys are never both used for one press.
            let clipboard = match pasted {
                Some(text) => Some(text),
                None if paste_chord => crate::win::clipboard_text(),
                None => None,
            };
            if let Some(text) = clipboard {
                typed.push_str(&clean_paste(&text, limit));
            }
        }
        if own_cover && self.browse.screen == Screen::Library && !self.menu_open() && self.setup.is_none() {
            self.opened_by_hover = false;
            self.library_own_cover(ctx, now);
        }
        if !actions.is_empty() || !typed.is_empty() || erase || !pin_steps.is_empty() {
            // The keyboard is in use: the panel no longer follows the pointer.
            self.opened_by_hover = false;
        }
        for step in pin_steps {
            self.pad_last = false;
            self.step_home_pin(step, now);
        }
        // Typing on Home goes into the search field, unless the Power menu
        // is open over it.
        if searching
            && !self.menu_open()
            && (!typed.is_empty() || erase)
        {
            self.moving_pin = false;
            if erase {
                self.query.pop();
            }
            for c in typed.chars().filter(|c| !c.is_control()) {
                if self.query.chars().count() < SEARCH_LIMIT {
                    self.query.push(c);
                }
            }
            if self.query.trim().is_empty() {
                self.query.clear();
            }
            self.result_focus = 0;
            self.update_results();
        }
        if tasks && !self.menu_open() && self.tasks.takes_text() {
            if find {
                self.search_tasks();
            }
            if !typed.is_empty() || erase {
                self.tasks.type_text(&typed, erase, SEARCH_LIMIT);
            }
        }
        // While Peek's field is open, typing goes into it and only Enter
        // and Esc act.
        if self.browse.screen == Screen::Peek
            && !self.menu_open()
            && self.peek.editing.is_some()
        {
            self.peek.type_text(&typed, erase);
            actions.retain(|nav| matches!(nav, Nav::Accept | Nav::Back | Nav::Next | Nav::Prev));
        }
        if menu_key && !self.menu_open() {
            self.pad_last = false;
            self.opened_by_hover = false;
            if tasks {
                self.task_menu_key();
            } else if open_apps {
                self.open_row_menu(None);
            } else {
                // Beside the item, where it was last drawn.
                let at = self.focused_hit().unwrap_or_else(|| ctx.content_rect().center());
                self.open_item_menu(at);
            }
        }
        for action in actions {
            self.pad_last = false;
            self.act(action, ctx, now);
        }
        // Held down, it is still one press.
        let mute = ctx.input(|i| {
            i.events.iter().any(|event| {
                matches!(event, egui::Event::Key { key: Key::M, pressed: true, repeat: false, .. })
            })
        });
        if mute && self.browse.screen == Screen::Sound && !self.menu_open() {
            self.pad_last = false;
            self.opened_by_hover = false;
            self.sound_mute(now);
        }
    }

    fn handle_pointer(&mut self, ctx: &egui::Context, window: Rect, now: f64) {
        let (pos, clicked, menu_click, hide_click, scroll) = ctx.input(|i| {
            // Wheel events are read directly; egui's smoothed value trails
            // off over many frames, which makes stepping feel late.
            let scroll: f32 = i
                .events
                .iter()
                .filter_map(|event| match event {
                    egui::Event::MouseWheel { unit, delta, .. } => Some(match unit {
                        egui::MouseWheelUnit::Line => delta.y * WHEEL_STEP,
                        egui::MouseWheelUnit::Page => delta.y * WHEEL_STEP * 4.0,
                        egui::MouseWheelUnit::Point => delta.y,
                    }),
                    _ => None,
                })
                .sum();
            (
                i.pointer.hover_pos(),
                i.pointer.primary_clicked(),
                i.pointer.secondary_clicked(),
                i.pointer.button_clicked(egui::PointerButton::Middle),
                scroll,
            )
        });
        // A pointer that is merely resting on a tile must not pull the focus
        // back while the keyboard or a controller is moving it.
        let moved = match (pos, self.last_pointer) {
            (Some(now_at), Some(before)) => now_at != before,
            _ => false,
        };
        if pos.is_some() {
            self.last_pointer = pos;
        }
        if moved || clicked || menu_click || hide_click {
            self.pad_last = false;
        }
        let pos = pos.filter(|pos| window.contains(*pos));
        let target = pos.and_then(|pos| hit::target_at(&self.hits, pos));
        if clicked && target == Some(Target::Power) {
            self.close_item_menu();
            self.tasks.leave();
            if self.browse.power_open() {
                self.browse.close_power();
            } else {
                self.browse.open_power();
            }
            return;
        }
        if self.browse.power_open() {
            // The menu has the pointer to itself: a row under the pointer
            // takes the focus and a click chooses it; a click anywhere
            // outside the menu closes it and does nothing else.
            match target {
                Some(Target::PowerItem(index)) => {
                    if moved || clicked {
                        if let Some(power) = self.browse.power.as_mut() {
                            power.focus_on(index);
                        }
                    }
                    if clicked {
                        self.act_in_power_menu(Nav::Accept, now);
                    }
                }
                Some(Target::PowerMenu) => {}
                _ if clicked || menu_click || hide_click => self.browse.close_power(),
                _ => {}
            }
            return;
        }
        if self.item_menu.is_some() {
            let touched = moved || clicked;
            let again = self.item_menu_pointer(ctx, target, touched, clicked, menu_click, now);
            if !again {
                if hide_click {
                    self.close_item_menu();
                }
                return;
            }
        }
        // The player's buttons are there on every tab. What is being
        // dragged keeps the pointer until it is let go.
        if let Some(Target::Song(press)) = target
            && self.pin_drag.is_none()
            && !self.dragging_volume()
        {
            if clicked {
                self.press_song(press);
            }
            return;
        }
        if target == Some(Target::Update) && self.pin_drag.is_none() && !self.dragging_volume() {
            if clicked {
                self.install_update(now);
            }
            return;
        }
        if target == Some(Target::SongPlayer) && self.pin_drag.is_none() && !self.dragging_volume() {
            if clicked {
                self.go(Screen::Music, ctx);
            }
            return;
        }
        if self.setup.is_some() && !matches!(target, Some(Target::Tab(_))) {
            let touched = moved || clicked || menu_click;
            return self.setup_pointer(target, pos, touched, clicked, menu_click, scroll, now);
        }
        if self.browse.screen == Screen::Tasks && !matches!(target, Some(Target::Tab(_))) {
            let touched = moved || clicked || menu_click;
            return self.tasks_pointer(ctx, target, pos, touched, clicked, menu_click, hide_click, scroll, now);
        }
        if self.browse.screen == Screen::Sound && !matches!(target, Some(Target::Tab(_))) {
            self.sound_pointer(ctx, target, moved || clicked, clicked, now);
            if scroll == 0.0 {
                return;
            }
        }
        if self.browse.screen == Screen::Home && self.task_covers() {
            // A menu or a sheet of an open app. A right click outside it
            // opens the next one.
            let touched = moved || clicked || menu_click;
            self.tasks_pointer(ctx, target, pos, touched, clicked, menu_click, false, 0.0, now);
            if !menu_click || self.task_covers() {
                return;
            }
        }
        if self.drag_pin(ctx, pos, now) {
            return;
        }
        if clicked || menu_click || hide_click {
            self.moving_pin = false;
        }
        // The lists scroll under the wheel, so what is under a resting pointer
        // changes: it takes the focus. Elsewhere the wheel steps the focus,
        // and a pointer that trembles while the wheel turns must not pull it
        // back.
        let scrolls = matches!(
            self.browse.screen,
            Screen::Library | Screen::Apps | Screen::Optimize
        );
        let wheeling = now < self.wheel_until;
        let touched = if scrolls {
            moved || wheeling || clicked || menu_click || hide_click
        } else {
            (moved && !wheeling) || clicked || menu_click || hide_click
        };
        if self.browse.screen == Screen::Home
            && self.open_row_pointer(ctx, target, pos, touched, clicked, menu_click, hide_click, now)
        {
            return;
        }
        match target {
            Some(Target::Tab(index)) => {
                if clicked && let Some(screen) = Screen::ALL.get(index) {
                    self.go(*screen, ctx);
                }
            }
            Some(Target::Filter) => {
                if clicked {
                    self.next_library_filter(now);
                }
            }
            Some(Target::Section(index)) => {
                if clicked && let Some(section) = settings_page::Section::ALL.get(index) {
                    self.show_section(*section);
                }
            }
            Some(Target::Setup) => {
                if clicked {
                    self.open_setup(ctx, now);
                }
            }
            Some(Target::Game(index)) if touched => {
                self.moving_pin = false;
                self.home.zone = Zone::Games;
                self.home.game = index;
            }
            Some(Target::App(index)) if touched => {
                // The pointer taking the focus puts a picked-up pin down.
                if index != self.home.app {
                    self.moving_pin = false;
                }
                self.home.zone = Zone::Apps;
                self.home.app = index;
            }
            Some(Target::Item(index)) if touched => match self.browse.screen {
                Screen::Home => self.result_focus = index,
                Screen::Library => self.browse.library.focus = index,
                Screen::Apps => self.browse.apps.focus = index,
                Screen::Optimize => self.optimize.focus_on(index),
                Screen::Peek => self.peek.focus_on(index),
                Screen::Sound | Screen::Tasks | Screen::Music => {}
                Screen::Desktop | Screen::Settings => {
                    if let Some((action, _)) = self.list_rows().get(index) {
                        self.set_list_focus(*action);
                    }
                }
            },
            _ => {}
        }
        // A tab and the filter are their own actions, not the focused item's.
        if let (Some(Target::Item(index)), Screen::Peek, true) = (target, self.browse.screen, clicked)
        {
            let after = self.peek.click(index, &self.data_dir);
            self.peek_after(after, now);
        } else if self.browse.screen != Screen::Sound
            && target.is_some_and(|target| !matches!(target, Target::Tab(_) | Target::Filter | Target::Setup | Target::Section(_) | Target::Song(_)))
        {
            if clicked {
                self.act(Nav::Accept, ctx, now);
            } else if menu_click {
                let item = matches!(target, Some(Target::Game(_) | Target::App(_) | Target::Item(_)));
                match (self.browse.screen, pos) {
                    (Screen::Home | Screen::Library | Screen::Apps, Some(at)) => {
                        if item {
                            self.open_item_menu(at);
                        }
                    }
                    _ => self.act(Nav::Menu, ctx, now),
                }
            } else if hide_click {
                self.act(Nav::Hide, ctx, now);
            }
        }

        if scroll != 0.0 {
            self.wheel_until = now + 0.35;
        }
        // The lists scroll freely under the wheel.
        let list = match self.browse.screen {
            Screen::Library => Some(&mut self.browse.library),
            Screen::Apps => Some(&mut self.browse.apps),
            Screen::Optimize => Some(&mut self.optimize.list),
            _ => None,
        };
        if let Some(list) = list {
            if scroll != 0.0 {
                list.free = true;
                // Clamped to the ends of the list when it is next drawn.
                list.scroll = (list.scroll - scroll * WHEEL_SCROLL).max(0.0);
                ctx.request_repaint();
            }
            return;
        }

        // Elsewhere the wheel moves the focus a step at a time; on Home it
        // steps along the games.
        self.wheel -= scroll;
        let steps = (self.wheel / WHEEL_STEP).trunc();
        self.wheel -= steps * WHEEL_STEP;
        let nav = match (self.browse.screen, steps > 0.0) {
            (Screen::Home, true) => Nav::Down,
            (Screen::Home, false) => Nav::Up,
            (_, true) => Nav::Down,
            (_, false) => Nav::Up,
        };
        if self.browse.screen == Screen::Home && steps != 0.0 && self.query.is_empty() {
            self.moving_pin = false;
            self.home.zone = Zone::Games;
        }
        for _ in 0..steps.abs() as usize {
            self.act(nav, ctx, now);
        }
    }

    /// Lets the pointer drag a pinned app on Home to a new place. True while
    /// a drag has the pointer, including the frame it ends on, so the drop
    /// is not also taken as a click.
    fn drag_pin(&mut self, ctx: &egui::Context, pos: Option<egui::Pos2>, now: f64) -> bool {
        let (down, dragging, origin) = ctx.input(|i| {
            (
                i.pointer.primary_down(),
                i.pointer.is_decidedly_dragging(),
                i.pointer.press_origin(),
            )
        });
        let count = self.movable_pins();
        if self.pin_drag.is_none() {
            let on_home = self.browse.screen == Screen::Home && self.query.is_empty();
            let (Some(origin), Some(pos)) = (origin, pos) else {
                return false;
            };
            // A press held still is not a drag.
            if !on_home || !dragging || origin.distance(pos) < PIN_DRAG_START {
                return false;
            }
            let from = hit::pinned_tiles(&self.hits)
                .find(|(_, tile)| tile.contains(origin))
                .map(|(index, _)| index);
            let Some(from) = from.filter(|from| *from < count) else {
                return false;
            };
            self.moving_pin = false;
            self.home.zone = Zone::Apps;
            self.home.app = from;
            self.pin_drag = Some(shell::PinDrag {
                from,
                gap: from,
                at: pos,
            });
        }
        let Some(mut drag) = self.pin_drag else {
            return false;
        };
        if let Some(pos) = pos {
            drag.at = pos;
            if let Some(gap) = hit::drop_gap(&self.hits, pos, count) {
                drag.gap = gap;
            }
        }
        if down {
            self.pin_drag = Some(drag);
        } else {
            self.pin_drag = None;
            let to = usage::drop_position(drag.from, drag.gap);
            self.move_home_pin(drag.from, to, now);
        }
        ctx.request_repaint();
        true
    }

    // ----- drawing --------------------------------------------------------

    /// The short line at the right of the tab row: a message if there is
    /// one, otherwise what the buttons do here.
    fn note(&mut self, now: f64) -> (String, bool) {
        if let Some((text, until)) = &self.toast {
            if *until > now {
                return (text.clone(), true);
            }
            self.toast = None;
        }
        // The keys shown are the controller's after a controller was used,
        // and the keyboard's otherwise.
        let pad = self.pad_last;
        let key = |on_pad: &str, on_keys: &str, does: &str| {
            format!("{}  {does}", if pad { on_pad } else { on_keys })
        };
        let pin = key("\u{2261}", "Del", "Pin");
        let on_home = key("\u{2261}", "Del", "On Home");
        let hide = key("X", "F2", "Hide");
        let close = key("B", "Esc", "Close");
        let as_admin = key("RT", "Ctrl+Enter", "As admin");
        let confirm = vec![key("A", "Enter", "Confirm"), key("B", "Esc", "Cancel")];
        if let Some(power) = &self.browse.power {
            let parts = if power.confirming.is_some() {
                confirm
            } else {
                vec![key("A", "Enter", "Choose"), key("B", "Esc", "Close menu")]
            };
            return (parts.join("   \u{b7}   "), false);
        }
        if let Some(menu) = &self.item_menu {
            let parts = if menu.asks() {
                confirm
            } else {
                vec![key("A", "Enter", "Choose"), key("B", "Esc", "Close menu")]
            };
            return (parts.join("   \u{b7}   "), false);
        }
        let setup = key("Y", "F6", "Setup");
        let parts: Vec<String> = match self.browse.screen {
            _ if self.setup.is_some() => self
                .setup_hints()
                .into_iter()
                .map(|(on_pad, on_keys, does)| key(on_pad, on_keys, does))
                .collect(),
            Screen::Home if self.task_covers() => self
                .tasks_hints()
                .into_iter()
                .map(|(on_pad, on_keys, does)| key(on_pad, on_keys, does))
                .collect(),
            Screen::Home if self.command_waits(now) => confirm,
            Screen::Home
                if !self.query.is_empty()
                    && matches!(self.results.get(self.result_focus), Some(Found::Command(_))) =>
            {
                vec!["Enter  Do it".to_owned(), "Esc  Clear".to_owned()]
            }
            Screen::Home if !self.query.is_empty() => vec![
                "Enter  Open".to_owned(),
                "Ctrl+Enter  As admin".to_owned(),
                "Esc  Clear".to_owned(),
            ],
            Screen::Home if self.pin_drag.is_some() => vec!["Drop to place the pin".to_owned()],
            Screen::Home if self.moving_pin => {
                vec![key("D-pad", "Arrows", "Move"), key("A", "Enter", "Done")]
            }
            Screen::Home if self.home.zone == Zone::Apps && self.home.app < self.movable_pins() => {
                vec![
                    key("A", "Enter", "Open"),
                    as_admin,
                    pin,
                    hide,
                    key("L3", "Alt+\u{2190}\u{2192}", "Move"),
                    close,
                ]
            }
            Screen::Home if self.home.zone == Zone::Open => vec![
                key("A", "Enter", "Switch to"),
                key("X", "Del", "Close"),
                key("\u{2261}", "Shift+F10", "More"),
                key("B", "Esc", "Close panel"),
            ],
            Screen::Home if self.home.zone == Zone::Games => {
                vec![key("A", "Enter", "Open"), setup, as_admin, pin, hide, close]
            }
            Screen::Home => vec![key("A", "Enter", "Open"), as_admin, pin, hide, close],
            Screen::Library => {
                let from_apps = matches!(
                    screens::library_item(&self.shown_games, self.browse.library.focus),
                    Some(LibraryItem::Game(game))
                        if game.id.starts_with("app:")
                );
                let cover = if self.pad_last {
                    key("R3", "F4", "Cover")
                } else {
                    "F4  Cover   \u{b7}   Shift+F4  Own picture".to_owned()
                };
                let mut parts = if from_apps {
                    vec![
                        key("A", "Enter", "Play"),
                        as_admin,
                        hide,
                        key("L3", "F3", "To Apps"),
                        cover,
                    ]
                } else {
                    vec![key("A", "Enter", "Play"), as_admin, pin, hide, cover]
                };
                // A controller opens it from Home; all its buttons have
                // another use here.
                if !pad && self.setup_offered() {
                    parts.insert(1, setup);
                }
                parts
            }
            Screen::Apps => vec![
                key("A", "Enter", "Open"),
                as_admin,
                on_home,
                hide,
                key("L3", "F3", "To Library"),
            ],
            Screen::Optimize if self.optimize.confirming.is_some() => confirm,
            Screen::Optimize => vec![key("A", "Enter", "Tick or choose"), close],
            Screen::Settings if self.hidden_page.is_some() => {
                vec![key("A", "Enter", "Choose"), key("B", "Esc", "Back")]
            }
            Screen::Settings if self.on_sections => vec![key("A", "Enter", "Open"), close],
            Screen::Settings => vec![
                key("A", "Enter", "Change"),
                key("\u{25c0}", "Left", "Sections"),
                close,
            ],
            Screen::Peek => self
                .peek
                .hints()
                .into_iter()
                .filter(|(on_pad, _, _)| !(pad && on_pad.is_empty()))
                .map(|(on_pad, on_keys, does)| key(on_pad, on_keys, does))
                .collect(),
            Screen::Desktop => vec![key("A", "Enter", "Choose"), close],
            Screen::Music => vec![key("A", "Enter", "Type in Spotifast"), close],
            Screen::Tasks => self
                .tasks_hints()
                .into_iter()
                .map(|(on_pad, on_keys, does)| key(on_pad, on_keys, does))
                .collect(),
            Screen::Sound => self
                .sound_hints()
                .into_iter()
                .map(|(on_pad, on_keys, does)| key(on_pad, on_keys, does))
                .collect(),
        };
        let hint = parts.join("   \u{b7}   ");
        (hint, false)
    }

    #[allow(clippy::too_many_arguments)]
    fn draw(
        &mut self,
        ui: &egui::Ui,
        window: Rect,
        peek: f32,
        progress: f32,
        dt: f32,
        clock: Now,
        now: f64,
    ) {
        let painter = ui.painter();
        let form = self.settings.look.theme().form;
        let card = geometry::card_rect(window, form);

        // While a game is drawing, the pill shows the graphics card's and
        // the processor's temperature and the frame rate: in small text at
        // rest, and beside the clock under the pointer. A thread reads them
        // and asks for a frame only when the line has changed.
        let line = self
            .stats
            .lock()
            .ok()
            .and_then(|line| line.clone())
            .filter(|_| self.settings.show_readings);
        let stats_text = line.clone();
        let rest = if line.is_some() {
            geometry::READOUT
        } else {
            geometry::SLIVER
        };
        // The clock and what is beside it give way to a notice.
        let told = self.hang.grown;
        let pill_size = geometry::PILL + (geometry::NOTICE - geometry::PILL) * told;
        let panel_rect = geometry::capsule_rect(window, form, rest, pill_size, peek, progress);

        // The panel takes on the colour of the focused game's cover.
        let focused_cover = match self.browse.screen {
            Screen::Home if self.home.zone == Zone::Games => self
                .content
                .games
                .get(self.home.game)
                .and_then(|game| game.cover.as_deref()),
            Screen::Library => match screens::library_item(&self.shown_games, self.browse.library.focus) {
                Some(LibraryItem::Game(game)) => game.cover.as_deref(),
                _ => None,
            },
            _ => None,
        };
        // The focused game lends the interface its colour; without one the
        // look's own accent is used.
        let theme = self.settings.look.theme();
        let lent = match focused_cover {
            Some(path) => self.images.average(path).map(crate::ui::theme::accent_from),
            None => Some(theme.accent),
        };
        if let Some(lent) = lent {
            self.tint = [lent.r(), lent.g(), lent.b()];
        }
        let mut channel = |name: &str, target: u8| {
            self.springs
                .value(widgets::key(name, 0), f32::from(target), dt)
                .round()
                .clamp(0.0, 255.0) as u8
        };
        let tint = egui::Color32::from_rgb(
            channel("tint-r", self.tint[0]),
            channel("tint-g", self.tint[1]),
            channel("tint-b", self.tint[2]),
        );
        let tab_fade = widgets::ease_out(self.springs.value(widgets::key("tab-fade", 0), 1.0, dt));

        // The sliver's ends are round; the pill is round at the ends; the
        // panel's corners are the look's own.
        let shown = geometry::amount(peek, progress);
        let rest_radius = widgets::lerp(rest.y / 2.0, geometry::PILL.y / 2.0, peek);
        let radius = widgets::lerp(rest_radius, form.panel_radius, progress).round() as u8;
        // A floating capsule is rounded all round. One on the top edge is a
        // notch, square above and rounded below, except that the light
        // sliver at rest is round at all four corners, and the ground under
        // it must not show past them.
        let top = if form.floats() {
            radius
        } else if line.is_none() {
            (f32::from(radius) * (1.0 - shown)).round() as u8
        } else {
            0
        };
        let corners = egui::CornerRadius {
            nw: top,
            ne: top,
            sw: radius,
            se: radius,
        };

        // Cut the window to the capsule's current rectangle while it grows
        // and shrinks, so clicks beside it reach whatever is underneath, and
        // put the blur behind it.
        let scale = ui.ctx().pixels_per_point();
        // The shape is cut once the Peek tab has said whether its page needs
        // a hole, below.
        let shape = geometry::window_shape(panel_rect, window, form, shown, scale);
        self.place_blur(ui.ctx(), window, panel_rect, f32::from(radius), shown);
        let blurred = self.backdrop.as_ref().is_some_and(backdrop::Backdrop::is_showing);
        panel::backdrop(
            painter,
            panel_rect,
            corners,
            &theme,
            self.settings.glass,
            progress,
            shown,
            blurred,
        );

        // At rest the sliver is a light bar, so it can be found on a dark
        // screen; it darkens into the pill as it grows. The strip with the
        // readings stays dark, so its small text can be read.
        // It takes on another colour while others hear an app of this PC.
        let sending = self.sending_sign();
        let heard = sending.as_ref().is_some_and(|(_, app)| *app);
        let resting = if heard {
            others::SENDING
        } else {
            egui::Color32::from_gray(190)
        };
        if heard && line.is_some() {
            let at = Pos2::new(panel_rect.left() + 9.0, panel_rect.center().y);
            painter.circle_filled(at, 3.0, resting.gamma_multiply(1.0 - progress));
        }
        match &line {
            None if shown < 1.0 => {
                painter.rect_filled(
                    panel_rect,
                    corners,
                    resting.gamma_multiply(1.0 - shown),
                );
            }
            Some(line) if shown < 0.5 => {
                painter.text(
                    panel_rect.center(),
                    Align2::CENTER_CENTER,
                    line,
                    widgets::font(10.5, Weight::Semibold),
                    INK.gamma_multiply(1.0 - shown * 2.0),
                );
            }
            _ => {}
        }

        let pill = geometry::pill_rect(window, form, shown);
        let reading = shown > 0.5 && progress < 0.5;
        let line = line.filter(|_| reading);
        if let Some(line) = &line {
            painter.text(
                Pos2::new(pill.right() - 16.0, pill.center().y),
                Align2::RIGHT_CENTER,
                line,
                widgets::font(13.0, Weight::Regular),
                MUTED.gamma_multiply(((shown - 0.5) * 2.0) * (1.0 - progress * 2.0) * (1.0 - told)),
            );
        }

        // The clock sits in the middle of the pill, or at its left when the
        // readings are beside it, and slides to the panel's top-left corner
        // as it opens. The sliver is too small to hold it.
        // With a song beside it, it makes room by moving to the right.
        // What is sent to others goes before a song.
        let beside_song = stats_text.is_none() && (sending.is_some() || self.song().is_some());
        let aside = self
            .springs
            .value(widgets::key("song-clock", 0), f32::from(u8::from(beside_song)), dt);
        let pill_centre = if line.is_some() {
            Pos2::new(pill.left() + 46.0, pill.center().y)
        } else {
            let right = pill.right() - 46.0;
            Pos2::new(widgets::lerp(pill.center().x, right, aside), pill.center().y)
        };
        if beside_song && reading {
            let fade = ((shown - 0.5) * 2.0) * (1.0 - progress * 2.0) * aside * (1.0 - told);
            let right = pill.right() - 86.0;
            match &sending {
                Some(sign) => Self::draw_pill_sign(painter, INK, pill, right, sign, fade),
                None => self.draw_pill_song(painter, &theme, pill, right, fade),
            }
        }
        let open_spot = Pos2::new(
            panel_rect.right() - crate::ui::theme::size::PAD - 34.0,
            panel_rect.top() + crate::ui::theme::size::HEADER / 2.0,
        );
        let spot = pill_centre + (open_spot - pill_centre) * progress;
        if shown > 0.5 {
            painter.text(
                spot,
                Align2::CENTER_CENTER,
                clock.time_text(),
                widgets::font(widgets::lerp(15.0, 13.5, progress), Weight::Semibold),
                INK.gamma_multiply((shown - 0.5) * 2.0 * (1.0 - told)),
            );
        }
        if told > 0.5 && progress < 0.5 {
            let alpha = (told - 0.5) * 2.0 * (1.0 - progress * 2.0);
            let pointer = ui.input(|i| i.pointer.hover_pos());
            let painter = painter.with_clip_rect(panel_rect);
            match self.hang.is_up() {
                true => self.draw_hang(&painter, &theme, panel_rect, alpha, pointer),
                false => self.draw_offer(&painter, &theme, panel_rect, alpha, pointer),
            }
        }
        self.hits.clear();
        // The contents fade in over the second half of the opening, once
        // the panel is large enough to hold them.
        let enter = ((progress - 0.45) / 0.55).clamp(0.0, 1.0);
        let alpha = widgets::ease_out(enter);
        if progress <= 0.01 || alpha <= 0.0 {
            // No contents, so no page and no hole: the window is cut to the
            // capsule alone. This is the only cut at rest, while the pill
            // grows under the pointer, and through the second half of the
            // closing; without it the window kept a cut taken from the
            // larger open window, which missed the sliver entirely.
            self.cut_window(shape, None);
            return;
        }
        // The search line, with the readings and the date before the clock.
        // A song takes the date's room, and gives way to a search.
        let query = if self.browse.screen == Screen::Tasks { &self.tasks.query } else { &self.query };
        let song = self.song().is_some() && (query.is_empty() || self.setup.is_some());
        let searching = !query.is_empty() && self.setup.is_none();
        let date = clock.date_text();
        let taken_from = shell::header(
            painter,
            card,
            &theme,
            alpha,
            match self.browse.screen {
                _ if self.setup.is_some() => "",
                Screen::Tasks => &self.tasks.query,
                _ => &self.query,
            },
            match self.browse.screen {
                Screen::Home if self.setup.is_none() => "Search, or type a command",
                Screen::Tasks if self.tasks.takes_text() => "Search what is running",
                _ => "Tiddy",
            },
            stats_text.as_deref(),
            (!song).then_some(date.as_str()),
        );
        if song {
            self.draw_song(painter, &theme, card, taken_from, alpha);
        }
        // Before the song or the date, unless a search needs the room.
        if !searching {
            let right = if song { card.right() - song::LEFT } else { taken_from };
            self.draw_update_notice(painter, &theme, card, right - 16.0, alpha);
        }
        let icon_cache = self.data_dir.join("cache");
        // Lay out against the full-size panel so nothing shifts as it grows.
        // A tab that has just been switched to fades in and rises a little.
        let frame = Frame {
            ui,
            area: panel::content_area(card).translate(egui::vec2(0.0, (1.0 - tab_fade) * 10.0)),
            alpha: alpha * tab_fade,
            enter,
            fade: tab_fade,
            dt,
            icon_cache: &icon_cache,
            theme,
            accent: tint,
        };
        match self.browse.screen {
            _ if self.setup.is_some() => self.draw_setup(&frame),
            Screen::Home => shell::home(
                &frame,
                &shell::HomeView {
                    theme: &theme,
                    accent: tint,
                    panel: card,
                    content: &self.content,
                    loaded: self.loaded,
                    focus: self.home,
                    query: &self.query,
                    results: &self.results,
                    result_focus: self.result_focus,
                    commands: &self.commands,
                    confirming: self.command_waits(now),
                    now: std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(0, |since| since.as_secs()),
                    pad: self.pad_last,
                    moving: self.moving_pin,
                    drag: self.pin_drag,
                    admin: &self.admin_marks,
                    profiles: &self.profiles,
                    open: self.open_row.view(&self.settings, &self.tasks.busy, self.pad_last),
                },
                &mut self.images,
                &mut self.springs,
                &mut self.hits,
            ),
            Screen::Library => panel::library(
                &frame,
                &self.shown_games, &self.content.game_pins,
                &self.admin_marks,
                self.settings.small_covers,
                self.library_filter.title(),
                &mut self.browse.library,
                &mut self.images,
                &mut self.springs,
                &mut self.hits,
            ),
            Screen::Apps => panel::apps(
                &frame,
                &self.content.all_apps,
                &self.admin_marks,
                &mut self.browse.apps,
                &mut self.images,
                &mut self.springs,
                &mut self.hits,
            ),
            Screen::Desktop | Screen::Settings => {
                let rows: Vec<DesktopRow> = self
                    .list_rows()
                    .into_iter()
                    .map(|(_, row)| row)
                    .collect();
                let mut focus = self.desktop_focus_index();
                let about = self.section_line(&about_line(self.settings.look, self.blur_state()));
                let mut area = frame.area;
                if self.has_sections() {
                    let news = self.newer_version_row().map(|_| settings_page::Section::Help);
                    area = settings_page::draw(
                        &frame,
                        self.section,
                        self.on_sections,
                        news,
                        &mut self.springs,
                        &mut self.hits,
                    );
                    if self.on_sections {
                        focus = usize::MAX;
                    }
                }
                panel::desktop(
                    &Frame { area, ..frame },
                    &rows,
                    focus,
                    if self.hidden_page.is_some() {
                        "Hidden games and apps are left out of Home, the Library, Apps and search."
                    } else if self.browse.screen == Screen::Settings {
                        &about
                    } else {
                        &self.desktop_summary
                    },
                    &mut self.springs,
                    &mut self.hits,
                );
            }
            Screen::Optimize => panel::optimize(
                &frame,
                &mut self.optimize,
                &self.settings.baseline,
                &mut self.springs,
                &mut self.hits,
            ),
            Screen::Sound => self.draw_sound(&frame, now),
            Screen::Tasks => self.draw_tasks(&frame, card),
            Screen::Peek | Screen::Music => {}
        }
        let (note, is_message) = self.note(now);
        // The Peek tab: its page shows only once the panel and the tab have
        // settled, and never under the Power menu; it is put away the moment
        // the panel starts to close.
        let settled = progress >= 0.999
            && tab_fade >= 0.99
            && self.shell.phase() == Phase::Open
            && !self.browse.power_open()
            && !self.win.as_ref().is_some_and(Win::is_hidden);
        let mut hole = None;
        // The Music tab holds Spotifast's window in the same way.
        if self.browse.screen == Screen::Music {
            let page = geometry::music_page(card, form.panel_radius);
            let view = crate::peek::dock::View {
                settled,
                page: self.page_on_desktop(window, page, scale),
                ..Default::default()
            };
            let message = is_message.then_some(note.as_str());
            if self.draw_music(&frame, card, page, view, message) {
                hole = Some(geometry::to_pixels(page, window, scale));
            }
        }
        if self.browse.screen == Screen::Peek {
            let page = geometry::peek_page(card, form.panel_radius);
            let status = self.peek.status();
            let view = crate::peek::dock::View {
                settled,
                reference: self.peek.current,
                closed: self.peek.current.is_some() && status.closed == self.peek.current,
                page: self.page_on_desktop(window, page, scale),
            };
            let return_to = self.win.as_ref().map_or(0, Win::previous_foreground);
            self.peek.sync(view, return_to);
            let own = self.win.as_ref().map_or(0, Win::raw);
            let front = crate::peek::window::foreground();
            // Pressing the button puts Tiddy in front before the press is
            // over; the button stays until then.
            let pressing = self.peek.offer_typing && ui.input(|input| input.pointer.any_down());
            self.peek.offer_typing = self.peek.hole().is_some()
                && front != status.window
                && (front != own || pressing);
            self.peek.draw(
                &frame,
                card,
                page,
                is_message.then_some(note.as_str()),
                &mut self.springs,
                &mut self.hits,
            );
            hole = self
                .peek
                .hole()
                .map(|_| geometry::to_pixels(page, window, scale));
        }
        self.cut_window(shape, hole);
        shell::rail(
            ui.painter(),
            card,
            &theme,
            alpha,
            &self.browse,
            &mut self.hits,
        );
        // The footer runs under the screen's own area: beside the rail, and
        // on Home (unless searching) beside the pane.
        let beside_pane =
            self.browse.screen == Screen::Home && self.query.is_empty() && self.setup.is_none();
        let strip = Rect::from_min_max(
            Pos2::new(
                card.left() + crate::ui::theme::size::RAIL,
                card.bottom() - panel::FOOTER,
            ),
            Pos2::new(
                if beside_pane { shell::pane_rect(card).left() } else { card.right() },
                card.bottom(),
            ),
        );
        // On Home the pane names what is in focus; an app's name is said
        // here as well, since its tile is only an icon.
        let title = match (self.browse.screen, self.home.zone) {
            (Screen::Home, Zone::Apps) if beside_pane => {
                self.content.apps.get(self.home.app).map(|app| app.name.clone())
            }
            (Screen::Home, Zone::Open) if beside_pane => self.open_name(),
            _ => None,
        };
        // On the Peek and Music tabs the page takes the footer's place, and
        // messages show above it.
        if !matches!(self.browse.screen, Screen::Peek | Screen::Music) {
            panel::footer(
                ui.painter(),
                strip,
                theme.line,
                alpha,
                title.as_deref(),
                is_message.then_some(note.as_str()),
                if is_message { "" } else { &note },
            );
        }
        // The Power menu is drawn last, over the screen and the rail, so it
        // also takes the pointer first.
        if let Some(power) = &self.browse.power {
            panel::power_menu(
                ui.painter(),
                shell::power_button_rect(card),
                &theme,
                tint,
                alpha,
                power,
                &mut self.hits,
            );
        }
        self.draw_item_menu(ui.painter(), &theme, tint, card, alpha);
        if self.browse.screen == Screen::Home {
            let frame = Frame {
                area: panel::content_area(card),
                ui,
                alpha,
                enter,
                fade: tab_fade,
                dt,
                icon_cache: &icon_cache,
                theme,
                accent: tint,
            };
            self.draw_task_menu(&frame, card);
            self.draw_task_sheet(&frame, card);
        }
        if is_message {
            ui.ctx().request_repaint_after(Duration::from_millis(250));
        }
    }

    // ----- test hook ------------------------------------------------------

    /// The name of whatever has the focus, for the control hook's report.
    fn focused_name(&self) -> String {
        if let Some(row) = self.item_menu_focused() {
            return row;
        }
        if let Some(setup) = self.setup_focused_name().filter(|_| !self.browse.power_open()) {
            return setup;
        }
        let c = &self.content;
        if let Some(power) = &self.browse.power {
            return PowerEntry::ALL
                .get(power.focus)
                .map_or_else(String::new, |entry| {
                    if power.confirming.is_some() {
                        format!("Power: {} (confirming)", entry.title())
                    } else {
                        format!("Power: {}", entry.title())
                    }
                });
        }
        match self.browse.screen {
            Screen::Home if self.task_covers() => self.tasks_focused_name(),
            Screen::Home if !self.query.is_empty() => match self.results.get(self.result_focus) {
                Some(Found::Game(i)) => c.all_games.get(*i).map(|g| g.name.clone()),
                Some(Found::App(i)) => c.all_apps.get(*i).map(|a| a.name.clone()),
                Some(Found::Command(i)) => self.commands.get(*i).map(|row| row.title.clone()),
                None => None,
            },
            Screen::Home => match self.home.zone {
                Zone::Games => c.games.get(self.home.game).map(|g| g.name.clone()),
                Zone::Apps => c.apps.get(self.home.app).map(|a| a.name.clone()),
                Zone::Open => self.open_name().map(|name| format!("Open: {name}")),
            },
            Screen::Library => {
                screens::library_item(&self.shown_games, self.browse.library.focus).map(
                    |item| match item {
                        LibraryItem::Game(game) => game.name.clone(),
                        LibraryItem::Add => "Add a game".to_owned(),
                    },
                )
            }
            Screen::Apps => {
                let focus = self.browse.apps.focus;
                Some(if let Some(app) = c.all_apps.get(focus) {
                    if app.pinned {
                        format!("{} (pinned)", app.name)
                    } else {
                        app.name.clone()
                    }
                } else {
                    "Add an app".to_owned()
                })
            }
            Screen::Sound => self.sound_focused_name(),
            Screen::Tasks => self.tasks_focused_name(),
            Screen::Music => None,
            Screen::Peek => Some(format!("{:?}", self.peek.focused())),
            Screen::Settings if self.has_sections() && self.on_sections => {
                Some(format!("Section: {}", self.section.title()))
            }
            Screen::Desktop | Screen::Settings => {
                self.list_rows()
                    .get(self.desktop_focus_index())
                    .map(|(_, row)| match (row.value.as_deref(), row.on) {
                        (Some(value), _) => format!("{} ({value})", row.title),
                        (None, Some(on)) => {
                            format!("{} ({})", row.title, if on { "on" } else { "off" })
                        }
                        (None, None) => row.title.clone().into_owned(),
                    })
            }
            Screen::Optimize => match self.optimize.entry(self.optimize.list.focus) {
                Some(OptimizeEntry::Item(at)) => self.optimize.rows.get(at).map(|row| {
                    format!(
                        "{} [{}] {}",
                        row.name,
                        if row.ticked { "x" } else { " " },
                        row.state_text
                    )
                }),
                Some(OptimizeEntry::Action(action)) => Some(self.optimize.action_text(action)),
                None => None,
            },
        }
        .unwrap_or_default()
    }

    /// The control test hook. Commands, one per line in `cmd.txt`:
    /// `toggle`, `key <name>` (or `key Alt+<name>`; `key Ctrl+V` and
    /// `key Shift+Insert` paste from the real clipboard), `pad <name>`, `text <words>`, `snap <file>`,
    /// `look dark|amoled|liquid` (the look, in memory only: the settings
    /// file is not written, so the owner's own choice is untouched),
    /// `glass clear|frosted|smoked` (the glass strength, in memory only in
    /// the same way), `peek on|off` (the pointer taken as on the closed pill or off it,
    /// whatever the real pointer does, so the pill can be seen grown
    /// without a mouse; it never opens the panel), and `power open|close`
    /// (the Power menu over the screen that is showing), `tray
    /// click|open|settings|quit` (as if the notification area's icon was
    /// clicked or its menu used), `wakes` (how often each recurring source
    /// has run, to `wakes.txt`), `pointer off|on` (whether the real pointer
    /// counts), `song on|off` (made-up songs), `cable ready` (act as if the
    /// virtual microphone were set up; nothing is sent), `tasks [window]`
    /// (the Tasks tab's shortcuts) and `quit` (close this copy). A copy run through this hook
    /// never starts a game or an app, and never carries out Sleep, Restart,
    /// Shut down or Sign out.
    fn run_control(&mut self, ctx: &egui::Context, progress: f32) {
        let Some(dir) = self.launch.control.clone() else {
            return;
        };
        while let Ok(line) = self.snapshots.1.try_recv() {
            let _ = std::fs::write(dir.join("snap.txt"), line);
        }
        let command_file = dir.join("cmd.txt");
        crate::quiet::count(crate::quiet::Source::HookPoll);
        // An empty file is one still being written; leave it for the next frame.
        if let Ok(text) = std::fs::read_to_string(&command_file)
            && !text.trim().is_empty()
        {
            let _ = std::fs::remove_file(&command_file);
            for line in text.lines() {
                let (command, rest) = line.split_once(' ').unwrap_or((line, ""));
                match command {
                    // `toggle quiet` opens the panel without taking the
                    // keyboard, as resting the pointer does, so a test can
                    // look at it while another program keeps the keyboard.
                    "toggle" if rest == "quiet" => {
                        if self.shell.wants_open() {
                            self.close(false);
                        } else {
                            self.open_with(ctx, false);
                        }
                    }
                    "toggle" => self.toggle(ctx),
                    "key" => {
                        // `key Alt+Left` holds Alt down for the key;
                        // `key Ctrl+V` and `key Shift+Insert` paste.
                        let (modifiers, rest) = if let Some(rest) = rest.strip_prefix("Alt+") {
                            (egui::Modifiers::ALT, rest)
                        } else if let Some(rest) = rest.strip_prefix("Ctrl+") {
                            (egui::Modifiers::CTRL, rest)
                        } else if let Some(rest) = rest.strip_prefix("Shift+") {
                            (egui::Modifiers::SHIFT, rest)
                        } else {
                            (egui::Modifiers::NONE, rest)
                        };
                        let key = match rest {
                            "Left" => Some(Key::ArrowLeft),
                            "Right" => Some(Key::ArrowRight),
                            "Up" => Some(Key::ArrowUp),
                            "Down" => Some(Key::ArrowDown),
                            "Enter" => Some(Key::Enter),
                            "Escape" => Some(Key::Escape),
                            "Delete" => Some(Key::Delete),
                            "Tab" => Some(Key::Tab),
                            "Backspace" => Some(Key::Backspace),
                            "V" => Some(Key::V),
                            "Insert" => Some(Key::Insert),
                            "Home" => Some(Key::Home),
                            "End" => Some(Key::End),
                            "F2" => Some(Key::F2),
                            "F3" => Some(Key::F3),
                            "F4" => Some(Key::F4),
                            "F" => Some(Key::F),
                            "F5" => Some(Key::F5),
                            "F6" => Some(Key::F6),
                            "M" => Some(Key::M),
                            "Space" => Some(Key::Space),
                            "F10" => Some(Key::F10),
                            _ => None,
                        };
                        // Pressed and let go again, so the next press of the
                        // same key is a new press and not a held key's repeat.
                        if let Some(key) = key {
                            for pressed in [true, false] {
                                self.control_events.push(egui::Event::Key {
                                    key,
                                    physical_key: None,
                                    pressed,
                                    repeat: false,
                                    modifiers,
                                });
                            }
                        }
                    }
                    // `song on|off`: made-up songs, with nothing asked of
                    // the player on this PC.
                    "song" => {
                        self.made_up_songs = rest == "on";
                        ctx.request_repaint();
                    }
                    "cable" => self.others.pretend_ready(),
                    // `tasks`: as if the Tasks shortcut were pressed;
                    // `tasks <window>`: the recovery one, with that window
                    // in front.
                    "tasks" => self.open_on_tasks(ctx, rest.trim().parse().ok()),
                    // `hung <window>`: takes that window for the one in front
                    // when looking for a game that hangs.
                    "hung" => hung::pretend(rest.trim().parse().unwrap_or(0)),
                    "text" => self.control_events.push(egui::Event::Text(rest.to_owned())),
                    // `mouse move|down|up|right <x> <y>`, in points within the window: a
                    // pointer of the test's own. The real one is not moved.
                    "mouse" => {
                        let mut words = rest.split(' ');
                        let does = words.next().unwrap_or_default();
                        let mut place = || words.next().and_then(|word| word.parse().ok());
                        if let (Some(x), Some(y)) = (place(), place()) {
                            let pos = Pos2::new(x, y);
                            self.control_events.push(egui::Event::PointerMoved(pos));
                            if matches!(does, "right" | "middle") {
                                let button = match does {
                                    "right" => egui::PointerButton::Secondary,
                                    _ => egui::PointerButton::Middle,
                                };
                                for pressed in [true, false] {
                                    self.control_events.push(egui::Event::PointerButton {
                                        pos,
                                        button,
                                        pressed,
                                        modifiers: egui::Modifiers::NONE,
                                    });
                                }
                            }
                            if matches!(does, "down" | "up") {
                                self.control_events.push(egui::Event::PointerButton {
                                    pos,
                                    button: egui::PointerButton::Primary,
                                    pressed: does == "down",
                                    modifiers: egui::Modifiers::NONE,
                                });
                            }
                        }
                    }
                    "look" => {
                        use crate::ui::theme::Look;
                        if let Some(look) = match rest {
                            "dark" => Some(Look::Dark),
                            "amoled" => Some(Look::Amoled),
                            "liquid" => Some(Look::Liquid),
                            _ => None,
                        } {
                            // Deliberately not saved.
                            self.settings.look = look;
                        }
                    }
                    "glass" => {
                        use crate::ui::theme::GlassStrength;
                        if let Some(strength) = match rest {
                            "clear" => Some(GlassStrength::Clear),
                            "frosted" => Some(GlassStrength::Frosted),
                            "smoked" => Some(GlassStrength::Smoked),
                            _ => None,
                        } {
                            // Deliberately not saved.
                            self.settings.glass = strength;
                        }
                    }
                    "power" => match rest {
                        "open" => self.browse.open_power(),
                        "close" => self.browse.close_power(),
                        _ => {}
                    },
                    // As if the notification area's icon had been clicked,
                    // or its menu used.
                    "tray" => {
                        use crate::tray::TrayCommand;
                        if let Some(command) = match rest {
                            "click" => Some(TrayCommand::Toggle),
                            "open" => Some(TrayCommand::Open),
                            "settings" => Some(TrayCommand::Settings),
                            "quit" => Some(TrayCommand::Quit),
                            _ => None,
                        } {
                            let _ = self.tray.0.send(command);
                            ctx.request_repaint();
                        }
                    }
                    // Closes this copy the way Quit does, taking its icon
                    // out of the notification area.
                    "quit" => quit(),
                    // Times the panel from inside: `bench open 200`, `bench
                    // tabs 300` or `bench type 600`; the result goes to
                    // `bench.txt`.
                    "bench" => {
                        self.bench = bench::Bench::parse(rest);
                        ctx.request_repaint();
                    }
                    // How often each recurring source has run since start,
                    // and how long this copy has been running.
                    "wakes" => {
                        let report = format!(
                            "uptime_s={:.3}\n{}",
                            ctx.input(|i| i.time),
                            crate::quiet::report()
                        );
                        let _ = std::fs::write(dir.join("wakes.txt"), report);
                    }
                    "lose" => self.lose_graphics = rest == "graphics",
                    // `choose <path>` answers the window for choosing a
                    // file, and `choose` closes it with nothing chosen.
                    "choose" => {
                        if let Some(answer) = self.control_choice.take() {
                            let path = Some(PathBuf::from(rest)).filter(|_| !rest.is_empty());
                            let _ = answer.send(path);
                            ctx.request_repaint();
                        }
                    }
                    "peek" => {
                        self.peek_forced = match rest {
                            "on" => Some(true),
                            "off" => Some(false),
                            _ => None,
                        };
                    }
                    // `pointer off` has this copy take no notice of the
                    // real pointer, and `pointer on` has it do so again.
                    "pointer" => {
                        self.pointer_ignored = rest == "off";
                        self.pointer_leaves = self.pointer_ignored;
                    }
                    // `cursor x y` says where on the desktop the pointer is,
                    // without telling the window, as after a change of size.
                    "cursor" => {
                        self.control_cursor = rest
                            .split_once(' ')
                            .and_then(|(x, y)| Some((x.parse().ok()?, y.parse().ok()?)));
                    }
                    // `displays <left>,<top>,<right>,<bottom>,<scale>` has
                    // the pill's display pass for another, `displays real`
                    // ends that. It is noticed at the next message about it.
                    "displays" => {
                        let numbers: Vec<f32> =
                            rest.split(',').filter_map(|number| number.parse().ok()).collect();
                        let monitor = match numbers[..] {
                            [left, top, right, bottom, scale] => Some(Monitor {
                                left: left as i32,
                                top: top as i32,
                                right: right as i32,
                                bottom: bottom as i32,
                                scale,
                            }),
                            _ => None,
                        };
                        if let Some(display) = crate::placement::display() {
                            monitors::pretend(display.name, monitor);
                        }
                    }
                    // Tiddy Peek: `reference on|off` (in memory only, like
                    // `look`), `reference add <address> [name]` (to every
                    // game's list), `reference select <n>` (a click on the
                    // nth entry of the Peek tab), `reference key open|pin`
                    // (as if the shortcut were pressed), `reference menu
                    // <action>` (an action of the shown reference's menu)
                    // and `reference size small|medium|large` (in memory
                    // only).
                    "reference" => {
                        let (what, more) = rest.split_once(' ').unwrap_or((rest, ""));
                        match what {
                            "on" => {
                                self.settings.peek = true;
                                if !self.start_peek(ctx) {
                                    self.say("Tiddy Peek could not start", ctx.input(|i| i.time));
                                }
                            }
                            "off" => {
                                self.settings.peek = false;
                                self.stop_peek(ctx);
                            }
                            "add" => {
                                let (address, name) =
                                    more.split_once(' ').unwrap_or((more, ""));
                                let added = crate::peek::store::validate_address(address)
                                    .and_then(|address| {
                                        let name =
                                            crate::peek::store::tidy_name(name, &address);
                                        self.peek.references.add(
                                            &crate::peek::store::Scope::Global,
                                            &name,
                                            &address,
                                        )
                                    });
                                if added.is_ok() {
                                    let _ = crate::peek::store::save(
                                        &self.data_dir,
                                        &self.peek.references,
                                    );
                                    self.peek.send(crate::peek::service::Command::References(
                                        self.peek.references.clone(),
                                    ));
                                }
                            }
                            "select" => {
                                let index: usize = more.trim().parse().unwrap_or(0);
                                let after = self.peek.click(index, &self.data_dir);
                                self.peek_after(after, ctx.input(|i| i.time));
                            }
                            "key" => {
                                use crate::peek::keys::Action;
                                let action = match more.trim() {
                                    "pin" => Action::Pin,
                                    _ => Action::Open,
                                };
                                self.peek
                                    .send(crate::peek::service::Command::Shortcut(action));
                            }
                            "menu" => {
                                use peek_screen::{Entry, MenuAction};
                                let action = match more.trim() {
                                    "rename" => MenuAction::Rename,
                                    "left" => MenuAction::Left,
                                    "right" => MenuAction::Right,
                                    "default" => MenuAction::Default,
                                    "corner" => MenuAction::Corner,
                                    "size" => MenuAction::Size,
                                    "opacity" => MenuAction::Opacity,
                                    "remove" => MenuAction::Remove,
                                    _ => MenuAction::Done,
                                };
                                if let Some(id) = self.peek.current {
                                    self.peek.menu = Some(id);
                                    let at = self
                                        .peek
                                        .entries()
                                        .iter()
                                        .position(|entry| *entry == Entry::Menu(action));
                                    if let Some(at) = at {
                                        let after = self.peek.click(at, &self.data_dir);
                                        self.peek_after(after, ctx.input(|i| i.time));
                                    }
                                }
                            }
                            "size" => {
                                use crate::settings::PeekSize;
                                self.settings.peek_size = match more.trim() {
                                    "small" => PeekSize::Small,
                                    "large" => PeekSize::Large,
                                    _ => PeekSize::Medium,
                                };
                            }
                            _ => {}
                        }
                    }
                    "pad" => {
                        let nav = match rest {
                            "Left" => Some(Nav::Left),
                            "Right" => Some(Nav::Right),
                            "Up" => Some(Nav::Up),
                            "Down" => Some(Nav::Down),
                            "Accept" => Some(Nav::Accept),
                            "Back" => Some(Nav::Back),
                            "Menu" => Some(Nav::Menu),
                            "Hide" => Some(Nav::Hide),
                            "Move" => Some(Nav::Move),
                            "Cover" => Some(Nav::Cover),
                            "Search" => Some(Nav::Search),
                            "Setup" => Some(Nav::Setup),
                            "Next" => Some(Nav::Next),
                            "Prev" => Some(Nav::Prev),
                            "Admin" => Some(Nav::Admin),
                            "AlwaysAdmin" => Some(Nav::AlwaysAdmin),
                            "SongBack" => Some(Nav::SongBack),
                            "SongToggle" => Some(Nav::SongToggle),
                            "SongNext" => Some(Nav::SongNext),
                            _ => None,
                        };
                        // Kept apart from the controller's own steps: what
                        // the hook asks for is known to come from it.
                        self.control_navs.extend(nav);
                        ctx.request_repaint();
                    }
                    "snap" => {
                        let path = dir.join(rest);
                        let name = rest.to_owned();
                        let done = self.snapshots.0.clone();
                        let wake = ctx.clone();
                        let callback = egui::ScreenshotCallback::new(move |image| {
                            let bytes: Vec<u8> =
                                image.pixels().iter().flat_map(|c| c.to_array()).collect();
                            let saved = image::RgbaImage::from_raw(
                                image.width() as u32,
                                image.height() as u32,
                                bytes,
                            )
                            .is_some_and(|img| img.save(&path).is_ok());
                            let _ = done
                                .send(format!("{name} {}", if saved { "saved" } else { "FAILED" }));
                            wake.request_repaint();
                        });
                        ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(callback));
                    }
                    _ => {}
                }
            }
        }
        // What asked for this frame, and what is still moving in it.
        let woke: Vec<String> = ctx.repaint_causes().iter().map(ToString::to_string).collect();
        let c = &self.content;
        let state = format!(
            "look={:?}\nglass={:?}\nblur={}\ntaskbar_visible={}\nguards_showing={}\ndesktop={}\nframe={}\nphase={:?}\nprogress={progress:.2}\nfocused_window={}\nin_front={}\nhidden={}\nloaded={}\nsettled={}\nscreen={:?}\npower_menu={}\ntray={}\nfocused={}\nquery={}\nresults={}\ntoast={}\ncounts={} home games, {} home apps, {} games, {} hidden, {} apps\n",
            self.settings.look,
            self.settings.glass,
            self.backdrop.as_ref().is_some_and(backdrop::Backdrop::is_showing),
            taskbar::is_visible(),
            taskbar::guards_showing(),
            self.desktop_summary,
            self.frames,
            self.shell.phase(),
            ctx.input(|i| i.focused),
            self.win.as_ref().is_some_and(Win::is_in_front),
            self.win.as_ref().is_some_and(Win::is_hidden),
            self.loaded,
            !self.springs.moving() && self.images.idle() && self.loading.is_none(),
            self.browse.screen,
            self.browse.power_open(),
            crate::tray::is_shown(),
            self.focused_name(),
            self.query,
            self.results.len(),
            self.toast
                .as_ref()
                .map(|(text, _)| text.as_str())
                .unwrap_or(""),
            c.games.len(),
            c.apps.len(),
            c.all_games.len(),
            c.hidden_games.len(),
            c.all_apps.len(),
        );
        let state = format!(
            "{state}optimize={} | busy={} | {}\n",
            self.optimize.summary(&self.settings.baseline),
            self.optimize.busy,
            self.optimize.last_result,
        );
        let state = format!("{state}{}\n", self.updates_in_words());
        let state = format!("{state}hang={}\noffer={}\n", self.hang.in_words(), self.offer.in_words());
        let state = format!("{state}open_row={}\n", self.open_row_in_words());
        let state = format!("{state}panel={:?} | held={:?}\n", self.panel_area(), self.held_area);
        let state = format!("{state}display={:?}\n", crate::placement::display());
        let pinned: Vec<&str> = c.apps.iter().map(|app| app.name.as_str()).collect();
        let state = format!(
            "{state}song={}\nmoving_pin={} | dragging={}\nhome_apps={}\nadmin_waiting={} | admin_marked={}\n",
            self.song().map_or_else(String::new, |song| {
                format!("{} | {}", song.title, if song.playing { "playing" } else { "paused" })
            }),
            self.moving_pin,
            self.pin_drag.is_some(),
            pinned.join(", "),
            self.admin_confirm.is_armed(),
            self.admin_marks.len(),
        );
        let window = self.win.as_ref();
        let state = format!(
            "{state}window_rect={:?}\nregion={:?}\ncut={:?} hole={:?}\ntopmost={}\nvisible={}\n",
            window.and_then(Win::screen_rect),
            window.and_then(Win::region_box),
            self.shape,
            self.hole,
            window.is_some_and(Win::is_topmost),
            window.is_some_and(Win::is_visible),
        );
        let state = format!(
            "{state}sending={:?}\npointer_events={}\nsprings_moving={}\nwoke={}\n{}{}",
            self.sending_sign(),
            self.pointer_events,
            self.springs.moving(),
            woke.join(" | "),
            self.peek.report(),
            self.music_tab.report()
        );
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(dir.join("state.txt"), state);
        if !self.launch.control_quiet {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }
}

/// Test hook: wakes the interface whenever a file appears in or leaves the
/// control folder, so a quiet hook reads `cmd.txt` only when one was
/// written. The thread waits on Windows' change notification and does
/// nothing else.
fn watch_control_folder(dir: &std::path::Path, ctx: egui::Context) {
    use windows::Win32::Storage::FileSystem::{
        FILE_NOTIFY_CHANGE_FILE_NAME, FindFirstChangeNotificationW, FindNextChangeNotification,
    };
    use windows::Win32::System::Threading::{INFINITE, WaitForSingleObject};
    let _ = std::fs::create_dir_all(dir);
    let wide: Vec<u16> = dir
        .as_os_str()
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    crate::quiet::spawn("tiddy-control", move || {
        // SAFETY: the path is null-terminated and outlives the call; the
        // handle is only waited on and renewed by this thread.
        unsafe {
            let Ok(change) = FindFirstChangeNotificationW(
                windows::core::PCWSTR(wide.as_ptr()),
                false,
                FILE_NOTIFY_CHANGE_FILE_NAME,
            ) else {
                return;
            };
            loop {
                if WaitForSingleObject(change, INFINITE).0 != 0 {
                    return;
                }
                ctx.request_repaint();
                if FindNextChangeNotification(change).is_err() {
                    return;
                }
            }
        }
    });
}

impl eframe::App for PillApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        // Everything outside the pill and panel is see-through.
        [0.0, 0.0, 0.0, 0.0]
    }

    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        if self.launch.control.is_some() {
            let of_pointer = |event: &&egui::Event| {
                matches!(event, egui::Event::PointerMoved(_) | egui::Event::MouseMoved(_))
            };
            self.pointer_events += raw_input.events.iter().filter(of_pointer).count() as u64;
        }
        if self.pointer_ignored {
            raw_input.events.retain(|event| {
                !matches!(
                    event,
                    egui::Event::PointerMoved(_)
                        | egui::Event::MouseMoved(_)
                        | egui::Event::PointerButton { .. }
                        | egui::Event::MouseWheel { .. }
                )
            });
            // Told once: egui draws another frame after every frame that got
            // an event, so telling it each time would draw for ever.
            if std::mem::take(&mut self.pointer_leaves) {
                raw_input.events.push(egui::Event::PointerGone);
            }
        }
        // A key from the test hook holds its modifiers down for one frame.
        if std::mem::take(&mut self.control_modifiers) {
            let none = egui::Modifiers::NONE;
            raw_input.events.push(egui::Event::ModifiersChanged(none));
        }
        let held = self.control_events.iter().find_map(|event| match event {
            egui::Event::Key { modifiers, .. } if !modifiers.is_none() => Some(*modifiers),
            _ => None,
        });
        if let Some(modifiers) = held {
            let pressed = egui::Event::ModifiersChanged(modifiers);
            raw_input.events.push(pressed);
            self.control_modifiers = true;
        }
        // The keys of this frame cannot be told apart once they are mixed,
        // so all of them count as the hook's.
        self.hook_frame = !self.control_events.is_empty();
        raw_input.events.append(&mut self.control_events);
    }

    fn on_exit(&mut self) {
        crate::profiles::keeper::on_exit();
        crate::peek::on_exit();
        crate::spotifast_window::on_exit();
        fullscreen::on_exit();
        crate::tray::remove();
        taskbar::restore_on_exit();
        crate::diagnostics::note(crate::diagnostics::Kind::Life, || "Tiddy ended".to_owned());
        if self.settings.diagnostic_log {
            crate::diagnostics::save();
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let began = self.bench.is_some().then(std::time::Instant::now);
        let ctx = ui.ctx().clone();
        self.frames += 1;
        crate::quiet::count(crate::quiet::Source::Frame);
        let now = ctx.input(|i| i.time);
        self.time = now;
        let dt = ctx.input(|i| i.stable_dt).min(0.05);
        let window = ui.max_rect();

        if self.frames == 2 {
            // The pill is on screen; read the library so the first opening
            // has something to show. Under a full-screen game that waits
            // until the game leaves the front or the panel opens, whichever
            // comes first, so start-up does not compete with the game.
            if fullscreen::full_screen_in_front() {
                self.load_when_game_leaves = true;
            } else {
                self.load(&ctx, true);
            }
        }
        if self.load_when_game_leaves && !fullscreen::full_screen_in_front() {
            self.load(&ctx, true);
        }
        if self.frames == 4 && self.launch.welcome {
            // Just set up on this PC: show the panel once and say so.
            self.open(&ctx);
            self.toast = Some((crate::setup::WELCOME.to_owned(), now + 15.0));
        }
        if self.frames == 4
            && self.launch.updated
            && !self.win.as_ref().is_some_and(|win| fullscreen::check_now(win.raw()))
        {
            // The owner had the panel open for this, so it is open again,
            // unless a game would lose the keyboard to it.
            self.open_with(&ctx, self.launch.control.is_none());
            let text = format!("This is now Tiddy {}", crate::update::Version::running());
            self.toast = Some((text, now + 10.0));
        }
        if self.frames < 5 {
            ctx.request_repaint();
        }
        self.finish_loading();
        if std::mem::take(&mut self.reload) {
            self.start_loading(&ctx);
        }
        self.look_for_artwork(&ctx);
        self.finish_cover_change(&ctx, now);
        self.finish_picking(&ctx, now);
        if let Some(answer) = self
            .autostart_check
            .as_ref()
            .and_then(|check| check.try_recv().ok())
        {
            self.starts_at_sign_in = answer;
            self.autostart_check = None;
        }
        if let Some(result) = self
            .desktop_job
            .as_ref()
            .and_then(|job| job.try_recv().ok())
        {
            self.desktop_job = None;
            match result {
                Ok(text) => {
                    self.say(text, now);
                    if self.desktop_focus == DesktopAction::PutBack {
                        self.desktop_focus = DesktopAction::Tidy;
                    }
                    self.refresh_desktop_summary();
                }
                Err(error) => self.complain(error, now),
            }
        }
        self.take_update_news(now);
        self.take_optimize_news(now);
        self.take_command_news(now);
        self.take_setup_news(now);
        if let Some(message) = self.peek.take_message() {
            self.say(message, now);
        }
        if self.peek.take_open_request() {
            self.open_on_peek(&ctx);
        }
        self.follow_pointer();
        if let Some(win) = &self.win {
            // Before anything is taken in, so that no request falls between.
            win.answered();
        }
        self.take_tray_commands(&ctx, now);
        self.handle_input(&ctx, window, now);
        self.follow_sound(&ctx, now);
        while let Ok(asked) = self.tasks_asked.try_recv() {
            hotkeys::answered();
            self.open_on_tasks(&ctx, match asked {
                hotkeys::Asked::Tasks => None,
                hotkeys::Asked::Recovery(front) => Some(front),
            });
        }
        self.follow_tasks(&ctx, now);
        self.follow_hang(&ctx, window, now);
        self.follow_offer(&ctx, window, now);
        self.follow_others(&ctx, now);
        self.follow_song(&ctx, now);
        self.follow_admin(now);
        self.place_window(&ctx);

        self.springs.set_response(self.settings.animation.response());
        self.springs.begin_frame();
        let progress = self
            .springs
            .value(widgets::key("pill-open", 0), self.shell.target(), dt);
        let opening = self.springs.moving();
        let was = self.shell.phase();
        self.shell.tick(!opening);
        if was == Phase::Closing && self.shell.phase() == Phase::Closed {
            // The panel has shrunk away; make the window the pill again.
            self.place_window(&ctx);
            self.forget_at = Some(now + FORGET_AFTER);
            ctx.request_repaint_after(Duration::from_secs_f64(FORGET_AFTER));
        }
        if self.shell.phase() == Phase::Closed
            && self.forget_at.is_some_and(|at| now >= at)
        {
            // Closed for a while: let go of the covers and the icons, so
            // they hold no graphics memory during a game.
            self.forget_at = None;
            self.images.forget();
        }

        // The sliver grows into the pill under the pointer, and whenever
        // the panel is opening or open.
        let peek_target = if self.hovering || self.shell.window_open() || self.notice_is_up() {
            1.0
        } else {
            0.0
        };
        let peek = self
            .springs
            .value(widgets::key("pill-peek", 0), peek_target, dt)
            .clamp(0.0, 1.0);

        // It grows further for a notice, and is a small window
        // again once that has shrunk away.
        let told = if self.hang_shows() || self.offer_shows() { 1.0 } else { 0.0 };
        let grown = self.springs.value(widgets::key("pill-notice", 0), told, dt).clamp(0.0, 1.0);
        if std::mem::replace(&mut self.hang.grown, grown) > 0.0 && grown == 0.0 {
            self.place_window(&ctx);
            ctx.request_repaint();
        }

        let clock = Now::read();
        self.draw(ui, window, peek, progress, dt, clock, now);

        if self.springs.moving() || self.shell.phase() == Phase::Opening {
            ctx.request_repaint();
        } else if clock_showing(peek, progress) {
            // Wake once a minute for the clock while it can be seen.
            ctx.request_repaint_after(Duration::from_secs(u64::from(60 - clock.second.min(59))));
        }
        // At rest the sliver shows no clock, so nothing is scheduled: the
        // pill draws again only when something it shows changes.
        if let Some(began) = began {
            self.step_bench(&ctx, began, frame.info().cpu_usage);
        }
        self.run_control(&ctx, progress);
        if std::mem::take(&mut self.lose_graphics)
            && let Some(state) = frame.wgpu_render_state()
        {
            state.device.destroy();
            ctx.request_repaint();
        }
    }
}

/// The tile under tile `from` in a grid of `count` tiles, or the last tile if
/// the next row is shorter. `None` in the last row.
fn row_below(from: usize, columns: usize, count: usize) -> Option<usize> {
    let last = count.checked_sub(1)?;
    (from / columns < last / columns).then(|| (from + columns).min(last))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::theme::Look;

    #[test]
    fn down_always_reaches_a_shorter_last_row() {
        // Ten in a row, two under them.
        assert_eq!(row_below(1, 10, 12), Some(11));
        assert_eq!(row_below(5, 10, 12), Some(11));
        assert_eq!(row_below(10, 10, 12), None);
        assert_eq!(row_below(11, 10, 12), None);
        assert_eq!(row_below(3, 10, 30), Some(13));
        assert_eq!(row_below(0, 10, 0), None);
        for count in 0..60 {
            for from in 0..count {
                let below = row_below(from, 10, count);
                assert_eq!(below.is_none(), from / 10 == (count - 1) / 10);
                assert!(below.is_none_or(|to| to < count && to / 10 == from / 10 + 1));
            }
        }
    }

    #[test]
    fn the_about_line_tells_the_blurs_state_only_in_a_glass_look() {
        let version = concat!("Tiddy ", env!("CARGO_PKG_VERSION"));
        assert_eq!(about_line(Look::Dark, BlurState::Unavailable), version);
        assert_eq!(about_line(Look::Amoled, BlurState::On), version);
        assert_eq!(about_line(Look::Liquid, BlurState::On), format!("{version} · live blur on"));
        assert!(about_line(Look::Liquid, BlurState::FullScreen).ends_with("a full-screen program is in front"));
        assert!(about_line(Look::Liquid, BlurState::Unavailable).ends_with("live blur unavailable on this PC"));
    }

    #[test]
    fn the_clock_wakes_the_pill_only_while_it_can_be_seen() {
        // The resting sliver has no clock.
        assert!(!clock_showing(0.0, 0.0));
        assert!(!clock_showing(0.4, 0.0));
        // Grown under the pointer, or the panel open: the clock shows.
        assert!(clock_showing(1.0, 0.0));
        assert!(clock_showing(0.0, 1.0));
        assert!(clock_showing(0.0, 0.6));
    }

    #[test]
    fn a_click_on_the_tray_icon_opens_or_closes_the_panel() {
        assert_eq!(tray_click(false, None), Some(true));
        assert_eq!(tray_click(true, None), Some(false));
        // The same click took the keyboard to the taskbar and closed the
        // panel a moment ago: it stays closed.
        assert_eq!(tray_click(false, Some(0.1)), None);
        // A later click opens it again.
        assert_eq!(tray_click(false, Some(5.0)), Some(true));
    }

    #[test]
    fn a_paste_keeps_one_tidy_line() {
        assert_eq!(clean_paste("  https://x.com/a  ", 2048), "https://x.com/a");
        assert_eq!(
            clean_paste("https://x.com/a\r\nsecond line", 2048),
            "https://x.com/a"
        );
        assert_eq!(
            clean_paste("\r\n  \nhttps://x.com/a\n", 2048),
            "https://x.com/a"
        );
        assert_eq!(
            clean_paste("https://x.com/a\u{2028}more", 2048),
            "https://x.com/a"
        );
        assert_eq!(
            clean_paste("https://x\t.com/\u{7}a\u{1b}", 2048),
            "https://x.com/a"
        );
        assert_eq!(clean_paste(" \r\n\t\u{0} ", 2048), "");
        assert_eq!(clean_paste("", 2048), "");
    }

    #[test]
    fn a_paste_is_cut_to_the_fields_length() {
        let long = format!("https://x.com/{}", "a".repeat(5000));
        assert_eq!(clean_paste(&long, 2048).chars().count(), 2048);
        assert_eq!(clean_paste("Wiki page", 4), "Wiki");
        // A cut that ends on a space leaves no space at the end.
        assert_eq!(clean_paste("Wiki page", 5), "Wiki");
        assert_eq!(clean_paste("\u{e9}t\u{e9} carte", 3), "\u{e9}t\u{e9}");
    }

    #[test]
    fn a_rejected_paste_gets_the_same_message_as_a_typed_address() {
        use crate::peek::store::validate_address;
        let pasted = clean_paste("  javascript:alert(1)\n", 2048);
        assert_eq!(
            validate_address(&pasted),
            validate_address("javascript:alert(1)")
        );
        assert!(validate_address(&pasted).is_err());
        let good = clean_paste("\thttps://example.com/page\r\n", 2048);
        assert_eq!(
            validate_address(&good).as_deref(),
            Ok("https://example.com/page")
        );
    }

    #[test]
    fn ctrl_v_and_shift_insert_paste_and_nothing_else_does() {
        use egui::Modifiers;
        assert!(is_paste_chord(Key::V, Modifiers::CTRL));
        assert!(is_paste_chord(Key::Insert, Modifiers::SHIFT));
        assert!(!is_paste_chord(Key::V, Modifiers::NONE));
        assert!(!is_paste_chord(Key::V, Modifiers::SHIFT));
        assert!(!is_paste_chord(Key::V, Modifiers::CTRL | Modifiers::SHIFT));
        // Ctrl+Alt is AltGr on many layouts, which types characters.
        assert!(!is_paste_chord(Key::V, Modifiers::CTRL | Modifiers::ALT));
        assert!(!is_paste_chord(Key::Insert, Modifiers::NONE));
        assert!(!is_paste_chord(Key::Insert, Modifiers::CTRL));
        assert!(!is_paste_chord(Key::C, Modifiers::CTRL));
    }

    #[test]
    fn a_test_copys_tray_icon_says_it_is_one() {
        assert_eq!(tray_tip(false), "Tiddy");
        assert_ne!(tray_tip(true), tray_tip(false));
    }

    #[test]
    fn the_glass_strength_goes_round_its_three_choices() {
        let strengths = crate::ui::theme::GlassStrength::ALL;
        assert_eq!(next_choice(&strengths, strengths[2]), strengths[0]);
    }
}
