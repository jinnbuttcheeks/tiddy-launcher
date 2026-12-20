//! The pill's sliver on the displays the pill is not on.
//!
//! The pill is one window and sits on one display at a time. Every other
//! display gets a small bar of its own in the same spot, which does
//! nothing by itself: a thread watches the pointer, and when it reaches
//! the top-centre strip of another display the pill is asked to move
//! there, where it then grows under the pointer as usual.

use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateRoundRectRgn, CreateSolidBrush, SetWindowRgn};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos, LWA_ALPHA,
    MSG, PM_REMOVE, PeekMessageW, RegisterClassW, SW_HIDE, SW_SHOWNOACTIVATE,
    SetLayeredWindowAttributes, ShowWindow, TranslateMessage, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::w;

use super::geometry::{PILL, SLIVER};
use crate::monitors::{self, Monitor};
use crate::win::Win;

/// The display the pill is on, shared with the pill. `None` until the pill
/// has been moved, which means the primary display.
pub type Current = Arc<Mutex<Option<Monitor>>>;

/// The bar's grey, as Windows writes colours (blue, green, red).
const GREY: COLORREF = COLORREF(0x00BE_BEBE);
/// How often the pointer is looked at while there is another display to
/// move to.
const TICK: Duration = Duration::from_millis(100);
/// How often the thread wakes while there is nothing to watch: one
/// display only, or a program that has the display to itself.
const IDLE: Duration = Duration::from_secs(2);
/// How long passes between looks at which displays exist.
const DISPLAYS_EVERY: Duration = Duration::from_secs(5);

unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: the arguments are passed on exactly as Windows gave them.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

/// One bar and whether it is showing.
struct Bar {
    monitor: Monitor,
    window: HWND,
    showing: bool,
}

/// Makes the bar for one display: on top, never taking the keyboard, and
/// letting clicks through.
fn make_bar(monitor: Monitor) -> Option<Bar> {
    let (x, y, width, height) = monitor.top_centre((SLIVER.x, SLIVER.y));
    // SAFETY: the class is registered on this thread before the first bar
    // is made; every string is static; the region is handed to the window,
    // which owns it from then on.
    unsafe {
        let window = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_LAYERED,
            w!("TiddySliver"),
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
        let _ = SetLayeredWindowAttributes(window, COLORREF(0), 255, LWA_ALPHA);
        // Square above and rounded below, like the pill's own sliver.
        let radius = (height / 2).max(1);
        let region = CreateRoundRectRgn(0, -radius, width + 1, height + 1, radius * 2, radius * 2);
        SetWindowRgn(window, Some(region), true);
        Some(Bar {
            monitor,
            window,
            showing: false,
        })
    }
}

fn show(bar: &mut Bar, showing: bool) {
    if bar.showing == showing {
        return;
    }
    bar.showing = showing;
    // SAFETY: the window is this thread's own.
    unsafe {
        let _ = ShowWindow(bar.window, if showing { SW_SHOWNOACTIVATE } else { SW_HIDE });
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

/// Starts the thread that shows the bars and watches the pointer. A
/// display to move the pill to is sent on `moves`.
pub fn start(win: Win, current: Current, moves: Sender<Monitor>) {
    crate::quiet::spawn("tiddy-ghost", move || {
        // SAFETY: the class structure is fully set up, its strings are
        // static, and the brush lives as long as the process.
        unsafe {
            let class = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: GetModuleHandleW(None).map(Into::into).unwrap_or_default(),
                lpszClassName: w!("TiddySliver"),
                hbrBackground: CreateSolidBrush(GREY),
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 {
                return;
            }
        }
        let mut bars: Vec<Bar> = Vec::new();
        let mut displays_at: Option<std::time::Instant> = None;
        loop {
            crate::quiet::count(crate::quiet::Source::GhostTick);
            // The bars are this thread's windows, so it answers for them.
            // SAFETY: the message structure is a local that Windows fills.
            unsafe {
                let mut message = MSG::default();
                while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
            if displays_at.is_none_or(|at| at.elapsed() >= DISPLAYS_EVERY) {
                displays_at = Some(std::time::Instant::now());
                let now = monitors::all();
                if now.len() != bars.len() || now.iter().zip(&bars).any(|(a, b)| *a != b.monitor) {
                    for bar in bars.drain(..) {
                        // SAFETY: the window is this thread's own.
                        unsafe {
                            let _ = DestroyWindow(bar.window);
                        }
                    }
                    bars = now.into_iter().filter_map(make_bar).collect();
                }
            }

            let all: Vec<Monitor> = bars.iter().map(|bar| bar.monitor).collect();
            let on = current
                .lock()
                .ok()
                .and_then(|current| *current)
                .or_else(|| monitors::primary(&all));
            // Nothing shows while a program has the display to itself.
            let hidden = win.is_hidden();
            for bar in &mut bars {
                show(bar, !hidden && Some(bar.monitor) != on);
            }
            if let Some(on) = on
                && !hidden
                && !win.panel_open()
            {
                let mut point = POINT::default();
                // SAFETY: the point is a local that Windows fills.
                if unsafe { GetCursorPos(&mut point) }.is_ok()
                    && let Some(to) = wanted(&all, on, (point.x, point.y))
                {
                    let _ = moves.send(to);
                    win.request_repaint();
                }
            }
            std::thread::sleep(if hidden || bars.len() < 2 { IDLE } else { TICK });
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
}
