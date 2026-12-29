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
//! One thread does the moving, since a window that does not answer can hold
//! up whoever moves it. The thread is made when the tab is first opened,
//! waits without waking while the window is not in the panel, and looks at
//! the pointer and the window every few hundredths of a second while it is.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui;
use serde::{Deserialize, Serialize};
use windows::Win32::UI::WindowsAndMessaging::{
    GW_OWNER, GWL_EXSTYLE, GWL_STYLE, GetCursorPos, GetWindow, GetWindowLongPtrW,
    GetWindowPlacement, HWND_NOTOPMOST, HWND_TOPMOST, IsHungAppWindow, IsIconic,
    SET_WINDOW_POS_FLAGS, SW_HIDE, SW_SHOWMINNOACTIVE, SW_SHOWNOACTIVATE, SWP_FRAMECHANGED,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW,
    SetWindowLongPtrW, SetWindowPlacement, SetWindowPos, ShowWindow, WINDOWPLACEMENT,
    WPF_RESTORETOMAXIMIZED, WS_CAPTION, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_OVERLAPPEDWINDOW,
};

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
/// Remembers what the window was like while Tiddy has it, so a Tiddy that
/// ended unexpectedly can give it back at the next start.
const RECORD: &str = "spotifast-window.json";

/// The bits of its extended style that Tiddy changes: whether a click gives
/// it the keyboard, and whether it has a button on the taskbar.
const CHANGED: u32 = WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0 | WS_EX_APPWINDOW.0;
/// Those bits while it is in the panel.
const IN_PANEL: u32 = WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0;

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
}

/// The window Tiddy has, in the panel or hidden, for putting it back as
/// Tiddy closes.
static HELD: Mutex<Option<(Held, Option<PathBuf>)>> = Mutex::new(None);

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
}

/// The thread, from the interface's side. It ends when this is dropped.
pub struct Service {
    sender: Sender<Command>,
    status: Arc<Mutex<Status>>,
}

impl Service {
    /// `own` is Tiddy's window; `ctx` is woken whenever the status changes.
    pub fn start(ctx: egui::Context, own: isize, data_dir: PathBuf) -> Option<Self> {
        let (sender, receiver) = channel();
        let status = Arc::new(Mutex::new(Status::default()));
        let shared = Arc::clone(&status);
        std::thread::Builder::new()
            .name("tiddy-spotifast".to_owned())
            .spawn(move || {
                Worker {
                    ctx,
                    own,
                    data_dir,
                    status: shared,
                    receiver,
                    next: None,
                    postponed: None,
                    docked: None,
                }
                .run();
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

/// The window while it is in the panel.
struct Docked {
    window: isize,
    page: Rect,
    button_down: bool,
    corrected: Instant,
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
                    Ok(command) => command,
                    Err(RecvTimeoutError::Timeout) => Command::Show { page, shortcut },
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
            }
        }
        self.park(0);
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
                let Some(held) = look(target) else {
                    return self.refuse("Spotifast's window could not be moved");
                };
                hold(held, &self.data_dir);
            }
        }
        lay(target, page, self.own, new);
        self.docked = Some(Docked {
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
                Ok(Command::Keyboard) => {}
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
        put_away();
        self.tell(|status| *status = Status::default());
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
        if (minimized || !is_laid(target, page, own)) && docked.corrected.elapsed() >= CORRECT {
            docked.corrected = Instant::now();
            lay(target, page, own, minimized);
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

/// Spotifast's main window, if it has one: the one Tiddy has hidden, or one
/// on the desktop, minimized or not.
fn find() -> Option<isize> {
    let on_desktop = find_on_desktop();
    on_desktop.or_else(|| held_window().filter(|&held| window::class_name(held) == CLASS))
}

/// The window Tiddy has, as long as it is the same one.
fn held_window() -> Option<isize> {
    let held = HELD.lock().ok()?.as_ref()?.0;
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
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWMAXIMIZED;
    let placed = placement(target)?;
    let to_maximized = placed.flags.contains(WPF_RESTORETOMAXIMIZED) && is_minimized(target);
    Some(Held {
        window: target,
        process: window::process_id(target),
        frame: style(target) & WS_OVERLAPPEDWINDOW.0,
        extended: extended_style(target) & CHANGED,
        place: Rect::from_win32(placed.rcNormalPosition),
        maximized: to_maximized || placed.showCmd == SW_SHOWMAXIMIZED.0 as u32,
    })
}

/// Notes what is to be given back, here and in a file.
fn hold(held: Held, data_dir: &Path) {
    if held_window() != Some(held.window) {
        give_back(true);
    }
    let kept = crate::store::save(data_dir, RECORD, &Some(held)).is_ok();
    if let Ok(mut place) = HELD.lock() {
        *place = Some((held, kept.then(|| data_dir.join(RECORD))));
    }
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
/// sight until it is in place.
fn lay(target: isize, page: Rect, own: isize, unseen: bool) {
    let hwnd = window::handle(target);
    // SAFETY: plain calls on a window that may close at any time, which
    // makes them fail harmlessly.
    unsafe {
        if unseen {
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

/// Hides the window, already with the frame and the place it had, so it is
/// an ordinary one if Spotifast itself shows it again. Tiddy still has it.
fn put_away() {
    if let Ok(place) = HELD.lock()
        && let Some((held, _)) = place.as_ref()
    {
        restore(*held, false);
    }
}

/// Gives the window its frame and its place on the desktop back and lets go
/// of it, minimized, or hidden without `minimize`.
fn give_back(minimize: bool) {
    // Kept locked to the end, so that Tiddy cannot end halfway through.
    let Ok(mut place) = HELD.lock() else {
        return;
    };
    let Some((held, record)) = place.take() else {
        return;
    };
    if restore(held, minimize)
        && let Some(record) = record
    {
        let _ = std::fs::remove_file(record);
    }
}

/// Returns whether there is nothing left to do for the window.
fn restore(held: Held, minimize: bool) -> bool {
    let target = held.window;
    if !window::exists(target)
        || window::process_id(target) != held.process
        || window::class_name(target) != CLASS
    {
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
        let _ = ShowWindow(hwnd, SW_HIDE);
        let _ = SetWindowPos(hwnd, Some(HWND_NOTOPMOST), 0, 0, 0, 0, still);
        set_styles(
            target,
            (style(target) & !WS_OVERLAPPEDWINDOW.0) | held.frame,
            (extended_style(target) & !CHANGED) | held.extended,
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

/// Puts the window back at the start, if Tiddy ended with it in the panel.
pub fn restore_after_crash(data_dir: &Path) {
    let record = data_dir.join(RECORD);
    if !record.exists() {
        return;
    }
    if let Some(held) = crate::store::load::<Option<Held>>(data_dir, RECORD)
        && !restore(held, true)
    {
        return;
    }
    let _ = std::fs::remove_file(record);
}

/// Puts the window back as Tiddy closes, from any thread.
pub fn on_exit() {
    give_back(true);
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
        };
        crate::store::save(dir.path(), RECORD, &Some(held)).unwrap();
        assert_eq!(
            crate::store::load::<Option<Held>>(dir.path(), RECORD),
            Some(held)
        );
    }

    #[test]
    fn a_record_of_a_window_that_is_gone_is_thrown_away() {
        let dir = tempfile::tempdir().unwrap();
        crate::store::save(dir.path(), RECORD, &Some(Held::default())).unwrap();
        restore_after_crash(dir.path());
        assert!(!dir.path().join(RECORD).exists());
        // Nothing to do, and nothing made.
        restore_after_crash(dir.path());
        assert!(!dir.path().join(RECORD).exists());
    }
}
