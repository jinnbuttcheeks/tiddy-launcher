//! Peek's own windows over the game: the pinned view-only panel and a
//! short notice.
//!
//! None of them ever takes the keyboard or the pointer: they are topmost,
//! never activated and click-through. They are made when needed and
//! destroyed when hidden, so a hidden Peek holds no window, no thumbnail
//! and no memory for them. They draw only when Windows asks them to paint;
//! the page in the panel is a live thumbnail that Windows itself composes,
//! so there is no work per frame. The notice alone has a timer, which runs
//! for its few seconds at most and ends it as soon as it is out of date.
//!
//! All of them must be made and dropped on the thread whose message loop
//! serves them: Peek's service thread.

use std::cell::Cell;
use std::sync::Once;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY, DWM_TNP_RECTDESTINATION, DWM_TNP_RECTSOURCE,
    DWM_TNP_SOURCECLIENTAREAONLY, DWM_TNP_VISIBLE, DWMWA_BORDER_COLOR,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DWMWCP_ROUND, DwmRegisterThumbnail,
    DwmSetWindowAttribute, DwmUnregisterThumbnail, DwmUpdateThumbnailProperties,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CLEARTYPE_QUALITY, CreateFontW, CreateRoundRectRgn, CreateSolidBrush, DT_CENTER,
    DT_END_ELLIPSIS, DT_LEFT, DT_SINGLELINE, DT_VCENTER, DeleteObject, DrawTextW, EndPaint,
    FW_SEMIBOLD, FillRect, FrameRgn, HGDIOBJ, PAINTSTRUCT, SelectObject, SetBkMode, SetTextColor,
    TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON, VK_XBUTTON1, VK_XBUTTON2,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetWindowLongPtrW, HWND_TOPMOST,
    IsWindowVisible, KillTimer, LWA_ALPHA, MA_NOACTIVATE, RegisterClassW, SW_SHOWNOACTIVATE,
    SWP_NOACTIVATE, SetLayeredWindowAttributes, SetTimer, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, WM_MOUSEACTIVATE, WM_NCDESTROY, WM_NCHITTEST, WM_PAINT, WM_TIMER, WNDCLASSW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{PCWSTR, w};

use super::window::{self, Rect};

const CLASS: PCWSTR = w!("TiddyPeekOverlay");
/// What `WM_NCHITTEST` answers so the pointer goes through to whatever is
/// beneath.
const HIT_TRANSPARENT: isize = -1;
/// The notice's timer.
const NOTICE_TIMER: usize = 1;
/// How often the notice looks whether it is out of date, in milliseconds.
const NOTICE_LOOK_MS: u32 = 40;
/// The notice waits this long before it shows: a window that is just coming
/// to the front by itself needs no click.
const NOTICE_DELAY: Duration = Duration::from_millis(150);
/// The longest a notice stays when nothing is clicked.
const NOTICE_LONGEST: Duration = Duration::from_secs(4);

thread_local! {
    /// The notice this thread has up, or 0.
    static NOTICE: Cell<isize> = const { Cell::new(0) };
}

/// Colours, as Windows takes them (`0x00BBGGRR`).
mod colour {
    /// The strip's ground: Tiddy's dark ground.
    pub const STRIP: u32 = 0x0010_0E0E;
    pub const INK: u32 = 0x00F4_F2F2;
    pub const MID: u32 = 0x00A6_A0A0;
    pub const CHIP_EDGE: u32 = 0x0048_4444;
}

/// What a window draws when asked to paint.
enum Paint {
    /// The panel's title strip: the page's title and a chip.
    Strip {
        title: Vec<u16>,
        chip: Vec<u16>,
        height: i32,
        scale: f32,
    },
    /// A line of text on a dark pill.
    Notice {
        text: Vec<u16>,
        scale: f32,
        since: Instant,
        stay: Stay,
    },
}

/// What the notice does after a look.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    Wait,
    Show,
    End,
}

