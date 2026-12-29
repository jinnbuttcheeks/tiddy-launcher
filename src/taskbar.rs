//! Hiding and showing the Windows taskbar.
//!
//! Hiding does three things:
//!
//! 1. It turns on Windows' own auto-hide, so windows get the taskbar's space.
//! 2. It hides the taskbar's window on every display, so the taskbar does not
//!    slide out when the pointer touches the edge.
//! 3. It puts an invisible one-pixel "guard" window along the bottom of every
//!    display other than the primary one, and moves them when the displays
//!    change.
//!
//! The guard is there because of step 2. With its taskbar hidden, a display
//! showing one maximized window has nothing else on it, and Windows then
//! hands the whole display to that window, the way it does for a full-screen
//! game. On that path the mouse pointer can stop being drawn on that display.
//! Any other window on the display prevents it, and the guard is that window.
//! The primary display does not need one: the pill is always on top there.
//! The guard steps aside while a real full-screen program is in front, so
//! games still get the fast path.
//!
//! Showing reverses all three and puts auto-hide back to what it was. The
//! taskbar is hidden only while Tiddy is running: every way of closing Tiddy
//! calls [`restore_on_exit`], a crash calls [`restore_after_panic`], and
//! signing out does the same. A Tiddy that is ended by force can do none of
//! that, so the taskbar's window carries a mark while Tiddy hides it, and
//! [`undo_leftover`] at the next start goes by that.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use windows::Win32::Foundation::{COLORREF, HANDLE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    ABM_GETSTATE, ABM_SETSTATE, ABS_AUTOHIDE, APPBARDATA, SHAppBarMessage,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowExW, FindWindowW,
    GetMessageW, GetPropW, IsWindowVisible, LWA_ALPHA, MSG, RegisterClassW, RemovePropW,
    SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOZORDER, SetLayeredWindowAttributes,
    SetPropW, SetWindowPos, ShowWindow, ShowWindowAsync, WM_DISPLAYCHANGE, WM_ENDSESSION,
    WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{PCWSTR, w};

use crate::monitors::{self, Display};

/// True while Tiddy has the taskbar hidden.
static HIDDEN: AtomicBool = AtomicBool::new(false);
/// Whether auto-hide was on before Tiddy hid the taskbar.
static AUTO_HIDE_BEFORE: AtomicBool = AtomicBool::new(false);
/// True once the thread that keeps the taskbar hidden has been started.
static WATCHING: AtomicBool = AtomicBool::new(false);
/// True while a full-screen program is in front, when the guards step aside.
static FULL_SCREEN: AtomicBool = AtomicBool::new(false);
/// True once the guard windows have been created.
static GUARDS_STARTED: AtomicBool = AtomicBool::new(false);
/// Handles of the guard windows.
static GUARDS: Mutex<Vec<isize>> = Mutex::new(Vec::new());
/// The primary taskbar's window that auto-hide was last turned on for, or 0.
static HIDDEN_BAR: AtomicIsize = AtomicIsize::new(0);
/// Held while the taskbar is hidden or shown, so that a look at it from
/// before it is shown cannot hide it again after.
static CHANGING: Mutex<()> = Mutex::new(());
/// The mark on the primary taskbar's window while Tiddy has it hidden. It
/// goes with the window, so it is there exactly as long as it is true.
const MARK: PCWSTR = w!("Tiddy.TaskbarHidden");

/// A rectangle in screen pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Area {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// Where a display's guard window goes: one row of pixels along its bottom.
pub fn guard_area(display: Area) -> Area {
    Area {
        top: display.bottom - 1,
        ..display
    }
}

/// Where the guards go: one on every display but the primary one.
pub fn guard_areas(displays: &[Display]) -> Vec<Area> {
    displays
        .iter()
        .filter(|display| !display.primary)
        .map(|display| {
            guard_area(Area {
                left: display.monitor.left,
                top: display.monitor.top,
                right: display.monitor.right,
                bottom: display.monitor.bottom,
            })
        })
        .collect()
}

