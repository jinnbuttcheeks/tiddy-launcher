//! Peek's own thread, which exists only while Peek is on.
//!
//! It registers Peek's shortcuts, owns the view-only panel, the gold frame
//! and the notice, and is the only code that moves the reference window.
//! It waits in its message loop with no timer: it wakes for a shortcut, for
//! a request from the interface thread, or when Windows asks one of its
//! windows to paint.
//!
//! Every change of which window is in front happens while a shortcut press
//! or an action of the owner's in Tiddy's panel is being handled, which is
//! when Windows allows it. Nothing is ever retried from a timer.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui;
use serde::{Deserialize, Serialize};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, HWND_NOTOPMOST, HWND_TOPMOST, MSG, PM_NOREMOVE, PeekMessageW,
    PostMessageW, PostThreadMessageW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    SWP_SHOWWINDOW, SetWindowPos, TranslateMessage, WM_APP, WM_CLOSE, WM_HOTKEY,
};

use super::brave::{self, Display, Found};
use super::games::{self, GameMatch};
use super::journal;
use super::keys::{self, Action, Problem};
use super::overlay::{self, Frame, ViewPanel};
use super::store::{Corner, Placement, References};
use super::window::{self, Rect};

/// The message that tells the thread a request is waiting.
const WAKE: u32 = WM_APP + 0x50;
/// How long a launch may take before Peek gives up looking for its window.
const LAUNCH_WAIT: Duration = Duration::from_secs(15);
/// How often the desktop is looked at while waiting for a launch's window.
const LAUNCH_LOOK: Duration = Duration::from_millis(100);
/// The file that remembers which reference window Tiddy opened, so a
/// restarted Tiddy can use it again.
const SESSION_FILE: &str = "peek-window.json";
/// Quick Peek's size, in points, title strip included.
const QUICK_POINTS: (f32, f32) = (640.0, 460.0);
/// How far below the top of the display Quick Peek hangs, in points: just
/// under the island.
const QUICK_DROP: f32 = 52.0;
/// The space between a pinned panel and the display's edges, in points.
const MARGIN: f32 = 24.0;

/// What the reference is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    Hidden,
    /// Hanging under the island, view only.
    Quick,
    /// Pinned over the game at its corner, view only.
    Pinned,
    /// The real window in front, with the keyboard, in a gold frame.
    Interacting,
}

impl Mode {
    pub fn title(self) -> &'static str {
        match self {
            Mode::Hidden => "Hidden",
            Mode::Quick => "Quick Peek",
            Mode::Pinned => "Pinned, view only",
            Mode::Interacting => "Interacting",
        }
    }
}

/// What the interface thread can read about Peek.
#[derive(Debug, Clone, Default)]
pub struct Status {
    pub mode: Mode,
    /// The reference window, or 0 while there is none.
    pub window: isize,
    /// The reference it shows.
    pub reference: Option<u64>,
    /// The page's title, as last read.
    pub title: String,
    /// Each shortcut's chord and what stops it working, if anything.
    pub keys: Vec<(Action, String, Option<Problem>)>,
    /// The latest thing the owner should be told, with a number that goes
    /// up each time so the same message is shown once.
    pub message: Option<(u64, String)>,
    /// True while a launch is under way.
    pub busy: bool,
    /// How the last hand-back of the keyboard went: whether the window that
    /// had it got it back, and after how many milliseconds away.
    pub last_return: Option<(bool, u128)>,
}