/// Decides how long the notice stays: until a mouse button is pressed
/// anywhere, or until the window it asks for is in front.
struct Stay {
    /// The window the owner is asked to click, or 0 if it is not known.
    wanted: isize,
    /// Whether a button was down at the last look. The press that put the
    /// page away may still be held; it does not count.
    down: bool,
}

impl Stay {
    fn look(&mut self, age: Duration, down: bool, front: isize) -> Next {
        let pressed = down && !self.down;
        self.down = down;
        let there = self.wanted != 0 && front == self.wanted;
        if pressed || there || age >= NOTICE_LONGEST {
            Next::End
        } else if age >= NOTICE_DELAY {
            Next::Show
        } else {
            Next::Wait
        }
    }
}

/// Whether any mouse button is down, or was pressed since the last call, so
/// a click shorter than the time between two looks counts too.
fn any_button() -> bool {
    [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON, VK_XBUTTON1, VK_XBUTTON2]
        .into_iter()
        // SAFETY: a plain query of the mouse's state. Every button is asked,
        // which clears what each remembers.
        .fold(false, |any, key| {
            (unsafe { GetAsyncKeyState(i32::from(key.0)) } != 0) | any
        })
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_NCHITTEST => LRESULT(HIT_TRANSPARENT),
        WM_PAINT => {
            // SAFETY: the user data is the Paint set at creation, alive
            // until WM_NCDESTROY.
            unsafe { paint(window) };
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == NOTICE_TIMER => {
            // SAFETY: the window is this thread's own.
            unsafe { look_at_notice(window) };
            LRESULT(0)
        }
        WM_NCDESTROY => {
            // SAFETY: the pointer was made by Box::into_raw in `make` and is
            // taken back exactly once, here.
            unsafe {
                let data = SetWindowLongPtrW(window, GWLP_USERDATA, 0);
                if data != 0 {
                    drop(Box::from_raw(data as *mut Paint));
                }
                if NOTICE.get() == window::raw(window) {
                    NOTICE.set(0);
                }
                DefWindowProcW(window, message, wparam, lparam)
            }
        }
        // SAFETY: passed on exactly as Windows gave them.
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

/// One look at whether the notice should show, stay or go.
///
/// # Safety
///
/// `window` is a notice made by this thread.
unsafe fn look_at_notice(window: HWND) {
    // SAFETY: the user data is the Paint set at creation, alive until
    // WM_NCDESTROY; the borrow ends before any call that sends messages.
    unsafe {
        let data = GetWindowLongPtrW(window, GWLP_USERDATA) as *mut Paint;
        let next = match data.as_mut() {
            Some(Paint::Notice { stay, since, .. }) => {
                stay.look(since.elapsed(), any_button(), window::foreground())
            }
            _ => Next::End,
        };
        match next {
            Next::Wait => {}
            Next::Show => {
                if !IsWindowVisible(window).as_bool() {
                    let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
                }
            }
            Next::End => {
                let _ = KillTimer(Some(window), NOTICE_TIMER);
                let _ = DestroyWindow(window);
            }
        }
    }
}

/// A Segoe UI font of `points` at `scale`.
///
/// # Safety
///
/// The caller deletes the font.
unsafe fn font(points: f32, scale: f32, semibold: bool) -> windows::Win32::Graphics::Gdi::HFONT {
    let height = -((points * scale).round() as i32);
    // SAFETY: plain font creation with a static face name.
    unsafe {
        CreateFontW(
            height,
            0,
            0,
            0,
            if semibold { FW_SEMIBOLD.0 as i32 } else { 400 },
            0,
            0,
            0,
            windows::Win32::Graphics::Gdi::DEFAULT_CHARSET,
            windows::Win32::Graphics::Gdi::OUT_DEFAULT_PRECIS,
            windows::Win32::Graphics::Gdi::CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            0,
            w!("Segoe UI"),
        )
    }
}

/// Paints `window` from its Paint.
///
/// # Safety
///
/// `window` must be an overlay window made by [`make`].
unsafe fn paint(window: HWND) {
    // SAFETY: standard paint sequence on our own window; every GDI object
    // made here is deleted before returning.
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(window, &mut ps);
        let data = GetWindowLongPtrW(window, GWLP_USERDATA) as *const Paint;
        let fill = |rect: &RECT, colour: u32| {
            let brush = CreateSolidBrush(COLORREF(colour));
            FillRect(dc, rect, brush);
            let _ = DeleteObject(brush.into());
        };
        let mut client = RECT::default();
        let _ = windows::Win32::UI::WindowsAndMessaging::GetClientRect(window, &mut client);
        let _ = SetBkMode(dc, TRANSPARENT);
        match data.as_ref() {
            Some(Paint::Strip {
                title,
                chip,
                height,
                scale,
            }) => {
                let strip = RECT {
                    bottom: *height,
                    ..client
                };
                fill(&strip, colour::STRIP);
                let pad = (12.0 * scale) as i32;
                // The chip at the right: a rounded outline with its word.
                let chip_font = font(10.5, *scale, true);
                let old = SelectObject(dc, HGDIOBJ(chip_font.0));
                let mut measure = RECT::default();
                let mut chip_text = chip.clone();
                DrawTextW(
                    dc,
                    &mut chip_text,
                    &mut measure,
                    windows::Win32::Graphics::Gdi::DT_CALCRECT | DT_SINGLELINE,
                );
                let chip_w = measure.right - measure.left + (18.0 * scale) as i32;
                let chip_h = (18.0 * scale) as i32;
                let chip_rect = RECT {
                    left: client.right - pad - chip_w,
                    top: (*height - chip_h) / 2,
                    right: client.right - pad,
                    bottom: (*height - chip_h) / 2 + chip_h,
                };
                let corner = (9.0 * scale) as i32;
                let shape = CreateRoundRectRgn(
                    chip_rect.left,
                    chip_rect.top,
                    chip_rect.right + 1,
                    chip_rect.bottom + 1,
                    corner * 2,
                    corner * 2,
                );
                let edge = CreateSolidBrush(COLORREF(colour::CHIP_EDGE));
                let _ = FrameRgn(dc, shape, edge, 1, 1);
                let _ = DeleteObject(edge.into());
                let _ = DeleteObject(shape.into());
                let _ = SetTextColor(dc, COLORREF(colour::MID));
                let mut chip_box = chip_rect;
                DrawTextW(
                    dc,
                    &mut chip_text,
                    &mut chip_box,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                );
                SelectObject(dc, old);
                let _ = DeleteObject(chip_font.into());
                // The page's title at the left.
                let title_font = font(11.5, *scale, true);
                let old = SelectObject(dc, HGDIOBJ(title_font.0));
                let _ = SetTextColor(dc, COLORREF(colour::INK));
                let mut title_box = RECT {
                    left: pad,
                    top: 0,
                    right: chip_rect.left - pad,
                    bottom: *height,
                };
                let mut title_text = title.clone();
                DrawTextW(
                    dc,
                    &mut title_text,
                    &mut title_box,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );
                SelectObject(dc, old);
                let _ = DeleteObject(title_font.into());
            }
            Some(Paint::Notice { text, scale, .. }) => {
                fill(&client, colour::STRIP);
                let text_font = font(12.0, *scale, true);
                let old = SelectObject(dc, HGDIOBJ(text_font.0));
                let _ = SetTextColor(dc, COLORREF(colour::INK));
                let mut text_box = client;
                let mut words = text.clone();
                DrawTextW(
                    dc,
                    &mut words,
                    &mut text_box,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                );
                SelectObject(dc, old);
                let _ = DeleteObject(text_font.into());
            }
            None => {}
        }
        let _ = EndPaint(window, &ps);
    }
}

fn register() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // SAFETY: the class structure is complete and its strings static.
        unsafe {
            let class = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: GetModuleHandleW(None).unwrap_or_default().into(),
                lpszClassName: CLASS,
                ..Default::default()
            };
            RegisterClassW(&class);
        }
    });
}