/// What has to be done again to keep the taskbar hidden.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Again {
    Nothing,
    /// A bar shows: hide the bars' windows.
    Bars,
    /// Explorer has made a new taskbar, which knows nothing of auto-hide:
    /// everything.
    Everything,
}

/// What to do about the taskbar as it is now. `hidden_bar` is the primary
/// taskbar's window as of when it was hidden, 0 if there was none, and
/// `bar` the one there is now. `any_shows` is whether a taskbar shows on
/// any display.
///
/// Auto-hide is only turned on again for a new window: turning it on makes
/// Windows show the taskbar for a moment.
pub fn what_again(hidden_bar: isize, bar: Option<isize>, any_shows: bool) -> Again {
    match bar {
        Some(bar) if bar != hidden_bar => Again::Everything,
        _ if any_shows => Again::Bars,
        _ => Again::Nothing,
    }
}

/// The mark's value, which says whether auto-hide was on before. It is
/// never 0, which stands for no mark.
fn mark(auto_hide_before: bool) -> isize {
    if auto_hide_before { 2 } else { 1 }
}

/// What a mark says auto-hide was before, if it is one of Tiddy's.
fn read_mark(mark: isize) -> Option<bool> {
    match mark {
        1 => Some(false),
        2 => Some(true),
        _ => None,
    }
}

/// Whether the guards should be showing: only while the taskbar is hidden
/// and no full-screen program is in front.
pub fn guards_wanted(taskbar_hidden: bool, full_screen_in_front: bool) -> bool {
    taskbar_hidden && !full_screen_in_front
}

/// The taskbar's window on the primary display, if Explorer is running.
fn primary_bar() -> Option<HWND> {
    // SAFETY: the class name is a static null-terminated string.
    unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }
        .ok()
        .filter(|bar| !bar.is_invalid())
}

/// The taskbar's windows on the displays other than the primary one.
fn secondary_bars() -> Vec<HWND> {
    let mut bars = Vec::new();
    let mut after = None;
    // SAFETY: the class name is a static string; the search resumes from the
    // window found last time and stops when none is left.
    while let Ok(bar) = unsafe { FindWindowExW(None, after, w!("Shell_SecondaryTrayWnd"), None) } {
        if bar.is_invalid() {
            break;
        }
        bars.push(bar);
        after = Some(bar);
    }
    bars
}

/// The taskbar's windows on every display.
fn bars() -> Vec<HWND> {
    primary_bar().into_iter().chain(secondary_bars()).collect()
}

fn shows(window: HWND) -> bool {
    // SAFETY: IsWindowVisible accepts any handle.
    unsafe { IsWindowVisible(window) }.as_bool()
}

fn app_bar_message(message: u32, auto_hide: bool) -> usize {
    let mut data = APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        hWnd: primary_bar().unwrap_or_default(),
        lParam: LPARAM(if auto_hide { ABS_AUTOHIDE as isize } else { 0 }),
        ..Default::default()
    };
    // SAFETY: `data` is a correctly sized, writable APPBARDATA.
    unsafe { SHAppBarMessage(message, &mut data) }
}

/// True when Windows' own "automatically hide the taskbar" setting is on.
pub fn auto_hide() -> bool {
    app_bar_message(ABM_GETSTATE, false) & ABS_AUTOHIDE as usize != 0
}

fn set_auto_hide(on: bool) {
    app_bar_message(ABM_SETSTATE, on);
}

fn set_bars_visible(visible: bool) {
    for bar in bars() {
        // SAFETY: the handle was just found; the call tolerates a window
        // that has since gone.
        unsafe {
            let _ = ShowWindow(bar, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE });
        }
    }
}

unsafe extern "system" fn guard_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: forwarding the unmodified arguments Windows passed in.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

/// The window that hears of a change of displays and of signing out, which
/// Windows tells every window. It never shows itself. The guards cannot do
/// this: with one display there are none.
unsafe extern "system" fn listener_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_DISPLAYCHANGE => place_guards(),
        // Nothing else runs once every window has answered this.
        WM_ENDSESSION if wparam.0 != 0 => restore_at_once(),
        _ => {}
    }
    // SAFETY: forwarding the unmodified arguments Windows passed in.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