/// A request from the interface thread.
#[derive(Debug, Clone)]
pub enum Command {
    /// Registers the shortcuts as given, replacing any registered before.
    /// `tiddy` names Tiddy's own hotkeys, so a clash with them is reported
    /// instead of tried.
    Keys {
        chords: Vec<(Action, String)>,
        tiddy: Vec<(&'static str, String)>,
    },
    /// The references as they are now.
    References(References),
    /// The Library's games, to tell which one is in front.
    Games(Vec<GameMatch>),
    /// Opens reference `id` (starting Brave or its window if needed) and
    /// shows it as Quick Peek. `return_to` gets the keyboard back after.
    Open { id: u64, return_to: isize },
    /// Shows `mode` (Quick or Pinned) for reference `id`, or the default
    /// for the game `game`; or hides it if that mode is already showing.
    Toggle {
        mode: Mode,
        id: Option<u64>,
        game: Option<String>,
        return_to: isize,
    },
    /// Brings reference `id` (or the open one, or the default for the game
    /// in front) in front to interact with it, or puts it back.
    Interact { id: Option<u64>, return_to: isize },
    /// As if one of Peek's shortcuts had been pressed, for the control test
    /// hook.
    Shortcut(Action),
    /// Raises the parked reference window above the owner's other windows
    /// on its display, without taking the keyboard, so it keeps drawing
    /// for a live picture.
    Raise,
    /// A reference's panel placement changed; a pinned panel showing it
    /// moves.
    Placement { id: u64, placement: Placement },
    /// A reference was removed: if its window is open, it is put back and
    /// closed.
    Removed { id: u64 },
    /// Starts Brave on its own, for the owner to sign in or set it up.
    StartBrave,
    /// Puts everything back and ends the thread.
    Stop,
}

/// Peek's thread, from the interface thread's side.
pub struct Service {
    thread: u32,
    sender: Sender<Command>,
    status: Arc<Mutex<Status>>,
    joined: Option<std::thread::JoinHandle<()>>,
}

impl Service {
    /// Starts the thread. `own` is Tiddy's window; `ctx` is woken whenever
    /// the status changes.
    pub fn start(ctx: egui::Context, own: isize, data_dir: PathBuf) -> Option<Service> {
        let (sender, receiver) = channel();
        let status = Arc::new(Mutex::new(Status::default()));
        let shared = Arc::clone(&status);
        let (ready, thread_id) = channel();
        let joined = std::thread::Builder::new()
            .name("tiddy-peek".to_owned())
            .spawn(move || run(receiver, shared, ctx, own, data_dir, ready))
            .ok()?;
        let thread = thread_id.recv_timeout(Duration::from_secs(5)).ok()?;
        Some(Service {
            thread,
            sender,
            status,
            joined: Some(joined),
        })
    }

    /// Hands a request to the thread and wakes it.
    pub fn send(&self, command: Command) {
        if self.sender.send(command).is_ok() {
            // SAFETY: posting to a thread that made its queue before
            // reporting its id.
            unsafe {
                let _ = PostThreadMessageW(
                    self.thread,
                    WAKE,
                    windows::Win32::Foundation::WPARAM(0),
                    windows::Win32::Foundation::LPARAM(0),
                );
            }
        }
    }

    /// The status as it is now.
    pub fn status(&self) -> Status {
        self.status
            .lock()
            .map(|status| status.clone())
            .unwrap_or_default()
    }

    /// Puts everything back and waits for the thread to end.
    pub fn stop(mut self) {
        self.send(Command::Stop);
        if let Some(joined) = self.joined.take() {
            let _ = joined.join();
        }
    }
}

/// Which reference window Tiddy opened, kept on disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Session {
    window: isize,
    process: u32,
    reference: u64,
    address: String,
}

/// The reference window Tiddy opened.
#[derive(Debug, Clone)]
struct Opened {
    window: isize,
    process: u32,
    reference: u64,
    address: String,
    /// Where it is parked while not in front.
    parked: Option<Rect>,
}

/// An interaction under way.
struct Interaction {
    /// The window to hand the keyboard back to.
    return_to: isize,
    /// What was showing before, shown again afterwards.
    was: Mode,
    _frame: Option<Frame>,
}

struct State {
    status: Arc<Mutex<Status>>,
    ctx: egui::Context,
    own: isize,
    data_dir: PathBuf,
    references: References,
    games: Vec<GameMatch>,
    registered: Vec<Action>,
    chords: Vec<(Action, String)>,
    opened: Option<Opened>,
    panel: Option<ViewPanel>,
    mode: Mode,
    /// The reference the panel was last shown for.
    shown: Option<u64>,
    interaction: Option<Interaction>,
    serial: u64,
}