/// Makes a hidden, topmost, never-activated, click-through window at
/// `rect` that paints `paint`, with `alpha` (0 to 255) as its opacity.
fn make(rect: Rect, alpha: u8, rounded: bool, paint: Paint) -> Option<isize> {
    register();
    let data = Box::into_raw(Box::new(paint));
    // SAFETY: the class is registered above; the window is this thread's
    // own. If making it fails, the box is taken back at once.
    unsafe {
        let made = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TRANSPARENT,
            CLASS,
            w!("Tiddy Peek"),
            WS_POPUP,
            rect.left,
            rect.top,
            rect.width(),
            rect.height(),
            None,
            None,
            GetModuleHandleW(None).ok().map(Into::into),
            None,
        );
        let Ok(made) = made else {
            drop(Box::from_raw(data));
            return None;
        };
        SetWindowLongPtrW(made, GWLP_USERDATA, data as isize);
        let _ = SetLayeredWindowAttributes(made, COLORREF(0), alpha, LWA_ALPHA);
        let none = 0xFFFF_FFFE_u32;
        let _ = DwmSetWindowAttribute(made, DWMWA_BORDER_COLOR, (&raw const none).cast(), 4);
        let corners = if rounded {
            DWMWCP_ROUND.0
        } else {
            DWMWCP_DONOTROUND.0
        };
        let _ = DwmSetWindowAttribute(
            made,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&raw const corners).cast(),
            4,
        );
        Some(window::raw(made))
    }
}

