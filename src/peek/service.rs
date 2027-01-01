//! Peek's own thread, which exists only while Peek is on.
//!
//! It registers Peek's shortcuts, owns the pinned view-only panel and the
//! notice, and is the only code that starts Peek's browser and moves its
//! window: into Tiddy's panel when the Peek tab shows it, hidden and paused
//! when it does not, and below every display, still drawing, while it is
//! pinned.
//!
//! It waits in its message loop. It wakes for a shortcut, for a request
//! from the interface thread, when Windows asks one of its windows to
//! paint, and, only while the page is shown in the panel, on a short timer
//! that follows the pointer and notices a browser that has stopped.
//!
//! The keyboard changes hands only while the owner's own input is being
//! handled (a shortcut, a click in Tiddy or on the page while Tiddy has the
//! keyboard), or to give it back to the window that had it.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, HOT_KEY_MODIFIERS, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey,
    VK_LBUTTON, VK_RBUTTON,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GW_HWNDPREV, GWL_EXSTYLE, GetCursorPos, GetMessageW, GetSystemMetrics,
    GetWindow, GetWindowLongPtrW, HWND_NOTOPMOST, HWND_TOPMOST, KillTimer, MSG, PM_NOREMOVE,
    PeekMessageW, PostThreadMessageW, SM_SWAPBUTTON, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SetTimer, SetWindowLongPtrW, SetWindowPos, TranslateMessage, WM_APP, WM_HOTKEY, WM_TIMER,
    WS_EX_NOACTIVATE,
};

use super::browser;
use super::dock::{self, Display, Keyboard};
use super::games::{self, GameMatch};
use super::keys::{self, Action, Problem};
use super::overlay::{self, ViewPanel};
use super::store::{Corner, Placement, References};
use super::window::{self, Rect};

/// The message that tells the thread a request is waiting.
const WAKE: u32 = WM_APP + 0x50;
/// How long the browser may take to start before Peek gives up on it.
const LAUNCH_WAIT: Duration = Duration::from_secs(15);
/// How often its window is looked for meanwhile.
const LAUNCH_LOOK: Duration = Duration::from_millis(10);
/// The size of a page that is pinned before the panel has shown it.
const FIRST_SIZE: (i32, i32) = (1280, 800);
/// The browser's window, or 0, for closing it as Tiddy exits.
static OPEN: AtomicIsize = AtomicIsize::new(0);
/// How often the pointer is looked at while the page is in the panel, in
/// milliseconds. Shorter than the panel's own wait before it closes, so a
/// pointer moving from Tiddy's part of the panel onto the page is seen in
/// time.
const FOLLOW_MS: u32 = 25;
/// The space between a pinned panel and the display's edges, in points.
const MARGIN: f32 = 24.0;

/// What the interface thread can read about Peek.
#[derive(Debug, Clone, Default)]
pub struct Status {
    /// A view-only panel is pinned over the game (shown while Tiddy's panel
    /// is not holding the page).
    pub pinned: bool,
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
    /// The reference being opened, while a launch is under way.
    pub opening: Option<u64>,
    /// How the last hand-back of the keyboard went: whether the window that
    /// had it got it back, and after how many milliseconds away.
    pub last_return: Option<(bool, u128)>,
    /// Where the page is shown on the desktop, while it is in the panel.
    pub docked: Option<Rect>,
    /// The pointer is on the page.
    pub over_page: bool,
    /// The page has the keyboard.
    pub page_keyboard: bool,
    /// How many times the Peek shortcut has been pressed.
    pub opens: u64,
    /// The reference that was showing when the browser stopped, until it is
    /// asked for again.
    pub closed: Option<u64>,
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
    /// Shows reference `id` in Tiddy's panel with its page exactly on
    /// `page` (desktop pixels), starting the browser first if needed.
    Show { id: u64, page: Rect },
    /// Puts the page away. If the page had the keyboard, it goes back to
    /// `return_to`.
    Park { return_to: isize },
    /// The owner asked to type in the page: it gets the keyboard.
    Keyboard,
    /// Pins reference `id` (or the open one, or the default for the game
    /// `game`) over the game, or takes the pin away.
    Pin {
        id: Option<u64>,
        game: Option<String>,
    },
    /// As if one of Peek's shortcuts had been pressed, for the control test
    /// hook.
    Shortcut(Action),
    /// A reference's pinned panel placement changed.
    Placement { id: u64, placement: Placement },
    /// Goes back to the saved address of the reference that is open.
    Home,
    /// The displays changed: a page that waits out of sight may be in sight.
    Displays,
    /// A reference was removed: if the browser holds it, the browser ends.
    Removed { id: u64 },
    /// Answers once every request before it has been carried out.
    Sync(Sender<()>),
    /// Lets everything go, ends the browser and ends the thread.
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