/// One guard window at `area`, hidden. `None` if Windows refuses.
fn make_guard(area: Area) -> Option<HWND> {
    // SAFETY: the class was registered by `start_guards` on this thread, with
    // static strings and a procedure that lives for the whole program.
    unsafe {
        let instance = GetModuleHandleW(None).unwrap_or_default();
        // Click-through, never focused, absent from the taskbar and
        // Alt+Tab, and all but fully transparent.
        let window = CreateWindowExW(
            WS_EX_LAYERED
                | WS_EX_TRANSPARENT
                | WS_EX_TOOLWINDOW
                | WS_EX_NOACTIVATE
                | WS_EX_TOPMOST,
            w!("TiddyDisplayGuard"),
            w!(""),
            WS_POPUP,
            area.left,
            area.top,
            area.right - area.left,
            area.bottom - area.top,
            None,
            None,
            Some(instance.into()),
            None,
        )
        .ok()?;
        let _ = SetLayeredWindowAttributes(window, COLORREF(0), 1, LWA_ALPHA);
        Some(window)
    }
}

/// Gives every display but the primary one its guard, as the displays are
/// now. Runs on the guards' own thread, which made them.
fn place_guards() {
    let areas = guard_areas(&monitors::displays());
    let mut guards = GUARDS.lock().map(|guards| guards.clone()).unwrap_or_default();
    let spare = guards.split_off(areas.len().min(guards.len()));
    for (guard, area) in guards.iter().zip(&areas) {
        // SAFETY: the handle is one of this thread's own windows.
        unsafe {
            let _ = SetWindowPos(
                HWND(*guard as *mut _),
                None,
                area.left,
                area.top,
                area.right - area.left,
                area.bottom - area.top,
                SWP_NOACTIVATE | SWP_NOZORDER,
            );
        }
    }
    let more = areas.iter().skip(guards.len()).copied();
    let more: Vec<isize> = more
        .filter_map(make_guard)
        .map(|window| window.0 as isize)
        .collect();
    guards.extend(more);
    // The list is changed before a window goes, so that no other thread
    // finds one in it that is no more.
    if let Ok(mut list) = GUARDS.lock() {
        *list = guards;
    }
    for guard in spare {
        // SAFETY: the handle is one of this thread's own windows.
        unsafe {
            let _ = DestroyWindow(HWND(guard as *mut _));
        }
    }
    refresh_guards();
}

/// Creates the guard windows on a thread that then runs their message loop
/// for the life of the process. They start hidden.
fn start_guards() {
    if GUARDS_STARTED.swap(true, Ordering::Relaxed) {
        return;
    }
    crate::quiet::spawn("tiddy-taskbar-guards", || {
        // SAFETY: the classes and every window are created and used on this
        // thread only, with static strings and procedures that live for the
        // whole program.
        unsafe {
            let instance = GetModuleHandleW(None).unwrap_or_default();
            let class = WNDCLASSW {
                lpfnWndProc: Some(guard_proc),
                hInstance: instance.into(),
                lpszClassName: w!("TiddyDisplayGuard"),
                ..Default::default()
            };
            RegisterClassW(&class);
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(listener_proc),
                lpszClassName: w!("TiddyDisplayListener"),
                ..class
            });
            // Before the guards, so that no change in between is missed.
            let _ = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("TiddyDisplayListener"),
                w!(""),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance.into()),
                None,
            );
            place_guards();
            let mut message = MSG::default();
            while GetMessageW(&mut message, None, 0, 0).as_bool() {
                DispatchMessageW(&message);
            }
        }
    });
}

