//! The pill's sliver on the displays the pill is not on.
//!
//! The pill is one window and sits on one display at a time. Every other
//! display gets a small bar of its own in the same spot, which does
//! nothing by itself, and an invisible strip along the top-centre edge
//! where the pill's sliver would be. When the pointer reaches that strip,
//! Windows tells the strip, and the pill is asked to move there, where it
//! then grows under the pointer as usual.
//!
//! The thread that owns the bars sleeps until Windows has something for it:
//! the pointer on a strip, a change of displays, or a change of Tiddy's own
//! state (the panel opening or closing, the pill hidden for a full-screen
//! program or shown again, or the pill moving to another display). It does
//! not watch the pointer on a timer.

use std::cell::Cell;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateRoundRectRgn, CreateSolidBrush, SetWindowRgn};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, IDC_ARROW, LWA_ALPHA,
    LoadCursorW, MSG, MsgWaitForMultipleObjects, PM_REMOVE, PeekMessageW, QS_ALLINPUT,
    RegisterClassW, SW_HIDE, SW_SHOWNOACTIVATE, SetLayeredWindowAttributes, ShowWindow,
    TranslateMessage, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_MOUSEMOVE, WM_SETTINGCHANGE, WNDCLASSW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{PCWSTR, w};

use super::geometry::{PILL, SLIVER};
use crate::monitors::{self, Display, Monitor, Name};
use crate::win::Win;

/// The display the pill is on, by name, shared with the pill. `None` until
/// the pill has been moved, which means the primary display.
pub type Current = Arc<Mutex<Option<Name>>>;

/// The bar's grey, as Windows writes colours (blue, green, red).
const GREY: COLORREF = COLORREF(0x00BE_BEBE);
/// The strip's height in pixels: the two rows along a display's top edge
/// that count as the pill's spot, as [`Monitor::at_top_centre`] has them.
const EDGE_HEIGHT: i32 = 2;

thread_local! {
    /// Where on the screen the pointer last touched a strip, since the
    /// thread last looked.
    static TOUCHED: Cell<Option<(i32, i32)>> = const { Cell::new(None) };
    /// Set when Windows says the displays changed.
    static DISPLAYS_CHANGED: Cell<bool> = const { Cell::new(false) };
}

unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if matches!(message, WM_DISPLAYCHANGE | WM_DPICHANGED | WM_SETTINGCHANGE) {
        DISPLAYS_CHANGED.with(|changed| changed.set(true));
    }
    // SAFETY: the arguments are passed on exactly as Windows gave them.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

unsafe extern "system" fn edge_procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_MOUSEMOVE {
        use windows::Win32::Foundation::POINT;
        use windows::Win32::Graphics::Gdi::ClientToScreen;
        // The pointer's place within the strip, turned into screen pixels.
        let mut point = POINT {
            x: i32::from(lparam.0 as u16 as i16),
            y: i32::from((lparam.0 >> 16) as u16 as i16),
        };
        // SAFETY: the window is this thread's own strip; the point is a local.
        if unsafe { ClientToScreen(window, &mut point) }.as_bool() {
            TOUCHED.with(|touched| touched.set(Some((point.x, point.y))));
        }
        return LRESULT(0);
    }
    // SAFETY: as in `procedure`.
    unsafe { procedure(window, message, wparam, lparam) }
}

/// One display's bar and strip, and whether each is showing.
struct Bar {
    monitor: Monitor,
    window: HWND,
    edge: Option<HWND>,
    showing: bool,
    edge_showing: bool,
}

/// Makes a window of `class` at `(x, y, width, height)`: on top, never
/// taking the keyboard, layered at `alpha`, and letting clicks through if
/// `click_through`.
fn make_window(
    class: PCWSTR,
    (x, y, width, height): (i32, i32, i32, i32),
    alpha: u8,
    click_through: bool,
) -> Option<HWND> {
    let mut style = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED;
    if click_through {
        style |= WS_EX_TRANSPARENT;
    }
    // SAFETY: the classes are registered on this thread before the first
    // window is made; every string is static.
    unsafe {
        let window = CreateWindowExW(
            style,
            class,
            w!(""),
            WS_POPUP,
            x,
            y,
            width,
            height,
            None,
            None,
            GetModuleHandleW(None).ok().map(Into::into),
            None,
        )
        .ok()?;
        let _ = SetLayeredWindowAttributes(window, COLORREF(0), alpha, LWA_ALPHA);
        Some(window)
    }
}

