//! Shows Spotifast's own window inside Tiddy's panel and puts it away again.
//!
//! Its window is another program's, so nothing of it is copied or drawn
//! here: it is laid without its frame under a hole Tiddy leaves in the
//! panel, as Peek's pages are, and stays an ordinary window of an ordinary
//! program all the while. From then on it is seen in Tiddy only: it has no
//! button on the taskbar, and put away it is hidden, not minimized. When
//! Tiddy ends it is minimized on the desktop, with its frame and the place
//! it had, so nothing is lost with Tiddy. Tiddy never closes it.
//!
//! Spotifast's toolkit writes the window's styles anew whenever it changes one
//! of them, and with them comes the button on the taskbar. A taskbar learns
//! of a change like that only from a window that is hidden and shown again, so
//! that is how it is put right.
//!
//! While the window is put away, Spotifast still takes it for one that is
//! seen, and brings it to the front instead of showing it when the owner opens
//! Spotifast itself. A second thread waits for that, asleep until Windows
//! reports it, and makes it an ordinary window again.
//!
//! One thread does the moving, since a window that does not answer can hold
//! up whoever moves it. The thread is made when the tab is first opened,
//! waits without waking while the window is not in the panel, and looks at
//! the pointer and the window every few hundredths of a second while it is.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};
use std::time::{Duration, Instant};

use eframe::egui;
use serde::{Deserialize, Serialize};
use windows::Win32::UI::WindowsAndMessaging::{
    GW_OWNER, GWL_EXSTYLE, GWL_STYLE, GetCursorPos, GetWindow, GetWindowLongPtrW,
    GetWindowPlacement, HWND_NOTOPMOST, HWND_TOPMOST, IsHungAppWindow, IsIconic,
    SET_WINDOW_POS_FLAGS, SW_HIDE, SW_SHOWMAXIMIZED, SW_SHOWMINNOACTIVE, SW_SHOWNOACTIVATE,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER,
    SWP_SHOWWINDOW, SetWindowLongPtrW, SetWindowPlacement, SetWindowPos, ShowWindow,
    WINDOWPLACEMENT, WPF_RESTORETOMAXIMIZED, WS_CAPTION, WS_EX_APPWINDOW, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_OVERLAPPEDWINDOW,
};

use crate::diagnostics::{self, Kind};
use crate::peek::dock::{self, Keyboard};
use crate::peek::overlay;
use crate::peek::service::{is_above, mouse_button_down};
use crate::peek::window::{self, Rect};
use crate::spotifast;

/// The kind of window Spotifast's is, as the toolkit it is made with names
/// it. Its tray icon and its other helpers have names of their own.
const CLASS: &str = "Window Class";
/// Smaller than its main window can be made: its mini player.
const SMALLEST: (i32, i32) = (500, 400);
/// How long it may take to show its window after it was asked to.
const PATIENCE: Duration = Duration::from_secs(20);
const LOOK: Duration = Duration::from_millis(20);
/// How often the pointer and the window are looked at while it is in the
/// panel.
const FOLLOW: Duration = Duration::from_millis(25);
/// The least time between two corrections of its place, so that it and Tiddy
/// can never wrestle over it.
const CORRECT: Duration = Duration::from_millis(150);
/// How long the keyboard is taken back from a window that has just been
/// opened: Spotifast asks for it more than once while it opens.
const SETTLE: Duration = Duration::from_secs(3);
/// How often a window that did not answer is tried again.
const AGAIN: Duration = Duration::from_secs(1);
/// How long Tiddy's own end waits for the thread that moves the window.
const LAST_WAIT: Duration = Duration::from_millis(700);
/// How often in [`CYCLE_TIME`] the window may be hidden and shown to get its
/// button off the taskbar.
const CYCLES: usize = 5;
const CYCLE_TIME: Duration = Duration::from_secs(60);
/// Remembers what the window was like while Tiddy has it, and that Tiddy gave
/// it back as it closed, so that the next Tiddy can put it away again.
const RECORD: &str = "spotifast-window.json";

/// The bits of its extended style that Tiddy changes: whether a click gives
/// it the keyboard, and whether it has a button on the taskbar.
const CHANGED: u32 = WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0 | WS_EX_APPWINDOW.0;
/// Those bits while it is in the panel.
const IN_PANEL: u32 = WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0;

/// Whether a window with this extended style has, or may have been given, a
/// button on the taskbar.
fn on_taskbar(extended: u32) -> bool {
    extended & WS_EX_APPWINDOW.0 != 0 || extended & WS_EX_TOOLWINDOW.0 == 0
}

/// Spotifast's window as it was before Tiddy moved it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
struct Held {
    window: isize,
    process: u32,
    /// The bits of its style that make its frame.
    frame: u32,
    /// The bits in [`CHANGED`].
    extended: u32,
    /// Its place on the desktop when it is neither minimized nor maximized.
    place: Rect,
    maximized: bool,
    /// Tiddy closed and gave it back, minimized. As long as it stays so, it is
    /// Tiddy's to put away again at the next start.
    given_back: bool,
}

impl Held {
    /// What is to be given back for a window that looks like `self` now, if
    /// `before` was noted for it. A window that still looks the way it does in
    /// the panel tells nothing about how its owner had it.
    fn or_before(self, before: Option<Self>) -> Self {
        if self.extended != IN_PANEL || self.frame & WS_CAPTION.0 == WS_CAPTION.0 {
            return self;
        }
        match before {
            Some(before) if (before.window, before.process) == (self.window, self.process) => {
                before
            }
            _ => Self {
                frame: WS_OVERLAPPEDWINDOW.0,
                extended: WS_EX_APPWINDOW.0,
                ..self
            },
        }
    }
}

/// What a window that Tiddy has a record of looks like at Tiddy's start.
#[derive(Debug, Clone, Copy)]
struct Found {
    seen: bool,
    minimized: bool,
    frame: u32,
    extended: u32,
}

impl Found {
    fn look(target: isize) -> Self {
        Self {
            seen: window::is_visible(target),
            minimized: is_minimized(target),
            frame: style(target) & WS_OVERLAPPEDWINDOW.0,
            extended: extended_style(target),
        }
    }

    /// Whether the window is still the way Tiddy left it. If not, its owner
    /// has opened it since, and it is none of Tiddy's business any more.
    fn is_as_left(self, held: Held) -> bool {
        if held.given_back {
            return self.seen && self.minimized;
        }
        // Tiddy was ended by force, with the window put away or in the panel.
        let without_frame =
            self.frame & WS_CAPTION.0 == 0 && held.frame & WS_CAPTION.0 == WS_CAPTION.0;
        !self.seen || self.extended & CHANGED == IN_PANEL || without_frame
    }
}

type Record = Option<(Held, Option<PathBuf>)>;