/// Shows or hides the guard windows to match the current state.
fn refresh_guards() {
    let show = guards_wanted(
        HIDDEN.load(Ordering::Relaxed),
        FULL_SCREEN.load(Ordering::Relaxed),
    );
    // The list is let go of before the windows are touched: showing one waits
    // for the thread that owns it, which may itself be waiting for the list.
    let guards = GUARDS.lock().map(|guards| guards.clone()).unwrap_or_default();
    for guard in guards {
        // SAFETY: the handles are Tiddy's own windows.
        unsafe {
            let _ = ShowWindow(
                HWND(guard as *mut _),
                if show { SW_SHOWNOACTIVATE } else { SW_HIDE },
            );
        }
    }
}

/// Tells the taskbar code whether a full-screen program is in front, so the
/// guards can step aside for it.
pub fn set_full_screen_in_front(in_front: bool) {
    if FULL_SCREEN.swap(in_front, Ordering::Relaxed) != in_front {
        refresh_guards();
        crate::quiet::ring();
    }
}

/// How often the taskbar Tiddy hides is checked for having come back:
/// every two seconds while it is meant to be hidden, only every ten while
/// a full-screen program is in front, which Windows normally keeps the
/// taskbar behind, and not at all (`None`: until something changes) while
/// it is not meant to be hidden. It is checked again as soon as a
/// full-screen program leaves.
pub fn watch_every(hidden_by_tiddy: bool, full_screen_in_front: bool) -> Option<std::time::Duration> {
    match (hidden_by_tiddy, full_screen_in_front) {
        (false, _) => None,
        (true, false) => Some(std::time::Duration::from_secs(2)),
        (true, true) => Some(std::time::Duration::from_secs(10)),
    }
}

/// How many guard windows are showing, for reports and checks.
pub fn guards_showing() -> usize {
    GUARDS.lock().map_or(0, |guards| {
        guards
            .iter()
            .filter(|guard| shows(HWND(**guard as *mut _)))
            .count()
    })
}

/// True when the primary taskbar's window is showing.
pub fn is_visible() -> bool {
    primary_bar().is_some_and(shows)
}

/// True while Tiddy has the taskbar hidden.
pub fn is_hidden_by_tiddy() -> bool {
    HIDDEN.load(Ordering::Relaxed)
}

/// Hides the taskbar on every display. `auto_hide_before` is the auto-hide
/// setting to go back to when it is shown again.
pub fn hide(auto_hide_before: bool) {
    AUTO_HIDE_BEFORE.store(auto_hide_before, Ordering::Relaxed);
    HIDDEN.store(true, Ordering::Relaxed);
    // A watching thread already running starts looking again.
    crate::quiet::ring();
    hide_bars();
    start_guards();
    refresh_guards();
    // Windows also shows the taskbar again by itself now and then, and
    // Explorer makes a new one when it restarts, so keep checking for as
    // long as it is meant to be hidden.
    if !WATCHING.swap(true, Ordering::Relaxed) {
        crate::quiet::spawn("tiddy-taskbar-watch", || {
            crate::quiet::background_thread();
            let doorbell = crate::quiet::Doorbell::new();
            loop {
                doorbell.wait(watch_every(
                    HIDDEN.load(Ordering::Relaxed),
                    FULL_SCREEN.load(Ordering::Relaxed),
                ));
                crate::quiet::count(crate::quiet::Source::TaskbarCheck);
                if !HIDDEN.load(Ordering::Relaxed) {
                    continue;
                }
                match what_again(
                    HIDDEN_BAR.load(Ordering::Relaxed),
                    primary_bar().map(|bar| bar.0 as isize),
                    bars().into_iter().any(shows),
                ) {
                    Again::Nothing => {}
                    Again::Bars => hide_bars_again(),
                    Again::Everything => hide_bars(),
                }
            }
        });
    }
}

/// Hides the taskbar's windows, unless they are to show by now.
fn hide_bars_again() {
    let _one_at_a_time = CHANGING.lock();
    if HIDDEN.load(Ordering::Relaxed) {
        set_bars_visible(false);
    }
}