/// Shows an overlay window at the top of the topmost windows, without
/// activating it.
fn show_on_top(made: isize, rect: Rect) {
    // SAFETY: our own window.
    unsafe {
        let _ = SetWindowPos(
            window::handle(made),
            Some(HWND_TOPMOST),
            rect.left,
            rect.top,
            rect.width(),
            rect.height(),
            SWP_NOACTIVATE,
        );
        let _ = ShowWindow(window::handle(made), SW_SHOWNOACTIVATE);
    }
}

fn destroy(made: isize) {
    if window::exists(made) {
        // SAFETY: our own window, on the thread that made it.
        unsafe {
            let _ = DestroyWindow(window::handle(made));
        }
    }
}

/// The part of a page of `page` (in source pixels) that fills a panel of
/// `width` by `height` without stretching: the full width from the top,
/// cut to the panel's proportions; or, for a page wider than the panel's
/// proportions, its left part at full height.
pub fn fit_source(page: Rect, width: i32, height: i32) -> Rect {
    if page.is_empty() || width <= 0 || height <= 0 {
        return page;
    }
    let (pw, ph) = (i64::from(page.width()), i64::from(page.height()));
    let (w, h) = (i64::from(width), i64::from(height));
    let tall = pw * h / w;
    if tall <= ph {
        Rect::from_size(page.left, page.top, page.width(), tall as i32)
    } else {
        Rect::from_size(page.left, page.top, (ph * w / h) as i32, page.height())
    }
}

/// The height of the panel's title strip, in points.
pub const STRIP_POINTS: f32 = 30.0;

/// The view-only panel: a title strip and a live thumbnail of the
/// reference window's page.
pub struct ViewPanel {
    window: isize,
    thumbnail: isize,
    pub rect: Rect,
}