/// Makes the bar and the strip for one display. The bar is grey and lets
/// clicks through; the strip is all but invisible and is there to hear
/// the pointer arrive.
fn make_bar(monitor: Monitor) -> Option<Bar> {
    let (x, y, width, height) = monitor.top_centre((SLIVER.x, SLIVER.y));
    let window = make_window(w!("TiddySliver"), (x, y, width, height), 255, true)?;
    // SAFETY: the region is handed to the window, which owns it from then on.
    unsafe {
        // Square above and rounded below, like the pill's own sliver.
        let radius = (height / 2).max(1);
        let region = CreateRoundRectRgn(0, -radius, width + 1, height + 1, radius * 2, radius * 2);
        SetWindowRgn(window, Some(region), true);
    }
    let (left, top, strip, _) = monitor.top_centre((PILL.x, 1.0));
    let edge = make_window(w!("TiddySliverEdge"), (left, top, strip, EDGE_HEIGHT), 1, false);
    Some(Bar {
        monitor,
        window,
        edge,
        showing: false,
        edge_showing: false,
    })
}

fn show_window(window: HWND, showing: &mut bool, show: bool) {
    if *showing == show {
        return;
    }
    *showing = show;
    // SAFETY: the window is this thread's own.
    unsafe {
        let _ = ShowWindow(window, if show { SW_SHOWNOACTIVATE } else { SW_HIDE });
    }
}

fn destroy(bar: Bar) {
    // SAFETY: the windows are this thread's own.
    unsafe {
        let _ = DestroyWindow(bar.window);
        if let Some(edge) = bar.edge {
            let _ = DestroyWindow(edge);
        }
    }
}

/// Which display the pill should move to, if any: the one whose top-centre
/// strip the pointer is on, when that is not the display the pill is on.
pub fn wanted(monitors: &[Monitor], current: Monitor, pointer: (i32, i32)) -> Option<Monitor> {
    monitors
        .iter()
        .copied()
        .find(|monitor| *monitor != current && monitor.at_top_centre(pointer.0, pointer.1, PILL.x))
}

/// What one display's bar and strip should do: the bar shows on every
/// display but the pill's own while the pill is not hidden, and the strip
/// listens only while the panel is closed as well, since an open panel
/// does not move.
pub fn showing(on_pill_display: bool, hidden: bool, panel_open: bool) -> (bool, bool) {
    let bar = !hidden && !on_pill_display;
    (bar, bar && !panel_open)
}

fn register(class: PCWSTR, procedure: windows::Win32::UI::WindowsAndMessaging::WNDPROC, grey: bool) -> bool {
    // SAFETY: the class structure is fully set up, its strings are static,
    // and the brush and cursor live as long as the process.
    unsafe {
        let class = WNDCLASSW {
            lpfnWndProc: procedure,
            hInstance: GetModuleHandleW(None).map(Into::into).unwrap_or_default(),
            lpszClassName: class,
            hbrBackground: if grey { CreateSolidBrush(GREY) } else { Default::default() },
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&class) != 0
    }
}