/// Turns auto-hide on and hides the taskbar's windows, unless they are to
/// show by now.
fn hide_bars() {
    let one_at_a_time = CHANGING.lock();
    if !HIDDEN.load(Ordering::Relaxed) {
        return;
    }
    let bar = primary_bar();
    HIDDEN_BAR.store(bar.map_or(0, |bar| bar.0 as isize), Ordering::Relaxed);
    if let Some(bar) = bar {
        let value = mark(AUTO_HIDE_BEFORE.load(Ordering::Relaxed));
        // SAFETY: the name is a static string and the value only a number;
        // the call tolerates a window that has since gone.
        unsafe {
            let _ = SetPropW(bar, MARK, Some(HANDLE(value as *mut _)));
        }
    }
    set_auto_hide(true);
    set_bars_visible(false);
    drop(one_at_a_time);
    // Turning auto-hide on makes Windows redraw the taskbar a moment later,
    // which shows it again. Hide it a few more times over the next second so
    // it goes away at once instead of waiting for the slower check below.
    std::thread::spawn(|| {
        for delay_ms in [80, 150, 300, 500] {
            std::thread::sleep(std::time::Duration::from_millis(delay_ms));
            hide_bars_again();
        }
    });
}

/// Takes Tiddy's mark off the taskbar's window. What it said auto-hide was
/// before, if there was one.
fn take_mark() -> Option<bool> {
    let bar = primary_bar()?;
    // SAFETY: the name is a static string, and the calls tolerate a window
    // that has since gone.
    unsafe {
        let before = read_mark(GetPropW(bar, MARK).0 as isize)?;
        let _ = RemovePropW(bar, MARK);
        Some(before)
    }
}

/// Shows the taskbar again and puts auto-hide back to what it was. Does
/// nothing if Tiddy does not have it hidden.
pub fn show() {
    if !HIDDEN.swap(false, Ordering::Relaxed) {
        return;
    }
    refresh_guards();
    let one_at_a_time = CHANGING.lock();
    set_bars_visible(true);
    set_auto_hide(AUTO_HIDE_BEFORE.load(Ordering::Relaxed));
    take_mark();
    drop(one_at_a_time);
    // The watching thread rests again.
    crate::quiet::ring();
}

/// Call on every way out of Tiddy, so the taskbar is never left hidden by a
/// program that is no longer running.
pub fn restore_on_exit() {
    show();
}

/// As [`restore_on_exit`], for a Tiddy that has just failed: call it from
/// the panic hook. It does nothing if Tiddy does not have the taskbar
/// hidden, takes no lock, which the thread that failed may hold, and cannot
/// fail itself.
pub fn restore_after_panic() {
    restore_at_once();
}

/// Shows the taskbar without waiting for Explorer to do it, and leaves the
/// guards, which go with the process.
fn restore_at_once() {
    if !HIDDEN.swap(false, Ordering::Relaxed) {
        return;
    }
    let mut after = None;
    let next = |after| {
        // SAFETY: the class name is a static string.
        unsafe { FindWindowExW(None, after, w!("Shell_SecondaryTrayWnd"), None) }
            .ok()
            .filter(|bar| !bar.is_invalid())
    };
    let show = |bar| {
        // SAFETY: the handle was just found; the call tolerates a window
        // that has since gone.
        unsafe {
            let _ = ShowWindowAsync(bar, SW_SHOWNOACTIVATE);
        }
    };
    if let Some(bar) = primary_bar() {
        show(bar);
    }
    while let Some(bar) = next(after) {
        show(bar);
        after = Some(bar);
    }
    set_auto_hide(AUTO_HIDE_BEFORE.load(Ordering::Relaxed));
    take_mark();
}