fn run(
    receiver: Receiver<Command>,
    status: Arc<Mutex<Status>>,
    ctx: egui::Context,
    own: isize,
    data_dir: PathBuf,
    ready: Sender<u32>,
) {
    let mut message = MSG::default();
    // SAFETY: makes this thread's message queue before its id is handed
    // out, so nothing posted to it is lost.
    unsafe {
        let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
        let _ = ready.send(GetCurrentThreadId());
    }
    let mut state = State {
        status,
        ctx,
        own,
        data_dir,
        references: References::default(),
        games: Vec::new(),
        registered: Vec::new(),
        chords: Vec::new(),
        opened: None,
        panel: None,
        mode: Mode::Hidden,
        shown: None,
        interaction: None,
        serial: 0,
    };
    state.adopt();
    state.publish();
    // SAFETY: `message` is a valid MSG for the whole loop.
    while unsafe { GetMessageW(&mut message, None, 0, 0) }.as_bool() {
        if message.hwnd.is_invalid() && message.message == WM_HOTKEY {
            if let Some(action) = Action::from_id(message.wParam.0 as i32) {
                state.shortcut(action);
            }
            continue;
        }
        if message.hwnd.is_invalid() && message.message == WAKE {
            let mut stop = false;
            for command in receiver.try_iter() {
                if matches!(command, Command::Stop) {
                    stop = true;
                    break;
                }
                state.command(command);
            }
            if stop {
                state.shut_down();
                break;
            }
            continue;
        }
        // SAFETY: the overlay windows' own messages, dispatched normally.
        unsafe {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

impl State {
    // ----- status ----------------------------------------------------------

    fn publish(&self) {
        if let Ok(mut status) = self.status.lock() {
            status.mode = self.mode;
            status.window = self.opened.as_ref().map_or(0, |opened| opened.window);
            status.reference = self.opened.as_ref().map(|opened| opened.reference);
            status.title = self
                .opened
                .as_ref()
                .map(|opened| window::title(opened.window))
                .unwrap_or_default();
        }
        self.ctx.request_repaint();
    }

    fn tell(&mut self, text: impl Into<String>) {
        self.serial += 1;
        if let Ok(mut status) = self.status.lock() {
            status.message = Some((self.serial, text.into()));
        }
        self.ctx.request_repaint();
    }

    fn set_busy(&self, busy: bool) {
        if let Ok(mut status) = self.status.lock() {
            status.busy = busy;
        }
        self.ctx.request_repaint();
    }

    // ----- requests ----------------------------------------------------------

    fn command(&mut self, command: Command) {
        match command {
            Command::Keys { chords, tiddy } => self.register(chords, &tiddy),
            Command::References(references) => self.references = references,
            Command::Games(games) => self.games = games,
            Command::Open { id, return_to } => {
                self.finish_interaction(false);
                if self.ensure_open(id, return_to) {
                    self.show(Mode::Quick, id, return_to);
                }
            }
            Command::Toggle {
                mode,
                id,
                game,
                return_to,
            } => self.toggle(mode, id, game.as_deref(), return_to),
            Command::Interact { id, return_to } => {
                if self.interaction.is_none()
                    && let Some(id) = id
                    && !self.ensure_open(id, return_to)
                {
                    return self.publish();
                }
                self.interact(return_to);
            }
            Command::Shortcut(action) => self.shortcut(action),
            Command::Raise => self.raise_parked(),
            Command::Placement { id, placement } => {
                self.references.set_placement(id, placement);
                if self.mode == Mode::Pinned && self.shown == Some(id) {
                    let return_to = window::foreground();
                    self.show(Mode::Pinned, id, return_to);
                }
            }
            Command::Removed { id } => {
                if self
                    .opened
                    .as_ref()
                    .is_some_and(|opened| opened.reference == id)
                {
                    self.finish_interaction(false);
                    self.hide();
                    self.close_opened();
                }
            }
            Command::StartBrave => match brave::program() {
                Some(program) => {
                    if let Err(error) = brave::start(&program, None) {
                        self.tell(error);
                    }
                }
                None => self.tell("Brave is not installed"),
            },
            Command::Stop => {}
        }
        self.publish();
    }

    /// A Peek shortcut was pressed. The window in front at this moment is
    /// the one the keyboard goes back to.
    fn shortcut(&mut self, action: Action) {
        let front = window::foreground();
        let game = self.game_of(front);
        if self.interaction.is_some() {
            // Any Peek shortcut while interacting puts the reference back.
            self.finish_interaction(true);
            self.publish();
            return;
        }
        match action {
            Action::Quick => self.toggle(Mode::Quick, None, game.as_deref(), front),
            Action::Pin => self.toggle(Mode::Pinned, None, game.as_deref(), front),
            Action::Interact => self.interact(front),
        }
        self.publish();
    }

    /// The Library game whose program owns `front`, if any.
    fn game_of(&self, front: isize) -> Option<String> {
        let program = window::program_of(window::process_id(front));
        games::game_for(&self.games, &program).map(|game| game.id.clone())
    }

    fn toggle(&mut self, mode: Mode, id: Option<u64>, game: Option<&str>, return_to: isize) {
        if self.interaction.is_some() {
            self.finish_interaction(true);
        }
        if self.mode == mode && id.is_none_or(|id| self.shown == Some(id)) {
            self.hide();
            return;
        }
        // The open reference, unless another was asked for; then the
        // default for the game in front.
        let chosen = id
            .or_else(|| self.opened.as_ref().map(|opened| opened.reference))
            .filter(|id| self.references.find(*id).is_some())
            .or_else(|| self.references.default_for(game).map(|entry| entry.id));
        let Some(chosen) = chosen else {
            self.tell("Add a reference on Tiddy's Peek screen first");
            return;
        };
        if self.ensure_open(chosen, return_to) {
            self.show(mode, chosen, return_to);
        }
    }

    // ----- the shortcuts -----------------------------------------------------

    fn register(&mut self, chords: Vec<(Action, String)>, tiddy: &[(&'static str, String)]) {
        for action in self.registered.drain(..) {
            // SAFETY: unregistering this thread's own hotkey.
            unsafe {
                let _ = UnregisterHotKey(None, action.id());
            }
        }
        let wanted: Vec<(Action, &str)> = chords
            .iter()
            .map(|(action, chord)| (*action, chord.as_str()))
            .collect();
        let tiddy_keys: Vec<(&'static str, &str)> = tiddy
            .iter()
            .map(|(name, chord)| (*name, chord.as_str()))
            .collect();
        let mut problems = keys::conflicts(&wanted, &tiddy_keys);
        for (action, chord) in &chords {
            if chord.trim().is_empty() || problems.iter().any(|(other, _)| other == action) {
                continue;
            }
            let Some((modifiers, key)) = crate::hotkeys::parse(chord) else {
                continue;
            };
            // SAFETY: registering against this thread's queue.
            let done = unsafe {
                RegisterHotKey(
                    None,
                    action.id(),
                    HOT_KEY_MODIFIERS(modifiers) | MOD_NOREPEAT,
                    key,
                )
            };
            match done {
                Ok(()) => self.registered.push(*action),
                Err(_) => problems.push((*action, Problem::Taken)),
            }
        }
        self.chords = chords.clone();
        if let Ok(mut status) = self.status.lock() {
            status.keys = chords
                .into_iter()
                .map(|(action, chord)| {
                    let problem = problems
                        .iter()
                        .find(|(other, _)| *other == action)
                        .map(|(_, problem)| problem.clone());
                    (action, chord, problem)
                })
                .collect();
        }
    }

    fn chord_of(&self, action: Action) -> String {
        self.chords
            .iter()
            .find(|(other, chord)| *other == action && !chord.trim().is_empty())
            .and_then(|(_, chord)| crate::hotkeys::canonical(chord))
            .unwrap_or_default()
    }

    // ----- the reference window ----------------------------------------------

    /// Takes over the reference window a previous run of Tiddy opened, if
    /// it is still that window.
    fn adopt(&mut self) {
        let path = self.data_dir.join(SESSION_FILE);
        let Some(session) = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<Session>(&text).ok())
        else {
            return;
        };
        if brave::is_same(session.window, session.process) {
            self.opened = Some(Opened {
                window: session.window,
                process: session.process,
                reference: session.reference,
                address: session.address,
                parked: None,
            });
        } else {
            let _ = std::fs::remove_file(path);
        }
    }

    fn save_session(&self) {
        let path = self.data_dir.join(SESSION_FILE);
        match &self.opened {
            Some(opened) => {
                let session = Session {
                    window: opened.window,
                    process: opened.process,
                    reference: opened.reference,
                    address: opened.address.clone(),
                };
                if let Ok(text) = serde_json::to_string_pretty(&session) {
                    let _ = std::fs::create_dir_all(&self.data_dir);
                    let _ = std::fs::write(path, text);
                }
            }
            None => {
                let _ = std::fs::remove_file(path);
            }
        }
    }

    /// Forgets a reference window that has closed.
    fn check_opened(&mut self) {
        if let Some(opened) = &self.opened
            && !brave::is_same(opened.window, opened.process)
        {
            journal::forget(&self.data_dir, opened.window);
            self.opened = None;
            self.panel = None;
            self.mode = Mode::Hidden;
            self.save_session();
        }
    }

    /// Puts the reference window back as it was before Peek touched it and
    /// closes it with an ordinary close request. Only ever the window Tiddy
    /// opened.
    fn close_opened(&mut self) {
        self.check_opened();
        if let Some(opened) = self.opened.take() {
            journal::restore(&self.data_dir, opened.window);
            // SAFETY: an ordinary close request to the window Tiddy opened,
            // checked to be the same window just above.
            unsafe {
                let _ = PostMessageW(
                    Some(window::handle(opened.window)),
                    WM_CLOSE,
                    windows::Win32::Foundation::WPARAM(0),
                    windows::Win32::Foundation::LPARAM(0),
                );
            }
            self.save_session();
        }
    }

    /// Makes sure the window for reference `id` is open and parked,
    /// opening it if needed. Returns whether it is.
    fn ensure_open(&mut self, id: u64, return_to: isize) -> bool {
        self.check_opened();
        let Some((_, entry)) = self.references.find(id) else {
            self.tell("That reference no longer exists");
            return false;
        };
        let address = entry.address.clone();
        if let Some(opened) = &self.opened {
            if opened.reference == id && opened.address == address {
                if opened.parked.is_none() {
                    return self.park();
                }
                return true;
            }
            self.hide();
            self.close_opened();
        }
        let Some(program) = brave::program() else {
            self.tell("Brave is not installed");
            return false;
        };
        self.set_busy(true);
        let before = brave::windows_now();
        let started = Instant::now();
        if let Err(error) = brave::start(&program, Some(&address)) {
            self.set_busy(false);
            self.tell(error);
            return false;
        }
        let mut found = Found::None;
        while started.elapsed() < LAUNCH_WAIT {
            found = brave::pick_new(&before, &brave::candidates());
            if found != Found::None {
                break;
            }
            std::thread::sleep(LAUNCH_LOOK);
        }
        self.set_busy(false);
        let made = match found {
            Found::One(made) => made,
            Found::None => {
                self.hand_back(return_to, started);
                self.tell("Brave did not open the reference in time");
                return false;
            }
            Found::Several => {
                self.hand_back(return_to, started);
                self.tell("Several Brave windows opened at once, so Peek left them all alone");
                return false;
            }
        };
        self.opened = Some(Opened {
            window: made,
            process: window::process_id(made),
            reference: id,
            address,
            parked: None,
        });
        self.save_session();
        // Opening an app window takes the keyboard from the game: it goes
        // back at once.
        let parked = self.park();
        self.hand_back(return_to, started);
        parked
    }

    /// Hands the keyboard back to `to` after Peek's own step took it, and
    /// says so if Windows did not allow it.
    fn hand_back(&mut self, to: isize, since: Instant) {
        if to == 0 || !window::exists(to) || to == self.own {
            return;
        }
        let back = window::foreground() == to || window::bring_forward(to);
        if let Ok(mut status) = self.status.lock() {
            status.last_return = Some((back, since.elapsed().as_millis()));
        }
        if !back {
            self.notice("Click the game to return to it");
        }
    }

    fn notice(&mut self, text: &str) {
        let display = self.display_for(window::foreground());
        overlay::notice(display.rect, text, display.scale);
        self.tell(text);
    }

    /// Moves the reference window to its parking place, after recording how
    /// it was. Returns false, touching nothing, if the record could not be
    /// written.
    fn park(&mut self) -> bool {
        let Some(opened) = &self.opened else {
            return false;
        };
        let target = opened.window;
        let Some(place) = brave::park_rect(&brave::displays()) else {
            return false;
        };
        if let Err(error) = journal::remember(&self.data_dir, target) {
            self.tell(format!(
                "Peek could not keep its record, so the window was left alone: {error}"
            ));
            return false;
        }
        place_window(target, place, true);
        if let Some(opened) = &mut self.opened {
            opened.parked = Some(place);
        }
        true
    }

    /// Chromium stops drawing a window it finds covered, and the owner's
    /// other windows can cover the parked one, so it is raised again
    /// whenever a live picture of it is about to be shown.
    fn raise_parked(&mut self) {
        self.check_opened();
        if self.interaction.is_some() {
            return;
        }
        match self
            .opened
            .as_ref()
            .map(|opened| (opened.window, opened.parked))
        {
            Some((window, Some(parked))) => place_window(window, parked, true),
            // A window taken over from an earlier run is parked first.
            Some((_, None)) => {
                self.park();
            }
            None => {}
        }
    }

    // ----- the panel -----------------------------------------------------------

    /// The display a window is on, or the primary one.
    fn display_for(&self, front: isize) -> Display {
        let displays = brave::displays();
        let centre = window::rect(front)
            .map(|rect| ((rect.left + rect.right) / 2, (rect.top + rect.bottom) / 2));
        centre
            .and_then(|(x, y)| {
                displays
                    .iter()
                    .find(|display| {
                        x >= display.rect.left
                            && x < display.rect.right
                            && y >= display.rect.top
                            && y < display.rect.bottom
                    })
                    .copied()
            })
            .or_else(|| displays.iter().find(|display| display.primary).copied())
            .or_else(|| displays.first().copied())
            .unwrap_or(Display {
                rect: Rect::from_size(0, 0, 1920, 1080),
                scale: 1.0,
                primary: true,
            })
    }

    /// Shows the panel for reference `id` as `mode`, on the display of
    /// `front`.
    fn show(&mut self, mode: Mode, id: u64, front: isize) {
        self.check_opened();
        let Some(opened) = self.opened.clone() else {
            return;
        };
        let fullscreen = crate::pill::fullscreen::read(self.own);
        if crate::pill::fullscreen::should_hide(fullscreen) {
            self.hide();
            self.tell("A program has the display to itself, so Peek cannot show over it");
            return;
        }
        let display = self.display_for(front);
        let placement = self
            .references
            .find(id)
            .map(|(_, entry)| entry.placement)
            .unwrap_or_default();
        let rect = match mode {
            Mode::Pinned => pinned_rect(display, placement),
            _ => quick_rect(display),
        };
        self.raise_parked();
        let Some(page) = brave::page_area(opened.window) else {
            self.tell("The reference window has nothing to show yet");
            return;
        };
        // The old panel goes before the new one is made, so only one
        // thumbnail exists at a time.
        self.panel = None;
        let title = window::title(opened.window);
        let opacity = if mode == Mode::Pinned {
            placement.opacity
        } else {
            100
        };
        match ViewPanel::show(opened.window, page, rect, opacity, &title, display.scale) {
            Some(panel) => {
                self.panel = Some(panel);
                self.mode = mode;
                self.shown = Some(id);
            }
            None => {
                self.mode = Mode::Hidden;
                self.tell("Windows would not show the reference");
            }
        }
    }

    /// Hides the panel and lets go of its window and thumbnail.
    fn hide(&mut self) {
        self.panel = None;
        if self.mode != Mode::Interacting {
            self.mode = Mode::Hidden;
        }
    }

    // ----- interacting -------------------------------------------------------

    fn interact(&mut self, return_to: isize) {
        if self.interaction.is_some() {
            self.finish_interaction(true);
            return;
        }
        self.check_opened();
        if self.opened.is_none() {
            let game = self.game_of(return_to);
            let Some(id) = self
                .references
                .default_for(game.as_deref())
                .map(|entry| entry.id)
            else {
                self.tell("Add a reference on Tiddy's Peek screen first");
                return;
            };
            if !self.ensure_open(id, return_to) {
                return;
            }
        }
        let Some(opened) = self.opened.clone() else {
            return;
        };
        if opened.parked.is_none() && !self.park() {
            return;
        }
        let display = self.display_for(return_to);
        let rect = self
            .panel
            .as_ref()
            .map_or_else(|| quick_rect(display), |panel| panel.rect);
        let was = self.mode;
        self.panel = None;
        // The journal already holds how the window was before Peek; it is
        // written again here in case it was put back meanwhile.
        if journal::remember(&self.data_dir, opened.window).is_err() {
            self.tell("Peek could not keep its record, so the window was left alone");
            return;
        }
        // SAFETY: the reference window Tiddy opened, checked above.
        unsafe {
            let _ = SetWindowPos(
                window::handle(opened.window),
                Some(HWND_TOPMOST),
                rect.left,
                rect.top,
                rect.width(),
                rect.height(),
                SWP_SHOWWINDOW,
            );
        }
        let focused = window::bring_forward(opened.window);
        let chord = self.chord_of(Action::Interact);
        let chip = if chord.is_empty() {
            "Interacting".to_owned()
        } else {
            format!("Interacting \u{b7} {chord} to return")
        };
        let frame = Frame::show(rect, &chip, display.scale);
        self.mode = Mode::Interacting;
        self.interaction = Some(Interaction {
            return_to,
            was,
            _frame: frame,
        });
        if !focused {
            self.tell("Brave did not take the keyboard; click the reference to type in it");
        }
    }

    /// Puts the reference back where it was parked and, if `hand_back`,
    /// gives the keyboard back to the window that had it.
    fn finish_interaction(&mut self, hand_back: bool) {
        let Some(interaction) = self.interaction.take() else {
            return;
        };
        let started = Instant::now();
        self.mode = Mode::Hidden;
        self.check_opened();
        if let Some(opened) = self.opened.clone() {
            // SAFETY: the reference window Tiddy opened, checked above.
            unsafe {
                let _ = SetWindowPos(
                    window::handle(opened.window),
                    Some(HWND_NOTOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOACTIVATE
                        | windows::Win32::UI::WindowsAndMessaging::SWP_NOMOVE
                        | SWP_NOSIZE,
                );
            }
            if let Some(parked) = opened.parked {
                place_window(opened.window, parked, false);
            }
        }
        drop(interaction._frame);
        if hand_back {
            self.hand_back(interaction.return_to, started);
        }
        if matches!(interaction.was, Mode::Quick | Mode::Pinned)
            && let Some(id) = self.shown
        {
            self.show(interaction.was, id, interaction.return_to);
        }
    }

    /// Peek is being turned off or Tiddy is closing: everything is put back
    /// and every shortcut let go. The reference window stays open, as it
    /// was before Peek moved it, for the owner to use or close.
    fn shut_down(&mut self) {
        self.finish_interaction(false);
        self.panel = None;
        self.mode = Mode::Hidden;
        for action in self.registered.drain(..) {
            // SAFETY: unregistering this thread's own hotkey.
            unsafe {
                let _ = UnregisterHotKey(None, action.id());
            }
        }
        let _ = journal::replay_file(&self.data_dir);
        if let Some(opened) = &mut self.opened {
            opened.parked = None;
        }
        self.publish();
    }
}

/// Moves `target` to `place` without taking the keyboard, raised above
/// ordinary windows when `raise`, then one pixel and back: Chromium decides
/// whether its window can be seen only when the window moves, and it stops
/// drawing a window it thinks is hidden.
fn place_window(target: isize, place: Rect, raise: bool) {
    let hwnd = window::handle(target);
    // SAFETY: the reference window Tiddy opened, checked by the caller.
    unsafe {
        if raise {
            // Windows does not let a program in the background raise another
            // program's window with HWND_TOP. Making it topmost and then not
            // topmost again leaves it at the top of the ordinary windows,
            // without taking the keyboard.
            let still = SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE;
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, still);
            let _ = SetWindowPos(hwnd, Some(HWND_NOTOPMOST), 0, 0, 0, 0, still);
        }
        let _ = SetWindowPos(
            hwnd,
            None,
            place.left,
            place.top,
            place.width(),
            place.height(),
            SWP_NOACTIVATE | SWP_NOZORDER,
        );
        let nudge = SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOSIZE;
        let _ = SetWindowPos(hwnd, None, place.left + 1, place.top, 0, 0, nudge);
        let _ = SetWindowPos(hwnd, None, place.left, place.top, 0, 0, nudge);
    }
}

/// Quick Peek's rectangle on `display`: hanging under the island.
pub fn quick_rect(display: Display) -> Rect {
    let width = ((QUICK_POINTS.0 * display.scale).round() as i32).min(display.rect.width());
    let height = ((QUICK_POINTS.1 * display.scale).round() as i32).min(display.rect.height());
    Rect::from_size(
        display.rect.left + (display.rect.width() - width) / 2,
        display.rect.top + (QUICK_DROP * display.scale).round() as i32,
        width,
        height,
    )
}

/// A pinned panel's rectangle on `display` for `placement`.
pub fn pinned_rect(display: Display, placement: Placement) -> Rect {
    let (w, h) = placement.size.points();
    let width = ((w * display.scale).round() as i32).min(display.rect.width());
    let height = ((h * display.scale).round() as i32).min(display.rect.height());
    if let Some([x, y]) = placement.position {
        return Rect::from_size(x, y, width, height);
    }
    let margin = (MARGIN * display.scale).round() as i32;
    let r = display.rect;
    let (left, top) = match placement.corner {
        Corner::TopLeft => (r.left + margin, r.top + margin),
        Corner::TopRight => (r.right - margin - width, r.top + margin),
        Corner::BottomRight => (r.right - margin - width, r.bottom - margin - height),
        Corner::BottomLeft => (r.left + margin, r.bottom - margin - height),
    };
    Rect::from_size(left, top, width, height)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::peek::store::PanelSize;

    fn display(scale: f32) -> Display {
        Display {
            rect: Rect::from_size(0, 0, 1920, 1080),
            scale,
            primary: true,
        }
    }

    #[test]
    fn quick_peek_hangs_under_the_island_in_the_middle() {
        let rect = quick_rect(display(1.0));
        assert_eq!(rect, Rect::from_size(640, 52, 640, 460));
        let scaled = quick_rect(display(1.5));
        assert_eq!((scaled.width(), scaled.height()), (960, 690));
        assert_eq!(scaled.left + scaled.width() / 2, 960);
    }

    #[test]
    fn a_pin_sits_in_its_corner_at_its_size() {
        let mut placement = Placement::default();
        assert_eq!(
            pinned_rect(display(1.0), placement),
            Rect::from_size(1920 - 24 - 500, 24, 500, 400)
        );
        placement.corner = Corner::BottomLeft;
        placement.size = PanelSize::Small;
        assert_eq!(
            pinned_rect(display(1.0), placement),
            Rect::from_size(24, 1080 - 24 - 300, 380, 300)
        );
        placement.size = PanelSize::Large;
        placement.corner = Corner::TopLeft;
        assert_eq!(
            pinned_rect(display(2.0), placement),
            Rect::from_size(48, 48, 1280, 1040)
        );
        placement.position = Some([100, 200]);
        assert_eq!(pinned_rect(display(1.0), placement).left, 100);
    }
}