/// Starts the thread that shows the bars and hears the pointer reach their
/// strips. A display to move the pill to is sent on `moves`.
pub fn start(win: Win, current: Current, moves: Sender<Name>) {
    crate::quiet::spawn("tiddy-ghost", move || {
        crate::quiet::background_thread();
        if !register(w!("TiddySliver"), Some(procedure), true)
            || !register(w!("TiddySliverEdge"), Some(edge_procedure), false)
            || !register(w!("TiddySliverWatch"), Some(procedure), false)
        {
            return;
        }
        // A window that is never shown, so the thread hears of a change of
        // displays even while there is only one display and so no bar.
        // SAFETY: the class is registered above; the string is static.
        let _watch = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("TiddySliverWatch"),
                w!(""),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                GetModuleHandleW(None).ok().map(Into::into),
                None,
            )
        };
        let doorbell = crate::quiet::Doorbell::new();
        let mut bars: Vec<Bar> = Vec::new();
        let mut displays: Vec<Display> = Vec::new();
        let mut look_at_displays = true;
        loop {
            crate::quiet::count(crate::quiet::Source::GhostTick);
            if std::mem::take(&mut look_at_displays) {
                let now = monitors::displays();
                if now != displays {
                    for bar in bars.drain(..) {
                        destroy(bar);
                    }
                    bars = now.iter().filter_map(|display| make_bar(display.monitor)).collect();
                    displays = now;
                }
            }

            let all: Vec<Monitor> = bars.iter().map(|bar| bar.monitor).collect();
            // By its name, since the display may have changed its size since
            // the pill went there.
            let home = current.lock().ok().and_then(|current| *current);
            let on = monitors::intended(&displays, home).map(|display| display.monitor);
            // Nothing shows while a program has the display to itself.
            let hidden = win.is_hidden();
            let panel_open = win.panel_open();
            for bar in &mut bars {
                let (show_bar, listen) = showing(Some(bar.monitor) == on, hidden, panel_open);
                show_window(bar.window, &mut bar.showing, show_bar);
                if let Some(edge) = bar.edge {
                    show_window(edge, &mut bar.edge_showing, listen);
                }
            }
            if let Some(pointer) = TOUCHED.with(Cell::take)
                && let Some(on) = on
                && !hidden
                && !panel_open
                && let Some(to) = wanted(&all, on, pointer)
                && let Some(to) = displays.iter().find(|display| display.monitor == to)
            {
                let _ = moves.send(to.name);
                win.request_repaint();
            }

            // Sleep until Windows has a message for these windows or the
            // doorbell rings.
            // SAFETY: the doorbell's handle stays valid; the message is a
            // local that Windows fills.
            let woke = unsafe {
                MsgWaitForMultipleObjects(
                    Some(&[doorbell.handle()]),
                    false,
                    windows::Win32::System::Threading::INFINITE,
                    QS_ALLINPUT,
                )
            };
            unsafe {
                let mut message = MSG::default();
                while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
            // Tiddy's own state changed, or Windows said the displays did:
            // look at the displays again, which costs little and also puts
            // right a change that went unheard.
            if woke.0 == 0 || DISPLAYS_CHANGED.with(Cell::take) {
                look_at_displays = true;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAIN: Monitor = Monitor {
        left: 0,
        top: 0,
        right: 3840,
        bottom: 2160,
        scale: 1.5,
    };
    const SIDE: Monitor = Monitor {
        left: -1920,
        top: 540,
        right: 0,
        bottom: 1620,
        scale: 1.0,
    };

    #[test]
    fn the_pill_follows_the_pointer_to_another_displays_strip_only() {
        let both = [SIDE, MAIN];
        assert_eq!(wanted(&both, MAIN, (-960, 540)), Some(SIDE));
        assert_eq!(wanted(&both, SIDE, (1920, 0)), Some(MAIN));
        // Already there, or nowhere near a strip: stay.
        assert_eq!(wanted(&both, SIDE, (-960, 540)), None);
        assert_eq!(wanted(&both, MAIN, (-960, 900)), None);
        assert_eq!(wanted(&both, MAIN, (-1800, 540)), None);
    }

    #[test]
    fn every_point_of_a_strip_counts_as_the_pills_spot() {
        // The strip is made from the same rectangle the spot is checked
        // against, so the pointer anywhere on it moves the pill.
        for monitor in [MAIN, SIDE] {
            let (left, top, width, _) = monitor.top_centre((PILL.x, 1.0));
            for (x, y) in [
                (left, top),
                (left + width - 1, top),
                (left, top + EDGE_HEIGHT - 1),
                (left + width / 2, top + 1),
            ] {
                assert!(monitor.at_top_centre(x, y, PILL.x), "{monitor:?} ({x}, {y})");
            }
            assert!(!monitor.at_top_centre(left - 1, top, PILL.x));
            assert!(!monitor.at_top_centre(left + width, top, PILL.x));
            assert!(!monitor.at_top_centre(left, top + EDGE_HEIGHT, PILL.x));
        }
    }

    #[test]
    fn bars_show_away_from_the_pill_and_strips_listen_only_while_the_panel_is_closed() {
        // Another display, nothing special: bar shown, strip listening.
        assert_eq!(showing(false, false, false), (true, true));
        // The pill's own display has neither.
        assert_eq!(showing(true, false, false), (false, false));
        // A full-screen program: nothing anywhere.
        assert_eq!(showing(false, true, false), (false, false));
        // The panel open: the bar stays, the strip stops listening.
        assert_eq!(showing(false, false, true), (true, false));
    }
}