    /// Hands a request to the thread and waits up to `limit` for it to be
    /// carried out. Returns whether it was. The thread answers at once
    /// unless it is waiting for the browser to start.
    pub fn send_and_wait(&self, command: Command, limit: Duration) -> bool {
        let (done, answer) = channel();
        self.send(command);
        self.send(Command::Sync(done));
        answer.recv_timeout(limit).is_ok()
    }

    /// The status as it is now.
    pub fn status(&self) -> Status {
        self.status
            .lock()
            .map(|status| status.clone())
            .unwrap_or_default()
    }

    /// Lets everything go and waits for the thread to end.
    pub fn stop(mut self) {
        self.send(Command::Stop);
        if let Some(joined) = self.joined.take() {
            let _ = joined.join();
        }
    }
}

/// The browser Tiddy started and the reference it holds.
#[derive(Debug, Clone)]
struct Opened {
    window: isize,
    process: u32,
    class: String,
    reference: u64,
    address: String,
}

/// The page as it is shown in the panel.
#[derive(Debug, Clone, Copy)]
struct Docked {
    page: Rect,
}

struct State {
    status: Arc<Mutex<Status>>,
    ctx: egui::Context,
    own: isize,
    data_dir: PathBuf,
    receiver: Receiver<Command>,
    /// Requests that arrived while a launch was being waited for.
    pending: VecDeque<Command>,
    references: References,
    games: Vec<GameMatch>,
    registered: Vec<Action>,
    opened: Option<Opened>,
    /// The pinned view-only panel, while it shows.
    panel: Option<ViewPanel>,
    /// The reference the owner pinned, while the pin is on.
    pinned: Option<u64>,
    docked: Option<Docked>,
    /// The timer that follows the pointer, while the page is docked.
    timer: usize,
    /// Whether the mouse button was down at the last look.
    button_down: bool,
    serial: u64,
    opens: u64,
    closed: Option<u64>,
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
        receiver,
        pending: VecDeque::new(),
        references: References::default(),
        games: Vec::new(),
        registered: Vec::new(),
        opened: None,
        panel: None,
        pinned: None,
        docked: None,
        timer: 0,
        button_down: false,
        serial: 0,
        opens: 0,
        closed: None,
    };
    state.publish();
    // SAFETY: `message` is a valid MSG for the whole loop.
    while unsafe { GetMessageW(&mut message, None, 0, 0) }.as_bool() {
        if message.hwnd.is_invalid() && message.message == WM_HOTKEY {
            if let Some(action) = Action::from_id(message.wParam.0 as i32) {
                state.shortcut(action);
            }
            continue;
        }
        if message.hwnd.is_invalid() && message.message == WM_TIMER {
            state.follow();
            continue;
        }
        if message.hwnd.is_invalid() && message.message == WAKE {
            if !state.drain() {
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
            status.pinned = self.pinned.is_some() && self.panel.is_some();
            status.window = self.opened.as_ref().map_or(0, |opened| opened.window);
            status.reference = self.opened.as_ref().map(|opened| opened.reference);
            status.title = self
                .opened
                .as_ref()
                .map(|opened| window::title(opened.window))
                .unwrap_or_default();
            status.docked = self.docked.map(|docked| docked.page);
            if self.docked.is_none() {
                status.over_page = false;
                status.page_keyboard = false;
            }
            status.opens = self.opens;
            status.closed = self.closed;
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

    fn set_opening(&self, opening: Option<u64>) {
        if let Ok(mut status) = self.status.lock() {
            status.opening = opening;
        }
        self.ctx.request_repaint();
    }

    // ----- requests ----------------------------------------------------------

    /// Carries out every waiting request. Returns false when asked to stop.
    fn drain(&mut self) -> bool {
        loop {
            let next = match self.pending.pop_front() {
                Some(command) => Some(command),
                None => self.receiver.try_recv().ok(),
            };
            let Some(command) = next else {
                return true;
            };
            if matches!(command, Command::Stop) {
                return false;
            }
            self.command(command);
        }
    }

    /// Takes in every request that has arrived, without carrying it out,
    /// and says whether one of them decides where the page goes. Used after
    /// a launch, so a page that is no longer wanted is not shown first.
    fn later_placement_waiting(&mut self) -> bool {
        while let Ok(command) = self.receiver.try_recv() {
            self.pending.push_back(command);
        }
        self.pending.iter().any(|command| {
            matches!(
                command,
                Command::Show { .. }
                    | Command::Park { .. }
                    | Command::Removed { .. }
                    | Command::Stop
            )
        })
    }

    fn command(&mut self, command: Command) {
        match command {
            Command::Keys { chords, tiddy } => self.register(chords, &tiddy),
            Command::References(references) => self.references = references,
            Command::Games(games) => self.games = games,
            Command::Show { id, page } => self.show(id, page),
            Command::Park { return_to } => self.park(return_to),
            Command::Keyboard => self.give_keyboard(),
            Command::Home => {
                if let Some(opened) = &self.opened {
                    browser::go(opened.window, &opened.address);
                }
            }
            Command::Displays => {
                if self.pinned.is_some() && self.docked.is_none() {
                    self.put_away();
                    self.show_pin();
                }
            }
            Command::Pin { id, game } => self.toggle_pin(id, game.as_deref()),
            Command::Shortcut(action) => self.shortcut(action),
            Command::Placement { id, placement } => {
                self.references.set_placement(id, placement);
                if self.pinned == Some(id) && self.docked.is_none() {
                    self.show_pin();
                }
            }
            Command::Removed { id } => {
                if self.pinned == Some(id) {
                    self.pinned = None;
                    self.panel = None;
                }
                if self.closed == Some(id) {
                    self.closed = None;
                }
                if self
                    .opened
                    .as_ref()
                    .is_some_and(|opened| opened.reference == id)
                {
                    self.park(0);
                    self.close_opened();
                }
            }
            Command::Sync(done) => {
                let _ = done.send(());
            }
            Command::Stop => {}
        }
        self.publish();
    }

    /// A Peek shortcut was pressed.
    fn shortcut(&mut self, action: Action) {
        match action {
            // The interface opens the panel on the Peek tab; Windows lets it
            // take the keyboard because this press was the owner's.
            Action::Open => self.opens += 1,
            Action::Pin => {
                let game = self.game_of(window::foreground());
                self.toggle_pin(None, game.as_deref());
            }
        }
        self.publish();
    }

    /// The Library game whose program owns `front`, if any.
    fn game_of(&self, front: isize) -> Option<String> {
        let program = window::program_of(window::process_id(front));
        games::game_for(&self.games, &program).map(|game| game.id.clone())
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

    // ----- the browser ---------------------------------------------------------

    fn set_opened(&mut self, opened: Option<Opened>) {
        OPEN.store(
            opened.as_ref().map_or(0, |opened| opened.window),
            Ordering::Release,
        );
        self.opened = opened;
    }

    /// Forgets a browser that has ended. One that ended unseen, because it
    /// was not used for a while, simply starts again when it is next
    /// wanted; one that stopped while it was showing is reported. Returns
    /// whether it had ended.
    fn check_opened(&mut self) -> bool {
        if let Some(opened) = &self.opened
            && !browser::is_same(opened.window, opened.process, &opened.class)
        {
            if self.docked.is_some() {
                self.closed = Some(opened.reference);
            }
            self.set_opened(None);
            self.panel = None;
            self.pinned = None;
            self.docked = None;
            self.stop_following();
            return true;
        }
        false
    }

    /// Ends the browser.
    fn close_opened(&mut self) {
        self.check_opened();
        if let Some(opened) = self.opened.clone() {
            self.docked = None;
            self.stop_following();
            browser::close(opened.window);
            self.set_opened(None);
        }
    }

    /// Makes sure the browser runs and holds reference `id`, starting it if
    /// needed. It starts hidden. Returns whether it does.
    fn ensure_open(&mut self, id: u64) -> bool {
        self.check_opened();
        let Some((_, entry)) = self.references.find(id) else {
            self.tell("That reference no longer exists");
            return false;
        };
        let address = entry.address.clone();
        self.closed = None;
        if let Some(opened) = &mut self.opened {
            if opened.reference != id || opened.address != address {
                browser::go(opened.window, &address);
                opened.reference = id;
                opened.address = address;
            }
            return true;
        }
        self.set_opening(Some(id));
        let made = self.start_browser();
        self.set_opening(None);
        match made {
            Ok((window, class)) => {
                browser::go(window, &address);
                self.set_opened(Some(Opened {
                    window,
                    process: window::process_id(window),
                    class,
                    reference: id,
                    address,
                }));
                true
            }
            Err(error) => {
                self.tell(error);
                false
            }
        }
    }

    /// Starts the browser and waits for its window.
    fn start_browser(&mut self) -> Result<(isize, String), String> {
        let class = browser::start(self.own, &self.data_dir)?;
        let started = Instant::now();
        while started.elapsed() < LAUNCH_WAIT {
            if let Some(window) = browser::find(&class) {
                return Ok((window, class));
            }
            // Whoever ends Peek waits for this thread.
            self.later_placement_waiting();
            if self
                .pending
                .iter()
                .any(|command| matches!(command, Command::Stop))
            {
                close_when_it_comes(class);
                return Err("Peek was switched off".to_owned());
            }
            std::thread::sleep(LAUNCH_LOOK);
        }
        close_when_it_comes(class);
        Err("Peek's browser did not start in time".to_owned())
    }

    /// Hands the keyboard back to `to` after the page had it, and says so if
    /// Windows did not allow it.
    fn hand_back(&mut self, to: isize, since: Instant) {
        if to == 0 || !window::exists(to) {
            return;
        }
        let back = window::foreground() == to || window::bring_forward(to);
        if let Ok(mut status) = self.status.lock() {
            status.last_return = Some((back, since.elapsed().as_millis()));
        }
        if !back {
            self.ask_for_a_click(to);
        }
    }

    /// Asks for a click on the game, on screen only: the panel has closed,
    /// and the line would be out of date when it opens again. `to` is the
    /// game's window, or 0 if it is not known.
    fn ask_for_a_click(&self, to: isize) {
        let display = self.display_for(window::foreground());
        overlay::notice(
            display.rect,
            "Click the game to continue",
            display.scale,
            to,
        );
    }

    /// Takes the page out of sight: hidden and paused, or, while it is
    /// pinned, below every display where it keeps drawing for the picture
    /// over the game. It keeps its size.
    fn put_away(&mut self) {
        let Some(target) = self.opened.as_ref().map(|opened| opened.window) else {
            return;
        };
        if self.pinned.is_none() {
            browser::show(target, false);
            return;
        }
        let size = window::rect(target)
            .map(|rect| (rect.width(), rect.height()))
            .unwrap_or(FIRST_SIZE);
        let near = window::rect(self.own).unwrap_or_else(|| self.display_for(0).rect);
        let place = dock::away_rect(&browser::displays(), size, near);
        // SAFETY: the browser's window, checked by the caller.
        unsafe {
            let _ = SetWindowPos(
                window::handle(target),
                Some(HWND_NOTOPMOST),
                place.left,
                place.top,
                place.width(),
                place.height(),
                SWP_NOACTIVATE,
            );
        }
        browser::show(target, true);
    }

    // ----- the page in the panel ---------------------------------------------

    /// Shows reference `id`'s page exactly on `page`, just below Tiddy's
    /// window, which has a hole there.
    fn show(&mut self, id: u64, page: Rect) {
        self.check_opened();
        if crate::pill::fullscreen::should_hide(crate::pill::fullscreen::read(self.own)) {
            return;
        }
        let opening = self.opened.as_ref().is_none();
        if !self.ensure_open(id) {
            self.publish();
            return;
        }
        // A launch took a while: if the owner has since closed the panel or
        // moved on, that request decides instead.
        if opening && self.later_placement_waiting() {
            return;
        }
        let Some(target) = self.opened.as_ref().map(|opened| opened.window) else {
            return;
        };
        set_no_activate(target, true);
        // SAFETY: the browser's window, checked above. Into the topmost band
        // first, then just below Tiddy at the page's place.
        unsafe {
            let hwnd = window::handle(target);
            let still = SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE;
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, still);
            let _ = SetWindowPos(
                hwnd,
                Some(window::handle(self.own)),
                page.left,
                page.top,
                page.width(),
                page.height(),
                SWP_NOACTIVATE,
            );
        }
        browser::show(target, true);
        // The pinned panel would show the same page twice; it waits.
        self.panel = None;
        window::set_guest(window::Guest::Peek, target);
        self.docked = Some(Docked { page });
        self.start_following();
        self.publish();
    }

    /// Puts the page away. If it had the keyboard, the keyboard goes back
    /// to `return_to`.
    fn park(&mut self, return_to: isize) {
        let Some(_) = self.docked.take() else {
            return;
        };
        self.stop_following();
        if self.check_opened() {
            return;
        }
        let Some(target) = self.opened.as_ref().map(|opened| opened.window) else {
            return;
        };
        let started = Instant::now();
        let front = window::front_as(target);
        let keyboard = dock::keyboard_after_park(front, target, return_to, self.own);
        match keyboard {
            Keyboard::Stays => {}
            Keyboard::Back(to) => {
                browser::ask_to_yield(target);
                self.hand_back(to, started);
            }
            Keyboard::Nowhere => self.ask_for_a_click(0),
        }
        self.put_away();
        if self.pinned.is_some() {
            self.show_pin();
        }
    }

    /// Gives the page the keyboard, at the owner's request. Windows allows
    /// it because the request comes from the owner's click.
    fn give_keyboard(&mut self) {
        let Some(target) = self.opened.as_ref().map(|opened| opened.window) else {
            return;
        };
        if self.docked.is_none() {
            return;
        }
        window::bring_forward(target);
        self.keep_below_tiddy(target);
    }

    /// A window that takes the keyboard comes to the top of the order; the
    /// page goes back below Tiddy, whose rounded edge covers its corners.
    fn keep_below_tiddy(&self, target: isize) {
        // SAFETY: the browser's window.
        unsafe {
            let _ = SetWindowPos(
                window::handle(target),
                Some(window::handle(self.own)),
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
            );
        }
    }

    fn start_following(&mut self) {
        if self.timer == 0 {
            // SAFETY: a timer for this thread's queue.
            self.timer = unsafe { SetTimer(None, 0, FOLLOW_MS, None) };
        }
        self.button_down = mouse_button_down();
    }

    fn stop_following(&mut self) {
        if self.timer != 0 {
            // SAFETY: the timer this thread made.
            unsafe {
                let _ = KillTimer(None, self.timer);
            }
            self.timer = 0;
        }
    }

    /// One look while the page is in the panel: is the pointer on it, does
    /// it have the keyboard, has a click asked for the keyboard, has it come
    /// above Tiddy, and is it still there at all.
    fn follow(&mut self) {
        let Some(docked) = self.docked else {
            self.stop_following();
            return;
        };
        if self.check_opened() {
            self.publish();
            return;
        }
        let Some(target) = self.opened.as_ref().map(|opened| opened.window) else {
            return;
        };
        let mut point = windows::Win32::Foundation::POINT::default();
        // SAFETY: a local the call writes to.
        let on_page = unsafe { GetCursorPos(&mut point) }.is_ok()
            && dock::over(docked.page, point.x, point.y);
        let down = mouse_button_down();
        let front = window::foreground();
        if dock::click_takes_keyboard(down, self.button_down, on_page, front, self.own) {
            self.give_keyboard();
        }
        self.button_down = down;
        let keyboard = window::front_as(target) == target;
        if keyboard && is_above(target, self.own) {
            self.keep_below_tiddy(target);
        }
        let changed = self.status.lock().is_ok_and(|mut status| {
            let changed = status.over_page != on_page || status.page_keyboard != keyboard;
            status.over_page = on_page;
            status.page_keyboard = keyboard;
            changed
        });
        if changed {
            self.ctx.request_repaint();
        }
    }

    // ----- the pin -------------------------------------------------------------

    /// The display a window is on, or the primary one.
    fn display_for(&self, front: isize) -> Display {
        let displays = browser::displays();
        let centre = window::rect(front)
            .map(|rect| ((rect.left + rect.right) / 2, (rect.top + rect.bottom) / 2));
        centre
            .and_then(|(x, y)| {
                displays
                    .iter()
                    .find(|display| dock::over(display.rect, x, y))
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

    /// Pins a reference over the game, or takes the pin away.
    fn toggle_pin(&mut self, id: Option<u64>, game: Option<&str>) {
        self.check_opened();
        if self.pinned.is_some() && id.is_none_or(|id| self.pinned == Some(id)) {
            self.pinned = None;
            self.panel = None;
            if self.docked.is_none() {
                self.put_away();
            }
            return;
        }
        let chosen = id
            .or_else(|| self.opened.as_ref().map(|opened| opened.reference))
            .filter(|id| self.references.find(*id).is_some())
            .or_else(|| self.references.default_for(game).map(|entry| entry.id));
        let Some(chosen) = chosen else {
            self.tell("Add a reference on Tiddy's Peek tab first");
            return;
        };
        if !self.ensure_open(chosen) {
            return;
        }
        self.pinned = Some(chosen);
        if self.docked.is_none() {
            self.put_away();
            self.show_pin();
        }
    }

    /// Shows the pinned panel at its corner over the display of the window
    /// in front.
    fn show_pin(&mut self) {
        let Some(id) = self.pinned else {
            return;
        };
        let Some(opened) = self.opened.clone() else {
            return;
        };
        if opened.reference != id {
            return;
        }
        if crate::pill::fullscreen::should_hide(crate::pill::fullscreen::read(self.own)) {
            self.panel = None;
            self.tell("A program has the display to itself, so Peek cannot show over it");
            return;
        }
        let display = self.display_for(window::foreground());
        let placement = self
            .references
            .find(id)
            .map(|(_, entry)| entry.placement)
            .unwrap_or_default();
        let Some(page) = window::rect(opened.window)
            .map(|rect| Rect::new(0, 0, rect.width(), rect.height()))
            .filter(|page| !page.is_empty())
        else {
            self.tell("The page has nothing to show yet");
            return;
        };
        // The old panel goes before the new one is made, so only one
        // thumbnail exists at a time.
        self.panel = None;
        let title = window::title(opened.window);
        let rect = pinned_rect(display, placement);
        self.panel = ViewPanel::show(
            opened.window,
            page,
            rect,
            placement.opacity,
            &title,
            display.scale,
        );
        if self.panel.is_none() {
            self.pinned = None;
            self.tell("Windows would not show the reference");
        }
    }

    /// Peek is being turned off: every shortcut is let go and the browser
    /// ends.
    fn shut_down(&mut self) {
        self.park(0);
        self.pinned = None;
        self.panel = None;
        for action in self.registered.drain(..) {
            // SAFETY: unregistering this thread's own hotkey.
            unsafe {
                let _ = UnregisterHotKey(None, action.id());
            }
        }
        self.close_opened();
        self.publish();
    }
}

/// Ends a browser nobody waits for any more, should its window still come.
fn close_when_it_comes(class: String) {
    std::thread::spawn(move || {
        let started = Instant::now();
        while started.elapsed() < LAUNCH_WAIT * 2 {
            if let Some(window) = browser::find(&class) {
                return browser::close(window);
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    });
}

/// Ends the browser as Tiddy closes, from any thread.
pub fn close_browser() {
    let target = OPEN.swap(0, Ordering::AcqRel);
    if target != 0 {
        browser::close(target);
    }
}

/// Sets or clears `WS_EX_NOACTIVATE`, which keeps a click on the page from
/// taking the keyboard from the game.
fn set_no_activate(target: isize, on: bool) {
    let hwnd = window::handle(target);
    // SAFETY: reading and writing the extended style of the browser's
    // window.
    unsafe {
        let now = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let wanted = if on {
            now | WS_EX_NOACTIVATE.0
        } else {
            now & !WS_EX_NOACTIVATE.0
        };
        if wanted != now {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, wanted as isize);
        }
    }
}

/// True while the primary mouse button is held down.
pub(crate) fn mouse_button_down() -> bool {
    // SAFETY: plain queries of the mouse's state.
    unsafe {
        let key = if GetSystemMetrics(SM_SWAPBUTTON) != 0 {
            VK_RBUTTON
        } else {
            VK_LBUTTON
        };
        (GetAsyncKeyState(i32::from(key.0)) as u16 & 0x8000) != 0
    }
}

/// True when window `a` is above window `b` in the order of windows.
pub(crate) fn is_above(a: isize, b: isize) -> bool {
    let mut at = window::handle(b);
    for _ in 0..2048 {
        // SAFETY: walking up the order of windows from `b`.
        match unsafe { GetWindow(at, GW_HWNDPREV) } {
            Ok(previous) if !previous.is_invalid() => {
                if window::raw(previous) == a {
                    return true;
                }
                at = previous;
            }
            _ => return false,
        }
    }
    false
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