/// The window Tiddy has, in the panel or hidden, for putting it back as
/// Tiddy closes. Locked while the window is moved, so that Tiddy never ends
/// halfway through a move.
static HELD: Mutex<Record> = Mutex::new(None);
/// Tiddy is closing: the window is given back and must not be taken again.
static ENDING: AtomicBool = AtomicBool::new(false);

fn held() -> MutexGuard<'static, Record> {
    HELD.lock().unwrap_or_else(|broken| broken.into_inner())
}

/// The lock on `mutex`, unless it takes longer than `patience`.
fn lock_within<T>(mutex: &Mutex<T>, patience: Duration) -> Option<MutexGuard<'_, T>> {
    let started = Instant::now();
    loop {
        match mutex.try_lock() {
            Ok(guard) => return Some(guard),
            Err(TryLockError::Poisoned(broken)) => return Some(broken.into_inner()),
            Err(TryLockError::WouldBlock) if started.elapsed() >= patience => return None,
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(5)),
        }
    }
}

/// How often the window was hidden and shown lately. If something keeps
/// writing its styles anew, Tiddy does not flicker with it for ever.
#[derive(Default)]
struct Cycles(Vec<Instant>);

impl Cycles {
    fn is_free(&self, now: Instant) -> bool {
        let recent = |then: &&Instant| now.saturating_duration_since(**then) < CYCLE_TIME;
        self.0.iter().filter(recent).count() < CYCLES
    }

    fn may(&mut self, now: Instant) -> bool {
        self.0
            .retain(|&then| now.saturating_duration_since(then) < CYCLE_TIME);
        let may = self.is_free(now);
        if may {
            self.0.push(now);
        }
        may
    }
}

/// What the interface can read.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Status {
    /// Its window, while it is in the panel.
    pub window: isize,
    /// Where it is on the desktop, while it is in the panel.
    pub docked: Option<Rect>,
    /// Spotifast is being started or asked for its window.
    pub opening: bool,
    /// It is not in the panel, and waits for the owner to ask for it: why.
    pub closed: Option<String>,
    /// The pointer is on it, or dragging something that began on it.
    pub over: bool,
    /// It has the keyboard.
    pub keyboard: bool,
}

enum Command {
    /// Shows the window exactly on `page`. With a shortcut, Spotifast may be
    /// asked for its window, or started, if there is none.
    Show {
        page: Rect,
        shortcut: Option<PathBuf>,
    },
    /// Puts it away. If it had the keyboard, that goes to `return_to`.
    Park { return_to: isize },
    /// Gives it the keyboard.
    Keyboard,
    /// Spotifast did something with a window that was put away.
    Stirred,
    /// Tiddy no longer needs the thread.
    End,
}

/// The thread, from the interface's side. It ends when this is dropped.
pub struct Service {
    sender: Sender<Command>,
    status: Arc<Mutex<Status>>,
}

impl Service {
    /// `own` is Tiddy's window; `ctx` is woken whenever the status changes.
    pub fn start(ctx: egui::Context, own: isize, data_dir: PathBuf) -> Option<Self> {
        Self::spawn(ctx, own, data_dir, false)
    }

    /// Starts the thread at Tiddy's own start if the last Tiddy left a window
    /// behind, to put that away again and to hear when its owner opens it.
    pub fn resume(ctx: egui::Context, own: isize, data_dir: PathBuf) -> Option<Self> {
        if !data_dir.join(RECORD).exists() {
            return None;
        }
        Self::spawn(ctx, own, data_dir, true)
    }

    fn spawn(ctx: egui::Context, own: isize, data_dir: PathBuf, resume: bool) -> Option<Self> {
        let (sender, receiver) = channel();
        let status = Arc::new(Mutex::new(Status::default()));
        let shared = Arc::clone(&status);
        let stirred = sender.clone();
        std::thread::Builder::new()
            .name("tiddy-spotifast".to_owned())
            .spawn(move || {
                let mut worker = Worker {
                    ctx,
                    own,
                    data_dir,
                    status: shared,
                    receiver,
                    next: None,
                    postponed: None,
                    docked: None,
                    stirred,
                    watch: None,
                    unfinished: false,
                    kept_keyboard: false,
                    cycles: Cycles::default(),
                };
                if resume {
                    worker.resume();
                }
                worker.run();
            })
            .ok()?;
        Some(Self { sender, status })
    }

    pub fn status(&self) -> Status {
        self.status
            .lock()
            .map(|status| status.clone())
            .unwrap_or_default()
    }

    pub fn show(&self, page: Rect, shortcut: Option<PathBuf>) {
        let _ = self.sender.send(Command::Show { page, shortcut });
    }

    pub fn park(&self, return_to: isize) {
        let _ = self.sender.send(Command::Park { return_to });
    }

    pub fn give_keyboard(&self) {
        let _ = self.sender.send(Command::Keyboard);
    }

    /// The owner asks anew, so why the window went is no longer of interest.
    pub fn forget_closed(&self) {
        if let Ok(mut status) = self.status.lock() {
            status.closed = None;
        }
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.sender.send(Command::End);
    }
}

/// The window while it is in the panel.
struct Docked {
    window: isize,
    page: Rect,
    button_down: bool,
    corrected: Instant,
    /// Its styles were put right without hiding it, so that the taskbar may
    /// still show a button for it.
    button: bool,
    /// The window that had the keyboard before Spotifast opened its own,
    /// and when that was.
    keyboard_of: Option<(isize, Instant)>,
}

struct Worker {
    ctx: egui::Context,
    own: isize,
    data_dir: PathBuf,
    status: Arc<Mutex<Status>>,
    receiver: Receiver<Command>,
    /// A command that arrived while Spotifast was being waited for.
    next: Option<Command>,
    /// What could not be shown yet, because a game covers the display.
    postponed: Option<(Rect, Option<PathBuf>)>,
    docked: Option<Docked>,
    /// For the watch, which reports to this thread like everybody else.
    stirred: Sender<Command>,
    /// Waits for Spotifast to open a window that was put away.
    watch: Option<Watch>,
    /// The window did not answer when it was to be put away.
    unfinished: bool,
    /// It still had the keyboard when it was put away, since there was no
    /// other window for it. That does not mean that its owner asked for it.
    kept_keyboard: bool,
    cycles: Cycles,
}