impl ViewPanel {
    /// Makes and shows the panel at `rect` with `source`'s page in it, at
    /// `opacity` percent. `None` if Windows refused any step; nothing is
    /// left behind then.
    pub fn show(
        source: isize,
        page: Rect,
        rect: Rect,
        opacity: u8,
        title: &str,
        scale: f32,
    ) -> Option<Self> {
        let strip = (STRIP_POINTS * scale).round() as i32;
        let alpha = (u32::from(opacity.min(100)) * 255 / 100) as u8;
        let made = make(
            rect,
            alpha,
            true,
            Paint::Strip {
                title: wide(title),
                chip: wide("View only"),
                height: strip,
                scale,
            },
        )?;
        // SAFETY: both windows exist; the thumbnail is unregistered in Drop.
        let thumbnail =
            match unsafe { DwmRegisterThumbnail(window::handle(made), window::handle(source)) } {
                Ok(thumbnail) => thumbnail,
                Err(_) => {
                    destroy(made);
                    return None;
                }
            };
        let panel = ViewPanel {
            window: made,
            thumbnail,
            rect,
        };
        let destination = Rect::new(0, strip, rect.width(), rect.height());
        let properties = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION
                | DWM_TNP_RECTSOURCE
                | DWM_TNP_OPACITY
                | DWM_TNP_VISIBLE
                | DWM_TNP_SOURCECLIENTAREAONLY,
            rcDestination: destination.win32(),
            rcSource: fit_source(page, destination.width(), destination.height()).win32(),
            opacity: 255,
            fVisible: true.into(),
            fSourceClientAreaOnly: false.into(),
        };
        // SAFETY: a thumbnail registered above, with complete properties.
        if unsafe { DwmUpdateThumbnailProperties(thumbnail, &properties) }.is_err() {
            return None;
        }
        show_on_top(made, rect);
        Some(panel)
    }

    pub fn window(&self) -> isize {
        self.window
    }
}

impl Drop for ViewPanel {
    fn drop(&mut self) {
        // SAFETY: the handle came from DwmRegisterThumbnail and is let go
        // once.
        unsafe {
            let _ = DwmUnregisterThumbnail(self.thumbnail);
        }
        destroy(self.window);
    }
}

/// Shows `text` at the top of `display` until a mouse button is pressed
/// anywhere, until `wanted` (0 if not known) is in front, or for a few
/// seconds at most. It replaces a notice that is still up.
pub fn notice(display: Rect, text: &str, scale: f32, wanted: isize) {
    destroy(NOTICE.get());
    let width = ((text.chars().count() as f32 * 7.4 + 48.0) * scale).round() as i32;
    let height = (36.0 * scale).round() as i32;
    let rect = Rect::from_size(
        display.left + (display.width() - width) / 2,
        display.top + (64.0 * scale) as i32,
        width,
        height,
    );
    let Some(made) = make(
        rect,
        245,
        true,
        Paint::Notice {
            text: wide(text),
            scale,
            since: Instant::now(),
            stay: Stay {
                wanted,
                down: any_button(),
            },
        },
    ) else {
        return;
    };
    NOTICE.set(made);
    // SAFETY: our own window; the timer ends with it.
    unsafe {
        SetTimer(
            Some(window::handle(made)),
            NOTICE_TIMER,
            NOTICE_LOOK_MS,
            None,
        );
    }
}