/// Shows a taskbar that a Tiddy which was ended by force left hidden, and
/// puts auto-hide back. Call it at the start when the taskbar is not to be
/// hidden. It goes by the mark on the taskbar's window, so one that another
/// program hides is left alone.
pub fn undo_leftover() {
    if is_hidden_by_tiddy() {
        return;
    }
    if let Some(auto_hide_before) = take_mark() {
        set_bars_visible(true);
        set_auto_hide(auto_hide_before);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_guard_is_the_bottom_row_of_its_display() {
        let second = Area {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1080,
        };
        assert_eq!(
            guard_area(second),
            Area {
                left: -1920,
                top: 1079,
                right: 0,
                bottom: 1080,
            }
        );
    }

    fn display(left: i32, right: i32, bottom: i32, primary: bool) -> Display {
        Display {
            name: monitors::Name([0; 32]),
            primary,
            monitor: monitors::Monitor {
                left,
                top: 0,
                right,
                bottom,
                scale: 1.0,
            },
        }
    }

    #[test]
    fn every_display_but_the_primary_one_gets_a_guard_as_the_displays_change() {
        let main = display(0, 3840, 2160, true);
        assert_eq!(guard_areas(&[main]), []);
        let bottom_row = |left, right, bottom| Area {
            left,
            top: bottom - 1,
            right,
            bottom,
        };
        let left = display(-1920, 0, 1080, false);
        let right = display(3840, 6400, 1440, false);
        assert_eq!(
            guard_areas(&[left, main, right]),
            [bottom_row(-1920, 0, 1080), bottom_row(3840, 6400, 1440)]
        );
        // The second display changes its resolution, then becomes the
        // primary one.
        let smaller = display(-1280, 0, 720, false);
        assert_eq!(guard_areas(&[smaller, main]), [bottom_row(-1280, 0, 720)]);
        let now_second = display(1920, 5760, 2160, false);
        assert_eq!(
            guard_areas(&[display(0, 1920, 1080, true), now_second]),
            [bottom_row(1920, 5760, 2160)]
        );
    }

    #[test]
    fn a_new_taskbar_is_hidden_all_over_and_a_showing_one_only_again() {
        assert_eq!(what_again(7, Some(7), false), Again::Nothing);
        assert_eq!(what_again(7, Some(7), true), Again::Bars);
        // Explorer restarted, whether or not its new bar shows yet.
        assert_eq!(what_again(7, Some(8), true), Again::Everything);
        assert_eq!(what_again(7, Some(8), false), Again::Everything);
        // Tiddy started before Explorer, and then Explorer came.
        assert_eq!(what_again(0, None, false), Again::Nothing);
        assert_eq!(what_again(0, Some(8), true), Again::Everything);
        // Explorer is gone for the moment, and a bar of its is left.
        assert_eq!(what_again(7, None, false), Again::Nothing);
        assert_eq!(what_again(7, None, true), Again::Bars);
    }

    #[test]
    fn the_mark_on_a_hidden_taskbar_says_what_auto_hide_was() {
        for before in [true, false] {
            assert_ne!(mark(before), 0);
            assert_eq!(read_mark(mark(before)), Some(before));
        }
        assert_eq!(read_mark(0), None);
        assert_eq!(read_mark(99), None);
    }

    #[test]
    fn guards_show_only_while_the_taskbar_is_hidden_and_nothing_is_full_screen() {
        assert!(guards_wanted(true, false));
        // A full-screen game should get the display to itself.
        assert!(!guards_wanted(true, true));
        // With the taskbar showing, the taskbar itself does the guard's job.
        assert!(!guards_wanted(false, false));
        assert!(!guards_wanted(false, true));
    }

    #[test]
    fn the_hidden_taskbar_is_watched_only_while_it_could_show() {
        use std::time::Duration;
        assert_eq!(watch_every(true, false), Some(Duration::from_secs(2)));
        // Over a full-screen program the taskbar normally stays behind.
        assert_eq!(watch_every(true, true), Some(Duration::from_secs(10)));
        // Not hidden by Tiddy: nothing to watch.
        assert_eq!(watch_every(false, false), None);
        assert_eq!(watch_every(false, true), None);
    }

    #[test]
    fn showing_when_not_hidden_does_nothing() {
        // Nothing has hidden the taskbar in this test process, so this must
        // return without touching Windows.
        assert!(!is_hidden_by_tiddy());
        show();
        restore_on_exit();
        restore_after_panic();
        assert!(!is_hidden_by_tiddy());
        assert_eq!(guards_showing(), 0);
    }
}