impl Worker {
    fn run(mut self) {
        loop {
            let command = if let Some(command) = self.next.take() {
                command
            } else if self.docked.is_some() {
                match self.receiver.recv_timeout(FOLLOW) {
                    Ok(command) => command,
                    Err(RecvTimeoutError::Timeout) => {
                        self.follow();
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            } else if let Some((page, shortcut)) = self.postponed.take() {
                match self.receiver.recv_timeout(CORRECT) {
                    Ok(command) => {
                        // These say nothing about whether it is wanted.
                        if matches!(command, Command::Keyboard | Command::Stirred) {
                            self.postponed = Some((page, shortcut));
                        }
                        command
                    }
                    Err(RecvTimeoutError::Timeout) => Command::Show { page, shortcut },
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            } else if self.unfinished {
                match self.receiver.recv_timeout(AGAIN) {
                    Ok(command) => command,
                    Err(RecvTimeoutError::Timeout) => {
                        self.put_away();
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            } else {
                match self.receiver.recv() {
                    Ok(command) => command,
                    Err(_) => break,
                }
            };
            match command {
                Command::Show { page, shortcut } => self.show(page, shortcut.as_deref()),
                Command::Park { return_to } => self.park(return_to),
                Command::Keyboard => self.give_keyboard(),
                Command::Stirred => self.stirred(),
                Command::End => break,
            }
        }
        self.park(0);
    }

    /// Takes back the window the last Tiddy left behind, out of sight and
    /// without a button on the taskbar, unless its owner has opened it since.
    fn resume(&mut self) {
        let noted = crate::store::load::<Option<Held>>(&self.data_dir, RECORD);
        let left =
            noted.filter(|&held| is_there(held) && Found::look(held.window).is_as_left(held));
        let Some(held) = left else {
            let _ = std::fs::remove_file(self.data_dir.join(RECORD));
            return;
        };
        diagnostics::note(Kind::Spotifast, || {
            format!(
                "window {:#x} was left behind by the last Tiddy (given back: {})",
                held.window, held.given_back
            )
        });
        hold(
            Held {
                given_back: false,
                ..held
            },
            &self.data_dir,
        );
        self.put_away();
    }

    fn tell(&self, change: impl FnOnce(&mut Status)) {
        let changed = self.status.lock().is_ok_and(|mut status| {
            let before = status.clone();
            change(&mut status);
            *status != before
        });
        if changed {
            self.ctx.request_repaint();
        }
    }

    fn refuse(&self, why: &str) {
        self.tell(|status| {
            *status = Status {
                closed: Some(why.to_owned()),
                ..Status::default()
            }
        });
    }

    fn show(&mut self, page: Rect, shortcut: Option<&Path>) {
        use crate::pill::fullscreen;
        if fullscreen::should_hide(fullscreen::read(self.own)) {
            if self.docked.is_none() {
                self.postponed = Some((page, shortcut.map(Path::to_owned)));
            }
            return;
        }
        let front = window::foreground();
        let mut waited = false;
        let target = match (find(), shortcut) {
            (Some(target), _) => target,
            (None, None) => return self.refuse("Spotifast is closed"),
            (None, Some(shortcut)) => {
                waited = true;
                self.tell(|status| {
                    *status = Status {
                        opening: true,
                        ..Status::default()
                    }
                });
                match self.bring_up(shortcut) {
                    Ok(Some(target)) => target,
                    // The tab was left meanwhile.
                    Ok(None) => return self.tell(|status| status.opening = false),
                    Err(why) => return self.refuse(&why),
                }
            }
        };
        let new = self
            .docked
            .as_ref()
            .is_none_or(|docked| docked.window != target);
        if new {
            // One that was put away and is still hidden is remembered as it
            // was before; one that is seen is as its owner has it.
            if held_window() != Some(target) || window::is_visible(target) {
                let Some(now) = look(target) else {
                    return self.refuse("Spotifast's window could not be moved");
                };
                let before = held().as_ref().map(|(before, _)| *before);
                hold(now.or_before(before), &self.data_dir);
            }
            diagnostics::note(Kind::Spotifast, || {
                format!("window {target:#x} goes into the panel at {page:?}")
            });
        }
        self.watch = None;
        self.unfinished = false;
        // In the panel already, it may have got its button back since the
        // last look.
        let left = !new && self.docked.as_ref().is_some_and(|docked| docked.button);
        let button = !new && (left || on_taskbar(extended_style(target)));
        let unseen = new || (button && self.cycles.may(Instant::now()));
        let had_keyboard = !new && unseen && window::front_as(target) == target;
        if !lay(target, page, self.own, unseen, left) {
            return;
        }
        if had_keyboard {
            window::bring_forward(target);
            order_below(target, self.own);
        }
        self.docked = Some(Docked {
            button: button && !unseen,
            window: target,
            page,
            button_down: mouse_button_down(),
            corrected: Instant::now(),
            // A window that has just been opened takes the keyboard, which
            // goes back to where it was.
            keyboard_of: (waited && front != 0 && front != target).then(|| (front, Instant::now())),
        });
        self.tell(|status| {
            *status = Status {
                window: target,
                docked: Some(page),
                ..Status::default()
            };
        });
    }

    /// Asks a running Spotifast for its window, or starts it, and waits for
    /// the window. `None` if something else was asked for in the meantime.
    fn bring_up(&mut self, shortcut: &Path) -> Result<Option<isize>, String> {
        spotifast::bring_up(shortcut)?;
        let started = Instant::now();
        while started.elapsed() < PATIENCE {
            match self.receiver.recv_timeout(LOOK) {
                Ok(Command::Keyboard | Command::Stirred) => {}
                Ok(command) => {
                    self.next = Some(command);
                    return Ok(None);
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Ok(None),
            }
            if let Some(target) = find() {
                return Ok(Some(target));
            }
        }
        Err("Spotifast did not open its window".to_owned())
    }

    fn park(&mut self, return_to: isize) {
        let Some(docked) = self.docked.take() else {
            return;
        };
        let front = window::front_as(docked.window);
        match dock::keyboard_after_park(front, docked.window, return_to, self.own) {
            Keyboard::Back(to) if window::exists(to) && !window::bring_forward(to) => {
                ask_for_a_click(self.own, to);
            }
            _ => {}
        }
        self.put_away();
        self.tell(|status| *status = Status::default());
    }

    /// Hides the window, already with the frame and the place it had, so it
    /// is an ordinary one if Spotifast itself shows it again. Tiddy still has
    /// it, and tries again later if it does not answer.
    fn put_away(&mut self) {
        let place = held();
        let Some((held, _)) = *place else {
            self.unfinished = false;
            return;
        };
        if ENDING.load(Ordering::Acquire) {
            return;
        }
        let done = restore(held, false);
        drop(place);
        if !done && !self.unfinished {
            diagnostics::unexpected(Kind::Spotifast, || {
                format!(
                    "window {:#x} does not answer and could not be put away",
                    held.window
                )
            });
        }
        self.unfinished = !done;
        if done {
            diagnostics::note(Kind::Spotifast, || {
                format!("window {:#x} is put away", held.window)
            });
            self.kept_keyboard = window::foreground() == held.window;
            self.watch = Watch::start(held.process, self.stirred.clone());
        }
    }

    /// Something happened to a window of Spotifast's while the one Tiddy has
    /// is put away. Brought to the front or shown, it was asked for outside
    /// Tiddy, and is an ordinary window from then on.
    fn stirred(&mut self) {
        if self.docked.is_some() || self.unfinished {
            return;
        }
        let Some(target) = held_window() else {
            return;
        };
        let (seen, front) = (window::is_visible(target), window::foreground() == target);
        // One that was minimized when it was put away still is.
        let minimized = is_minimized(target);
        self.kept_keyboard &= front;
        if !was_asked_for(seen, front, self.kept_keyboard) {
            return;
        }
        self.watch = None;
        diagnostics::note(Kind::Spotifast, || {
            format!("window {target:#x} was opened outside Tiddy (seen: {seen}, in front: {front})")
        });
        let_go(!seen || minimized);
        if front {
            window::bring_forward(target);
        }
    }

    fn give_keyboard(&mut self) {
        if let Some(docked) = &mut self.docked {
            docked.keyboard_of = None;
            window::bring_forward(docked.window);
            order_below(docked.window, self.own);
        }
    }

    /// One look while the window is in the panel: at the pointer, at who has
    /// the keyboard, and at whether it is still there and still in place.
    fn follow(&mut self) {
        let Some(docked) = &mut self.docked else {
            return;
        };
        let (target, page, own) = (docked.window, docked.page, self.own);
        if !window::exists(target) || !window::is_visible(target) {
            self.docked = None;
            give_back(false);
            return self.refuse("Spotifast was closed");
        }
        let mut point = windows::Win32::Foundation::POINT::default();
        // SAFETY: a local the call writes to.
        let on_page =
            unsafe { GetCursorPos(&mut point) }.is_ok() && dock::over(page, point.x, point.y);
        let down = mouse_button_down();
        let click = dock::click_takes_keyboard(
            down,
            docked.button_down,
            on_page,
            window::foreground(),
            own,
        );
        docked.button_down = down;
        // Minimized, say by a key for the whole desktop, it comes back: it
        // has nowhere else to be found.
        let minimized = is_minimized(target);
        let left = docked.button;
        // One that is where it should be, but for its button, waits until it
        // may be hidden for that again.
        let wrong = minimized || !is_laid(target, page, own);
        if (wrong || (left && self.cycles.is_free(Instant::now())))
            && docked.corrected.elapsed() >= CORRECT
        {
            docked.corrected = Instant::now();
            let extended = extended_style(target);
            let button = left || on_taskbar(extended);
            let unseen = minimized || (button && self.cycles.may(Instant::now()));
            docked.button = button && !unseen;
            let had_keyboard = window::front_as(target) == target;
            let say = || {
                format!(
                    "window {target:#x} is put right: minimized {minimized}, taskbar button {button}, hidden for it {unseen}, style {:#x}, extended {extended:#x}, at {:?}, wanted {page:?}",
                    style(target),
                    window::rect(target),
                )
            };
            if button {
                diagnostics::unexpected(Kind::Spotifast, say);
            } else {
                diagnostics::note(Kind::Spotifast, say);
            }
            lay(target, page, own, unseen, left);
            // Hidden, it lost the keyboard.
            if unseen && had_keyboard && !minimized {
                window::bring_forward(target);
                order_below(target, own);
            }
        }
        if (down && on_page)
            || docked
                .keyboard_of
                .is_some_and(|(_, since)| since.elapsed() > SETTLE)
        {
            docked.keyboard_of = None;
        }
        if let Some((before, _)) = docked.keyboard_of
            && window::front_as(target) == target
        {
            window::bring_forward(before);
        }
        if click {
            self.give_keyboard();
        }
        let keyboard = window::front_as(target) == target;
        if keyboard && is_above(target, own) {
            order_below(target, own);
        }
        self.tell(|status| {
            status.over = on_page || (down && status.over);
            status.keyboard = keyboard;
        });
    }
}

/// Whether a window that was put away was asked for outside Tiddy: it is
/// `seen`, or it is in `front` and did not merely keep the keyboard when it
/// was hidden. Spotifast only asks for the front when its own icon is used,
/// since it believes its window is visible.
fn was_asked_for(seen: bool, front: bool, kept_keyboard: bool) -> bool {
    seen || (front && !kept_keyboard)
}

/// Spotifast's main window, if it has one: the one Tiddy has hidden, or one
/// on the desktop, minimized or not.
fn find() -> Option<isize> {
    let on_desktop = find_on_desktop();
    on_desktop.or_else(|| held_window().filter(|&held| window::class_name(held) == CLASS))
}

/// The window Tiddy has, as long as it is the same one.
fn held_window() -> Option<isize> {
    let held = held().as_ref()?.0;
    (window::exists(held.window) && window::process_id(held.window) == held.process)
        .then_some(held.window)
}

fn find_on_desktop() -> Option<isize> {
    window::top_level().into_iter().find(|&candidate| {
        window::is_visible(candidate)
            && window::class_name(candidate) == CLASS
            // SAFETY: GetWindow accepts any handle.
            && !unsafe { GetWindow(window::handle(candidate), GW_OWNER) }.is_ok_and(|owner| !owner.is_invalid())
            && spotifast::is_program(&window::program_of(window::process_id(candidate)))
            && placement(candidate).is_some_and(|placed| {
                let place = Rect::from_win32(placed.rcNormalPosition);
                place.width() >= SMALLEST.0 && place.height() >= SMALLEST.1
            })
    })
}

fn placement(target: isize) -> Option<WINDOWPLACEMENT> {
    let mut placed = WINDOWPLACEMENT {
        length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    // SAFETY: a local the call writes to, with its size filled in.
    unsafe { GetWindowPlacement(window::handle(target), &mut placed) }.ok()?;
    Some(placed)
}

fn is_minimized(target: isize) -> bool {
    // SAFETY: IsIconic accepts any handle.
    unsafe { IsIconic(window::handle(target)) }.as_bool()
}

fn style(target: isize) -> u32 {
    // SAFETY: reads a number that belongs to the window.
    unsafe { GetWindowLongPtrW(window::handle(target), GWL_STYLE) as u32 }
}

fn extended_style(target: isize) -> u32 {
    // SAFETY: as above.
    unsafe { GetWindowLongPtrW(window::handle(target), GWL_EXSTYLE) as u32 }
}

fn set_styles(target: isize, plain: u32, extended: u32) {
    let hwnd = window::handle(target);
    // SAFETY: writes numbers that belong to the window; Windows refuses if
    // it is gone.
    unsafe {
        if style(target) != plain {
            SetWindowLongPtrW(hwnd, GWL_STYLE, plain as i32 as isize);
        }
        if extended_style(target) != extended {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, extended as i32 as isize);
        }
    }
}

/// What the window is like now, before it is moved into the panel.
fn look(target: isize) -> Option<Held> {
    let placed = placement(target)?;
    let to_maximized = placed.flags.contains(WPF_RESTORETOMAXIMIZED) && is_minimized(target);
    Some(Held {
        window: target,
        process: window::process_id(target),
        frame: style(target) & WS_OVERLAPPEDWINDOW.0,
        extended: extended_style(target) & CHANGED,
        place: Rect::from_win32(placed.rcNormalPosition),
        maximized: to_maximized || placed.showCmd == SW_SHOWMAXIMIZED.0 as u32,
        given_back: false,
    })
}

/// Notes what is to be given back, here and in a file.
fn hold(held: Held, data_dir: &Path) {
    if held_window() != Some(held.window) {
        give_back(true);
    }
    let mut place = self::held();
    if ENDING.load(Ordering::Acquire) {
        return;
    }
    window::set_guest(window::Guest::Spotifast, held.window);
    let kept = crate::store::save(data_dir, RECORD, &Some(held)).is_ok();
    *place = Some((held, kept.then(|| data_dir.join(RECORD))));
}

/// Whether the window lies on `page` as Tiddy laid it, with nothing of
/// Tiddy's over it but the window with the hole.
fn is_laid(target: isize, page: Rect, own: isize) -> bool {
    // SAFETY: GetWindow accepts any handle.
    let blur =
        unsafe { GetWindow(window::handle(own), GW_OWNER) }.map_or(0, |owner| owner.0 as isize);
    window::rect(target) == Some(page)
        && style(target) & WS_CAPTION.0 == 0
        && extended_style(target) & (CHANGED | WS_EX_TOPMOST.0) == IN_PANEL | WS_EX_TOPMOST.0
        && (blur == 0 || !is_above(blur, target))
}

/// Lays the window on `page` without its frame, just below Tiddy's window,
/// which has a hole there. It never gets the keyboard by this, and a click
/// on it does not give it the keyboard either. With `unseen` it is out of
/// sight until it is in place, and a button it has on the taskbar goes, even
/// one `left` there from before its styles were last put right. Returns whether it was laid: not any more once Tiddy is closing.
fn lay(target: isize, page: Rect, own: isize, unseen: bool, left: bool) -> bool {
    let _place = held();
    if ENDING.load(Ordering::Acquire) {
        return false;
    }
    let hwnd = window::handle(target);
    // SAFETY: plain calls on a window that may close at any time, which
    // makes them fail harmlessly.
    unsafe {
        // Before the styles: a taskbar is told that a window went only if it
        // was one with a button when it was hidden.
        if unseen {
            if left {
                let with_button = (extended_style(target) & !CHANGED) | WS_EX_APPWINDOW.0;
                set_styles(target, style(target), with_button);
            }
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
        set_styles(
            target,
            style(target) & !WS_OVERLAPPEDWINDOW.0,
            (extended_style(target) & !CHANGED) | IN_PANEL,
        );
        if unseen && let Some(mut placed) = placement(target) {
            // Neither minimized nor maximized any more.
            placed.flags = Default::default();
            placed.showCmd = SW_SHOWNOACTIVATE.0 as u32;
            placed.rcNormalPosition = page.win32();
            let _ = SetWindowPlacement(hwnd, &placed);
        }
        // Windows can accept the request to keep it on top and still not do
        // so, which leaves it beneath Tiddy's blur, out of sight. Asked not
        // to first, it does.
        if extended_style(target) & WS_EX_TOPMOST.0 == 0 {
            let still = SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOOWNERZORDER;
            let _ = SetWindowPos(hwnd, Some(HWND_NOTOPMOST), 0, 0, 0, 0, still);
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, still);
        }
        let _ = SetWindowPos(
            hwnd,
            Some(window::handle(own)),
            page.left,
            page.top,
            page.width(),
            page.height(),
            SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_SHOWWINDOW,
        );
    }
    true
}

fn order_below(target: isize, own: isize) {
    // SAFETY: changes only the order of windows.
    unsafe {
        let _ = SetWindowPos(
            window::handle(target),
            Some(window::handle(own)),
            0,
            0,
            0,
            0,
            SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
        );
    }
}

/// Lets go of a window that was put away and has its frame and place again,
/// and shows it if `show`.
fn let_go(show: bool) {
    let mut place = held();
    if ENDING.load(Ordering::Acquire) {
        return;
    }
    let Some((held, record)) = place.take() else {
        return;
    };
    window::set_guest(window::Guest::Spotifast, 0);
    if show {
        let how = if held.maximized {
            SW_SHOWMAXIMIZED
        } else {
            SW_SHOWNOACTIVATE
        };
        // SAFETY: a plain call on a window that may close at any time.
        unsafe {
            let _ = ShowWindow(window::handle(held.window), how);
        }
    }
    if let Some(record) = record {
        let _ = std::fs::remove_file(record);
    }
}

/// Gives the window its frame and its place on the desktop back and lets go
/// of it, minimized, or hidden without `minimize`.
fn give_back(minimize: bool) {
    give_back_from(held(), minimize);
}

/// Keeps the lock to the end, so that Tiddy cannot end halfway through.
fn give_back_from(mut place: MutexGuard<'static, Record>, minimize: bool) {
    let Some((held, record)) = place.take() else {
        return;
    };
    window::set_guest(window::Guest::Spotifast, 0);
    if restore(held, minimize)
        && let Some(record) = record
    {
        let _ = std::fs::remove_file(record);
    }
}

/// Gives the window back as Tiddy closes: minimized, with a button on the
/// taskbar, since without Tiddy it has nowhere else to be found. The record
/// stays, so that the next Tiddy knows whose doing that is.
fn give_back_for_now(mut place: MutexGuard<'static, Record>) {
    let Some((held, record)) = place.take() else {
        return;
    };
    // One that does not answer is still as it was, and so is its record.
    if !restore(held, true) {
        return;
    }
    let Some(record) = record else {
        return;
    };
    let given_back = Held {
        given_back: true,
        ..held
    };
    let kept = is_there(held)
        && record
            .parent()
            .is_some_and(|dir| crate::store::save(dir, RECORD, &Some(given_back)).is_ok());
    if !kept {
        let _ = std::fs::remove_file(record);
    }
}

/// Whether the window there now is the one that was noted.
fn is_there(held: Held) -> bool {
    window::exists(held.window)
        && window::process_id(held.window) == held.process
        && window::class_name(held.window) == CLASS
}

/// Returns whether there is nothing left to do for the window.
fn restore(held: Held, minimize: bool) -> bool {
    let target = held.window;
    if !is_there(held) {
        return true;
    }
    let hwnd = window::handle(target);
    let still: SET_WINDOW_POS_FLAGS = SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOOWNERZORDER;
    // SAFETY: plain calls on a window that may close at any time.
    unsafe {
        // A window that does not answer would hold up Tiddy's own end.
        if IsHungAppWindow(hwnd).as_bool() {
            return false;
        }
        // First what decides about its button: if a taskbar has one after
        // all, it is told of the window's going only as long as the window is
        // one that has a button.
        set_styles(
            target,
            style(target),
            (extended_style(target) & !CHANGED) | held.extended,
        );
        let _ = ShowWindow(hwnd, SW_HIDE);
        let _ = SetWindowPos(hwnd, Some(HWND_NOTOPMOST), 0, 0, 0, 0, still);
        set_styles(
            target,
            (style(target) & !WS_OVERLAPPEDWINDOW.0) | held.frame,
            extended_style(target),
        );
        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            still | SWP_FRAMECHANGED | SWP_NOZORDER,
        );
        if let Some(mut placed) = placement(target) {
            placed.flags = if held.maximized {
                WPF_RESTORETOMAXIMIZED
            } else {
                Default::default()
            };
            placed.showCmd = if minimize {
                SW_SHOWMINNOACTIVE.0
            } else {
                SW_HIDE.0
            } as u32;
            placed.rcNormalPosition = held.place.win32();
            let _ = SetWindowPlacement(hwnd, &placed);
        }
    }
    true
}

/// Puts the window back as Tiddy closes, from any thread.
pub fn on_exit() {
    ENDING.store(true, Ordering::Release);
    // A window that does not answer may hold up the thread that moves it. What
    // it was like is in the file then, for the next start.
    if let Some(place) = lock_within(&HELD, LAST_WAIT) {
        give_back_for_now(place);
    }
}

/// Sleeps in a thread of its own until a window of Spotifast's is shown or
/// brought to the front. Ends when dropped.
struct Watch {
    thread: u32,
}

thread_local! {
    static STIRRED: std::cell::RefCell<Option<Sender<Command>>> =
        const { std::cell::RefCell::new(None) };
}

impl Watch {
    fn start(process: u32, stirred: Sender<Command>) -> Option<Self> {
        use windows::Win32::System::Threading::GetCurrentThreadId;
        use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent};
        use windows::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, EVENT_OBJECT_SHOW, EVENT_SYSTEM_FOREGROUND, GetMessageW, MSG,
            PM_NOREMOVE, PeekMessageW, WINEVENT_OUTOFCONTEXT,
        };
        let (ready, started) = channel();
        std::thread::Builder::new()
            .name("tiddy-spotifast-watch".to_owned())
            .spawn(move || {
                STIRRED.set(Some(stirred));
                let mut message = MSG::default();
                // SAFETY: hooks for one other process that report to this
                // thread, which serves its messages until it is told to quit
                // and takes the hooks out again.
                unsafe {
                    // Makes the queue the request to quit is put in.
                    let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
                    let hooks = [EVENT_SYSTEM_FOREGROUND, EVENT_OBJECT_SHOW].map(|event| {
                        SetWinEventHook(
                            event,
                            event,
                            None,
                            Some(on_stir),
                            process,
                            0,
                            WINEVENT_OUTOFCONTEXT,
                        )
                    });
                    let _ = ready.send(GetCurrentThreadId());
                    while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                        DispatchMessageW(&message);
                    }
                    for hook in hooks.into_iter().filter(|hook| !hook.is_invalid()) {
                        let _ = UnhookWinEvent(hook);
                    }
                }
            })
            .ok()?;
        Some(Self {
            thread: started.recv().ok()?,
        })
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_QUIT};
        // SAFETY: the thread waits for exactly this and does not end before.
        unsafe {
            let _ = PostThreadMessageW(self.thread, WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }
}

unsafe extern "system" fn on_stir(
    _hook: windows::Win32::UI::Accessibility::HWINEVENTHOOK,
    _event: u32,
    _window: windows::Win32::Foundation::HWND,
    object: i32,
    _child: i32,
    _thread: u32,
    _time: u32,
) {
    // Only windows themselves, not the parts of one.
    if object == 0 {
        STIRRED.with_borrow(|stirred| {
            if let Some(stirred) = stirred {
                let _ = stirred.send(Command::Stirred);
            }
        });
    }
}

/// The game has to be clicked, since Windows did not let Tiddy give it the
/// keyboard back.
fn ask_for_a_click(own: isize, to: isize) {
    let near = window::rect(own).unwrap_or_default();
    let display = crate::peek::browser::displays()
        .into_iter()
        .find(|display| !display.rect.intersect(near).is_empty());
    if let Some(display) = display {
        // The notice needs a thread that serves its window while it is up.
        std::thread::spawn(move || {
            overlay::notice_to_its_end(
                display.rect,
                "Click the game to continue",
                display.scale,
                to,
            );
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_record_survives_the_way_to_the_file_and_back() {
        let dir = tempfile::tempdir().unwrap();
        let held = Held {
            window: 77,
            process: 5,
            frame: WS_OVERLAPPEDWINDOW.0,
            extended: WS_EX_APPWINDOW.0,
            place: Rect::from_size(-1200, 40, 1256, 839),
            maximized: true,
            given_back: true,
        };
        crate::store::save(dir.path(), RECORD, &Some(held)).unwrap();
        assert_eq!(
            crate::store::load::<Option<Held>>(dir.path(), RECORD),
            Some(held)
        );
    }

    fn a_window(frame: u32, extended: u32) -> Held {
        Held {
            window: 7,
            process: 8,
            frame,
            extended,
            place: Rect::from_size(10, 20, 900, 700),
            maximized: false,
            given_back: false,
        }
    }

    #[test]
    fn the_look_in_the_panel_is_never_taken_for_the_owners() {
        let own = a_window(WS_OVERLAPPEDWINDOW.0, WS_EX_APPWINDOW.0);
        let in_panel = Held {
            place: Rect::from_size(400, 60, 800, 500),
            ..a_window(0, IN_PANEL)
        };
        // Noted before: that counts, with the place the window had.
        assert_eq!(in_panel.or_before(Some(own)), own);
        // Not noted, or for another window: an ordinary one.
        for before in [None, Some(Held { window: 9, ..own })] {
            let given_back = in_panel.or_before(before);
            assert_eq!(given_back.frame, WS_OVERLAPPEDWINDOW.0);
            assert_eq!(given_back.extended, WS_EX_APPWINDOW.0);
            assert_eq!(given_back.window, 7);
        }
        // The owner's own changes are kept.
        let changed = Held {
            maximized: true,
            ..own
        };
        assert_eq!(changed.or_before(Some(own)), changed);
    }

    #[test]
    fn a_style_with_a_button_on_the_taskbar_is_known() {
        assert!(!on_taskbar(IN_PANEL));
        assert!(!on_taskbar(IN_PANEL | WS_EX_TOPMOST.0));
        // As its toolkit writes it, and as an ordinary window has it.
        assert!(on_taskbar(WS_EX_APPWINDOW.0));
        assert!(on_taskbar(IN_PANEL | WS_EX_APPWINDOW.0));
        assert!(on_taskbar(0));
    }

    #[test]
    fn hiding_it_for_the_taskbar_has_a_limit() {
        let mut cycles = Cycles::default();
        let start = Instant::now();
        let done = (0..10_000)
            .filter(|&tick| cycles.may(start + CORRECT * tick))
            .count();
        // 1500 seconds, 60 at a time.
        assert_eq!(done, 25 * CYCLES);
        assert!(cycles.0.len() <= CYCLES);
    }

    #[test]
    fn a_lock_that_is_taken_is_not_waited_for_for_ever() {
        let mutex = Mutex::new(1);
        let taken = mutex.lock().unwrap();
        assert!(lock_within(&mutex, Duration::from_millis(20)).is_none());
        drop(taken);
        assert_eq!(*lock_within(&mutex, Duration::ZERO).unwrap(), 1);
    }

    /// What the shell is told about a window, which is what puts its button
    /// on the taskbar and takes it off, and what Spotifast's toolkit does to a
    /// window in the panel. Needs a desktop: shows two small windows on the
    /// display to the left for a moment, and never takes the keyboard.
    #[test]
    #[ignore = "shows windows for a moment"]
    fn the_taskbar_is_told_when_a_button_has_to_go() {
        use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, MSG, PM_REMOVE,
            PeekMessageW, RegisterClassW, RegisterShellHookWindow, RegisterWindowMessageW,
            SW_SHOWNA, WNDCLASSW, WS_POPUP, WS_VISIBLE,
        };
        use windows::core::{PCWSTR, w};
        const GONE: usize = 2;
        const MADE: usize = 1;
        unsafe extern "system" fn plain(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
            // SAFETY: passes on what Windows gave.
            unsafe { DefWindowProcW(h, m, w, l) }
        }
        fn told(message: u32, target: isize) -> Vec<usize> {
            std::thread::sleep(Duration::from_millis(150));
            let (mut seen, mut next) = (Vec::new(), MSG::default());
            // SAFETY: serves this thread's own messages.
            while unsafe { PeekMessageW(&mut next, None, 0, 0, PM_REMOVE) }.as_bool() {
                if next.message == message && next.lParam.0 == target {
                    seen.push(next.wParam.0 & 0x7fff);
                }
                unsafe { DispatchMessageW(&next) };
            }
            seen
        }
        let page = Rect::from_size(-1800, 80, 320, 200);
        // SAFETY: windows of this thread's own, destroyed at the end.
        unsafe {
            let class = WNDCLASSW {
                lpfnWndProc: Some(plain),
                lpszClassName: w!("Window Class"),
                ..Default::default()
            };
            // The other test may have made it already.
            RegisterClassW(&class);
            let make = |extended, style, parent| {
                CreateWindowExW(
                    extended,
                    w!("Window Class"),
                    PCWSTR::null(),
                    style,
                    page.left,
                    page.top,
                    page.width(),
                    page.height(),
                    parent,
                    None,
                    None,
                    None,
                )
                .unwrap()
            };
            let listener = make(Default::default(), WS_POPUP, None);
            assert!(RegisterShellHookWindow(listener).as_bool());
            let shell = RegisterWindowMessageW(w!("SHELLHOOK"));
            let own = make(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
                WS_POPUP | WS_VISIBLE,
                None,
            );
            let window = make(WS_EX_APPWINDOW, WS_OVERLAPPEDWINDOW, None);
            let _ = ShowWindow(window, SW_SHOWNA);
            let (own_raw, target) = (own.0 as isize, window.0 as isize);
            assert!(told(shell, target).contains(&MADE), "no taskbar was told");
            let held = look(target).unwrap();

            // Into the panel: the button goes.
            assert!(lay(target, page, own_raw, true, false));
            let news = told(shell, target);
            assert_eq!(news.last(), Some(&GONE), "{news:?}");
            assert!(is_laid(target, page, own_raw));

            // The toolkit writes its styles anew.
            let rewrite = || {
                set_styles(
                    target,
                    style(target) | WS_OVERLAPPEDWINDOW.0,
                    (extended_style(target) & !CHANGED) | WS_EX_APPWINDOW.0,
                );
            };
            rewrite();
            let before = told(shell, target);
            // As it was put right before: nobody hears that the button is to
            // go.
            lay(target, page, own_raw, false, false);
            let quiet = told(shell, target);
            println!("after the rewrite {before:?}, put right without hiding {quiet:?}");
            assert!(!quiet.contains(&GONE), "{quiet:?}");

            // The button that was left goes later.
            lay(target, page, own_raw, true, true);
            let news = told(shell, target);
            assert_eq!(news.last(), Some(&GONE), "{news:?}");
            assert!(is_laid(target, page, own_raw));

            rewrite();
            told(shell, target);
            assert!(on_taskbar(extended_style(target)));
            lay(target, page, own_raw, true, false);
            let news = told(shell, target);
            assert_eq!(news.last(), Some(&GONE), "{news:?}");
            assert!(is_laid(target, page, own_raw));

            // Put away, with a button left behind on the taskbar.
            assert!(restore(held, false));
            let news = told(shell, target);
            assert_eq!(news.last(), Some(&GONE), "{news:?}");
            assert!(!window::is_visible(target));
            assert_eq!(style(target) & WS_OVERLAPPEDWINDOW.0, held.frame);
            assert_eq!(extended_style(target) & CHANGED, held.extended);

            for each in [window, own, listener] {
                let _ = DestroyWindow(each);
            }
        }
    }

    /// A window that was put away and is shown by its own program is an
    /// ordinary one again, which Tiddy's end leaves alone.
    #[test]
    #[ignore = "shows a window for a moment"]
    fn a_window_opened_outside_tiddy_is_let_go() {
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, SW_SHOWNA, WNDCLASSW,
        };
        use windows::core::{PCWSTR, w};
        unsafe extern "system" fn plain(
            h: windows::Win32::Foundation::HWND,
            m: u32,
            w: windows::Win32::Foundation::WPARAM,
            l: windows::Win32::Foundation::LPARAM,
        ) -> windows::Win32::Foundation::LRESULT {
            // SAFETY: passes on what Windows gave.
            unsafe { DefWindowProcW(h, m, w, l) }
        }
        let class = WNDCLASSW {
            lpfnWndProc: Some(plain),
            lpszClassName: w!("Window Class"),
            ..Default::default()
        };
        // SAFETY: a window of this thread's own, destroyed at the end.
        let window = unsafe {
            RegisterClassW(&class);
            CreateWindowExW(
                WS_EX_APPWINDOW,
                w!("Window Class"),
                PCWSTR::null(),
                WS_OVERLAPPEDWINDOW,
                -1800,
                80,
                320,
                200,
                None,
                None,
                None,
                None,
            )
        }
        .unwrap();
        let target = window.0 as isize;
        // SAFETY: as above.
        let _ = unsafe { ShowWindow(window, SW_SHOWNA) };
        let dir = tempfile::tempdir().unwrap();
        hold(look(target).unwrap(), dir.path());
        assert!(dir.path().join(RECORD).exists());
        let mut worker = a_worker(dir.path());
        worker.put_away();
        assert!(!worker.unfinished && worker.watch.is_some());
        assert!(!window::is_visible(target));
        // Nothing happened to it yet.
        worker.stirred();
        assert_eq!(held_window(), Some(target));

        // SAFETY: as above.
        let _ = unsafe { ShowWindow(window, SW_SHOWNA) };
        let stirred = worker.receiver.recv_timeout(Duration::from_secs(2));
        assert!(matches!(stirred, Ok(Command::Stirred)));
        worker.stirred();
        assert_eq!(held_window(), None);
        assert!(worker.watch.is_none() && !dir.path().join(RECORD).exists());
        assert!(window::is_visible(target) && on_taskbar(extended_style(target)));
        // SAFETY: as above.
        let _ = unsafe { DestroyWindow(window) };
    }

    #[test]
    fn a_record_of_a_window_that_is_gone_is_thrown_away() {
        let dir = tempfile::tempdir().unwrap();
        crate::store::save(dir.path(), RECORD, &Some(Held::default())).unwrap();
        a_worker(dir.path()).resume();
        assert!(!dir.path().join(RECORD).exists());
        // Nothing to do, and nothing made.
        assert!(Service::resume(egui::Context::default(), 0, dir.path().to_owned()).is_none());
        a_worker(dir.path()).resume();
        assert!(!dir.path().join(RECORD).exists());
    }

    fn a_worker(data_dir: &Path) -> Worker {
        let (sender, receiver) = channel();
        Worker {
            ctx: egui::Context::default(),
            own: 0,
            data_dir: data_dir.to_owned(),
            status: Arc::default(),
            receiver,
            next: None,
            postponed: None,
            docked: None,
            stirred: sender,
            watch: None,
            unfinished: false,
            kept_keyboard: false,
            cycles: Cycles::default(),
        }
    }

    #[test]
    fn keeping_the_keyboard_while_hidden_is_no_wish_to_see_it() {
        assert!(!was_asked_for(false, false, false));
        // Hidden while it had the keyboard, and nothing else took it.
        assert!(!was_asked_for(false, true, true));
        // Its own icon, or the window itself.
        assert!(was_asked_for(false, true, false));
        assert!(was_asked_for(true, false, false));
        assert!(was_asked_for(true, true, true));
    }

    #[test]
    fn a_window_the_owner_opened_since_is_not_taken_back() {
        let ordinary = Found {
            seen: true,
            minimized: false,
            frame: WS_OVERLAPPEDWINDOW.0,
            extended: WS_EX_APPWINDOW.0,
        };
        let minimized = Found {
            minimized: true,
            ..ordinary
        };
        let hidden = Found {
            seen: false,
            ..ordinary
        };
        let in_panel = Found {
            frame: 0,
            extended: IN_PANEL | WS_EX_TOPMOST.0,
            ..ordinary
        };
        let rewritten = Found {
            frame: 0,
            ..ordinary
        };

        // Tiddy closed and gave it back.
        let ended = Held {
            given_back: true,
            ..a_window(WS_OVERLAPPEDWINDOW.0, WS_EX_APPWINDOW.0)
        };
        assert!(minimized.is_as_left(ended));
        assert!(!ordinary.is_as_left(ended));
        assert!(!hidden.is_as_left(ended));

        // Tiddy was ended by force.
        let killed = Held {
            given_back: false,
            ..ended
        };
        for left in [hidden, in_panel, rewritten] {
            assert!(left.is_as_left(killed), "{left:?}");
        }
        assert!(!ordinary.is_as_left(killed));
        assert!(!minimized.is_as_left(killed));
        // One that never had a frame tells nothing by not having one.
        let bare = Held { frame: 0, ..killed };
        assert!(!rewritten.is_as_left(bare));
    }

    /// Tiddy closes and starts again, or is ended by force and starts again:
    /// the window must not be left on the taskbar, unless its owner opened it.
    #[test]
    #[ignore = "shows a window for a moment"]
    fn a_restart_does_not_leave_a_button_on_the_taskbar() {
        use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, SW_RESTORE, SW_SHOWNA,
            WNDCLASSW,
        };
        use windows::core::{PCWSTR, w};
        unsafe extern "system" fn plain(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
            // SAFETY: passes on what Windows gave.
            unsafe { DefWindowProcW(h, m, w, l) }
        }
        let class = WNDCLASSW {
            lpfnWndProc: Some(plain),
            lpszClassName: w!("Window Class"),
            ..Default::default()
        };
        // SAFETY: a window of this thread's own, destroyed at the end.
        let window = unsafe {
            RegisterClassW(&class);
            CreateWindowExW(
                WS_EX_APPWINDOW,
                w!("Window Class"),
                PCWSTR::null(),
                WS_OVERLAPPEDWINDOW,
                -1800,
                80,
                320,
                200,
                None,
                None,
                None,
                None,
            )
        }
        .unwrap();
        let target = window.0 as isize;
        let show = |how| {
            // SAFETY: as above.
            let _ = unsafe { ShowWindow(window, how) };
        };
        show(SW_SHOWNA);
        let dir = tempfile::tempdir().unwrap();
        let record = dir.path().join(RECORD);
        let owners = look(target).unwrap();
        hold(owners, dir.path());
        let mut worker = a_worker(dir.path());
        worker.put_away();
        assert!(!window::is_visible(target));

        // Tiddy closes: the window can be reached without it.
        give_back_for_now(held());
        assert_eq!(held_window(), None);
        assert!(window::is_visible(target) && is_minimized(target));
        assert!(on_taskbar(extended_style(target)));

        // It starts again.
        let mut worker = a_worker(dir.path());
        worker.resume();
        assert!(!window::is_visible(target), "left on the taskbar");
        assert_eq!(held_window(), Some(target));
        assert!(worker.watch.is_some() && record.exists());
        let noted = crate::store::load::<Option<Held>>(dir.path(), RECORD);
        assert_eq!(noted, Some(owners));

        // Opened outside Tiddy, it is an ordinary window, and not a minimized
        // one either.
        show(SW_SHOWNA);
        worker.stirred();
        assert_eq!(held_window(), None);
        assert!(window::is_visible(target) && !is_minimized(target));
        assert_eq!(
            placement(target).map(|p| Rect::from_win32(p.rcNormalPosition)),
            Some(owners.place)
        );
        assert!(!record.exists());

        // Ended by force with the window in the panel, and started again.
        hold(owners, dir.path());
        assert!(lay(
            target,
            Rect::from_size(-1700, 100, 300, 180),
            0,
            true,
            false
        ));
        held().take();
        let mut worker = a_worker(dir.path());
        worker.resume();
        assert!(!window::is_visible(target), "left after a forced end");
        assert_eq!(held_window(), Some(target));
        assert_eq!(style(target) & WS_OVERLAPPEDWINDOW.0, owners.frame);
        assert_eq!(extended_style(target) & CHANGED, owners.extended);

        // Tiddy closes, and the owner opens the window before it is back.
        give_back_for_now(held());
        show(SW_RESTORE);
        let mut worker = a_worker(dir.path());
        worker.resume();
        assert!(window::is_visible(target) && !is_minimized(target));
        assert_eq!(held_window(), None);
        assert!(!record.exists());

        // SAFETY: as above.
        let _ = unsafe { DestroyWindow(window) };
    }
}