/// Shows [`notice`] from a thread that has no message loop, and returns when
/// the notice is gone.
pub fn notice_to_its_end(display: Rect, text: &str, scale: f32, wanted: isize) {
    use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, GetMessageW, MSG};
    notice(display, text, scale, wanted);
    let mut message = MSG::default();
    // SAFETY: serves this thread's own window, which ends by its timer.
    while NOTICE.get() != 0 && unsafe { GetMessageW(&mut message, None, 0, 0) }.as_bool() {
        // SAFETY: as above.
        unsafe { DispatchMessageW(&message) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    #[test]
    fn the_notice_ends_at_the_first_click() {
        let mut stay = Stay {
            wanted: 10,
            down: false,
        };
        assert_eq!(stay.look(ms(40), false, 20), Next::Wait);
        assert_eq!(stay.look(ms(160), false, 20), Next::Show);
        assert_eq!(stay.look(ms(200), true, 20), Next::End);
    }

    #[test]
    fn a_button_still_held_from_before_does_not_end_the_notice() {
        let mut stay = Stay {
            wanted: 10,
            down: true,
        };
        assert_eq!(stay.look(ms(160), true, 20), Next::Show);
        assert_eq!(stay.look(ms(200), false, 20), Next::Show);
        assert_eq!(stay.look(ms(240), true, 20), Next::End);
    }

    #[test]
    fn the_notice_is_not_needed_once_the_game_is_in_front() {
        let mut stay = Stay {
            wanted: 10,
            down: false,
        };
        assert_eq!(stay.look(ms(40), false, 10), Next::End);
        // Without a known window only a click or the time ends it.
        let mut unknown = Stay {
            wanted: 0,
            down: false,
        };
        assert_eq!(unknown.look(ms(200), false, 0), Next::Show);
        assert_eq!(unknown.look(NOTICE_LONGEST, false, 0), Next::End);
    }

    /// Shows a real notice on the second display and clicks. Needs the
    /// owner's screen: run it by name with `--ignored`. `TIDDY_CLICK` is
    /// where to click, as `x,y`, on a window made for the test.
    #[test]
    #[ignore = "shows a window and clicks the mouse"]
    fn a_real_notice_goes_away_at_a_real_click() {
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, mouse_event,
        };
        use windows::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, SetCursorPos,
        };
        // Serves the window for `time`; returns when it ended, if it did.
        fn serve(made: isize, time: Duration) -> Option<Duration> {
            let started = Instant::now();
            while started.elapsed() < time {
                let mut message = MSG::default();
                // SAFETY: this thread's own messages.
                unsafe {
                    while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                        DispatchMessageW(&message);
                    }
                }
                if !window::exists(made) {
                    return Some(started.elapsed());
                }
                std::thread::sleep(ms(2));
            }
            None
        }
        let display = Rect::new(-1920, 0, 0, 1080);
        notice(display, "Click the game to continue", 1.0, 0);
        let first = NOTICE.get();
        assert_eq!(serve(first, ms(600)), None);
        // SAFETY: a plain query.
        assert!(unsafe { IsWindowVisible(window::handle(first)) }.as_bool());
        // A second notice replaces the first.
        notice(display, "Click the game to continue", 1.0, 0);
        let second = NOTICE.get();
        assert!(!window::exists(first) && first != second);
        assert_eq!(serve(second, ms(600)), None);
        if let Ok(place) = std::env::var("TIDDY_CLICK") {
            let (x, y) = place.split_once(',').expect("x,y");
            // SAFETY: a click on the window made for this test.
            unsafe {
                SetCursorPos(x.parse().unwrap(), y.parse().unwrap()).unwrap();
                mouse_event(MOUSEEVENTF_LEFTDOWN, 0, 0, 0, 0);
                mouse_event(MOUSEEVENTF_LEFTUP, 0, 0, 0, 0);
            }
            let gone = serve(second, ms(1000));
            println!("gone after the click: {gone:?}");
            assert!(gone.is_some_and(|after| after < ms(200)));
        }
        // The window asked for is in front: it never shows, and it ends.
        notice(
            display,
            "Click the game to continue",
            1.0,
            window::foreground(),
        );
        let third = NOTICE.get();
        assert!(serve(third, ms(140)).is_some());
        // Nothing clicked: it ends by itself.
        notice(display, "Click the game to continue", 1.0, 0);
        let last = serve(NOTICE.get(), ms(5000));
        println!("gone by itself: {last:?}");
        assert!(last.is_some_and(|after| after < ms(4300)));
    }

    #[test]
    fn the_page_fills_the_panel_without_stretching() {
        let page = Rect::new(8, 31, 908, 731);
        // A wide, short panel: the page's top part at full width.
        let top = fit_source(page, 450, 175);
        assert_eq!(top, Rect::new(8, 31, 908, 381));
        // A tall, narrow panel: the page's left part at full height.
        let left = fit_source(page, 300, 700);
        assert_eq!(left, Rect::new(8, 31, 308, 731));
        // The same proportions: the whole page.
        assert_eq!(fit_source(page, 450, 350), page);
        // Nothing to fit into.
        assert_eq!(fit_source(page, 0, 100), page);
    }
}
