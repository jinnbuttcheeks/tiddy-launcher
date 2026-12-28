//! Hiding and showing the Windows taskbar.
//!
//! Hiding does three things:
//!
//! 1. It turns on Windows' own auto-hide, so windows get the taskbar's space.
//! 2. It hides the taskbar's window on every display, so the taskbar does not
//!    slide out when the pointer touches the edge.
//! 3. It puts an invisible one-pixel "guard" window along the bottom of every
//!    display other than the primary one.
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
//! calls [`restore_on_exit`].

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    ABM_GETSTATE, ABM_SETSTATE, ABS_AUTOHIDE, APPBARDATA, SHAppBarMessage,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, FindWindowExW, FindWindowW, GetMessageW,
    IsWindowVisible, LWA_ALPHA, MSG, RegisterClassW, SW_HIDE, SW_SHOWNOACTIVATE,
    SetLayeredWindowAttributes, ShowWindow, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::w;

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

/// The display a window is on.
fn display_of(window: HWND) -> Option<Area> {
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `info` is a correctly sized, writable MONITORINFO.
    unsafe {
        GetMonitorInfoW(
            MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST),
            &mut info,
        )
    }
    .as_bool()
    .then(|| {
        let RECT {
            left,
            top,
            right,
            bottom,
        } = info.rcMonitor;
        Area {
            left,
            top,
            right,
            bottom,
        }
    })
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

/// Creates one guard window per secondary display, on a thread that then
/// runs their message loop for the life of the process. They start hidden.
fn start_guards() {
    if GUARDS_STARTED.swap(true, Ordering::Relaxed) {
        return;
    }
    let displays: Vec<Area> = secondary_bars()
        .into_iter()
        .filter_map(display_of)
        .collect();
    crate::quiet::spawn("tiddy-taskbar-guards", move || {
        // SAFETY: the class and every window are created and used on this
        // thread only, with static strings and a procedure that lives for the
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
            for display in displays {
                let area = guard_area(display);
                // Click-through, never focused, absent from the taskbar and
                // Alt+Tab, and all but fully transparent.
                let created = CreateWindowExW(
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
                );
                if let Ok(window) = created {
                    let _ = SetLayeredWindowAttributes(window, COLORREF(0), 1, LWA_ALPHA);
                    if let Ok(mut guards) = GUARDS.lock() {
                        guards.push(window.0 as isize);
                    }
                }
            }
            refresh_guards();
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
            // SAFETY: IsWindowVisible accepts any handle.
            .filter(|guard| unsafe { IsWindowVisible(HWND(**guard as *mut _)) }.as_bool())
            .count()
    })
}

/// True when the primary taskbar's window is showing.
pub fn is_visible() -> bool {
    // SAFETY: IsWindowVisible accepts any handle.
    primary_bar().is_some_and(|bar| unsafe { IsWindowVisible(bar) }.as_bool())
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
    set_auto_hide(true);
    set_bars_visible(false);
    start_guards();
    refresh_guards();
    // Turning auto-hide on makes Windows redraw the taskbar a moment later,
    // which shows it again. Hide it a few more times over the next second so
    // it goes away at once instead of waiting for the slower check below.
    std::thread::spawn(|| {
        for delay_ms in [80, 150, 300, 500] {
            std::thread::sleep(std::time::Duration::from_millis(delay_ms));
            if HIDDEN.load(Ordering::Relaxed) {
                set_bars_visible(false);
            }
        }
    });
    // Windows also shows the taskbar again by itself now and then, so keep
    // checking for as long as it is meant to be hidden.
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
                if HIDDEN.load(Ordering::Relaxed) && is_visible() {
                    set_bars_visible(false);
                }
            }
        });
    }
}

/// Shows the taskbar again and puts auto-hide back to what it was. Does
/// nothing if Tiddy does not have it hidden.
pub fn show() {
    if !HIDDEN.swap(false, Ordering::Relaxed) {
        return;
    }
    refresh_guards();
    set_bars_visible(true);
    set_auto_hide(AUTO_HIDE_BEFORE.load(Ordering::Relaxed));
    // The watching thread rests again.
    crate::quiet::ring();
}

/// Call on every way out of Tiddy, so the taskbar is never left hidden by a
/// program that is no longer running.
pub fn restore_on_exit() {
    show();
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
        assert!(!is_hidden_by_tiddy());
        assert_eq!(guards_showing(), 0);
    }
}
