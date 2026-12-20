//! Peek's own windows over the game: the view-only panel, the gold frame
//! round a reference being interacted with, and a short notice.
//!
//! None of them ever takes the keyboard or the pointer: they are topmost,
//! never activated and click-through. They are made when needed and
//! destroyed when hidden, so a hidden Peek holds no window, no thumbnail
//! and no memory for them. They draw only when Windows asks them to paint;
//! the page in the panel is a live thumbnail that Windows itself composes,
//! so there is no work per frame. The notice alone has a timer, which runs
//! only while it is shown and ends it.
//!
//! All of them must be made and dropped on the thread whose message loop
//! serves them: Peek's service thread.

use std::sync::Once;

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY, DWM_TNP_RECTDESTINATION, DWM_TNP_RECTSOURCE,
    DWM_TNP_SOURCECLIENTAREAONLY, DWM_TNP_VISIBLE, DWMWA_BORDER_COLOR,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DWMWCP_ROUND, DwmRegisterThumbnail,
    DwmSetWindowAttribute, DwmUnregisterThumbnail, DwmUpdateThumbnailProperties,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CLEARTYPE_QUALITY, CombineRgn, CreateFontW, CreateRectRgn, CreateRoundRectRgn,
    CreateSolidBrush, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_SINGLELINE, DT_VCENTER, DeleteObject,
    DrawTextW, EndPaint, FW_SEMIBOLD, FillRect, FrameRgn, HGDIOBJ, PAINTSTRUCT, RGN_OR,
    SelectObject, SetBkMode, SetTextColor, SetWindowRgn, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetWindowLongPtrW, HWND_TOPMOST,
    KillTimer, LWA_ALPHA, MA_NOACTIVATE, RegisterClassW, SW_SHOWNOACTIVATE, SWP_NOACTIVATE,
    SetLayeredWindowAttributes, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    WM_MOUSEACTIVATE, WM_NCDESTROY, WM_NCHITTEST, WM_PAINT, WM_TIMER, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{PCWSTR, w};

use super::window::{self, Rect};

const CLASS: PCWSTR = w!("TiddyPeekOverlay");
/// What `WM_NCHITTEST` answers so the pointer goes through to whatever is
/// beneath.
const HIT_TRANSPARENT: isize = -1;
/// The notice's timer.
const NOTICE_TIMER: usize = 1;

/// Colours, as Windows takes them (`0x00BBGGRR`).
mod colour {
    /// The strip's ground: Tiddy's dark ground.
    pub const STRIP: u32 = 0x0010_0E0E;
    pub const INK: u32 = 0x00F4_F2F2;
    pub const MID: u32 = 0x00A6_A0A0;
    pub const CHIP_EDGE: u32 = 0x0048_4444;
    /// The gold of the Interacting frame and chip.
    pub const GOLD: u32 = 0x003C_C4E6;
    pub const ON_GOLD: u32 = 0x000A_0808;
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
    /// The gold frame and its chip; the window's region is the frame.
    Frame {
        chip: Vec<u16>,
        chip_rect: RECT,
        scale: f32,
    },
    /// A line of text on a dark pill.
    Notice { text: Vec<u16>, scale: f32 },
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
            unsafe {
                let _ = KillTimer(Some(window), NOTICE_TIMER);
                let _ = DestroyWindow(window);
            }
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
                DefWindowProcW(window, message, wparam, lparam)
            }
        }
        // SAFETY: passed on exactly as Windows gave them.
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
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
            Some(Paint::Frame {
                chip,
                chip_rect,
                scale,
            }) => {
                fill(&client, colour::GOLD);
                let chip_font = font(10.5, *scale, true);
                let old = SelectObject(dc, HGDIOBJ(chip_font.0));
                let _ = SetTextColor(dc, COLORREF(colour::ON_GOLD));
                let mut chip_box = *chip_rect;
                let mut chip_text = chip.clone();
                DrawTextW(
                    dc,
                    &mut chip_text,
                    &mut chip_box,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                );
                SelectObject(dc, old);
                let _ = DeleteObject(chip_font.into());
            }
            Some(Paint::Notice { text, scale }) => {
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

/// The live picture of the reference on Tiddy's own Peek screen: a
/// thumbnail Windows composes into Tiddy's window, over what egui draws
/// there. Let go as soon as the screen is left or the panel closes.
pub struct Preview {
    thumbnail: isize,
    source: isize,
    shown: Option<(Rect, Rect)>,
}

impl Preview {
    /// Registers `source` to be shown in `own`. Nothing is shown until
    /// `place`.
    pub fn new(own: isize, source: isize) -> Option<Self> {
        // SAFETY: both handles are checked by Windows; the thumbnail is
        // unregistered in Drop.
        let thumbnail =
            unsafe { DwmRegisterThumbnail(window::handle(own), window::handle(source)) }.ok()?;
        Some(Preview {
            thumbnail,
            source,
            shown: None,
        })
    }

    /// The window shown.
    pub fn source(&self) -> isize {
        self.source
    }

    /// Shows the page area `page` of the source in `destination`, in
    /// pixels of Tiddy's window. Does nothing when both are unchanged.
    pub fn place(&mut self, destination: Rect, page: Rect) {
        if self.shown == Some((destination, page)) {
            return;
        }
        self.shown = Some((destination, page));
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
        // SAFETY: a registered thumbnail with complete properties.
        unsafe {
            let _ = DwmUpdateThumbnailProperties(self.thumbnail, &properties);
        }
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        // SAFETY: registered in `new` and let go once.
        unsafe {
            let _ = DwmUnregisterThumbnail(self.thumbnail);
        }
    }
}

/// How thick the gold frame is, in points.
pub const FRAME_POINTS: f32 = 3.0;

/// The gold frame round a reference being interacted with, and its chip.
pub struct Frame {
    window: isize,
}

impl Frame {
    /// Makes and shows the frame round `inner`, with `chip` on its top edge.
    pub fn show(inner: Rect, chip: &str, scale: f32) -> Option<Self> {
        let edge = (FRAME_POINTS * scale).round().max(2.0) as i32;
        let chip_h = (22.0 * scale).round() as i32;
        let chip_w = ((chip.chars().count() as f32 * 6.6 + 28.0) * scale).round() as i32;
        let outer = Rect::new(
            inner.left - edge,
            inner.top - edge,
            inner.right + edge,
            inner.bottom + edge,
        );
        // The chip hangs from the top edge, in the middle, inside the frame.
        let chip_left = (outer.width() - chip_w) / 2;
        let chip_rect = RECT {
            left: chip_left,
            top: 0,
            right: chip_left + chip_w,
            bottom: chip_h,
        };
        let made = make(
            outer,
            255,
            false,
            Paint::Frame {
                chip: wide(chip),
                chip_rect,
                scale,
            },
        )?;
        // SAFETY: regions made here; the combined one is handed to the
        // window, which owns it from then on.
        unsafe {
            let ring = CreateRectRgn(0, 0, outer.width(), outer.height());
            let hole = CreateRectRgn(edge, edge, outer.width() - edge, outer.height() - edge);
            let _ = CombineRgn(
                Some(ring),
                Some(ring),
                Some(hole),
                windows::Win32::Graphics::Gdi::RGN_DIFF,
            );
            let corner = (8.0 * scale) as i32;
            let tab = CreateRoundRectRgn(
                chip_rect.left,
                -corner,
                chip_rect.right,
                chip_rect.bottom,
                corner * 2,
                corner * 2,
            );
            let _ = CombineRgn(Some(ring), Some(ring), Some(tab), RGN_OR);
            let _ = DeleteObject(hole.into());
            let _ = DeleteObject(tab.into());
            SetWindowRgn(window::handle(made), Some(ring), false);
        }
        show_on_top(made, outer);
        Some(Frame { window: made })
    }

    /// Puts the frame back above every other topmost window.
    pub fn raise(&self) {
        if let Some(rect) = window::rect(self.window) {
            show_on_top(self.window, rect);
        }
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        destroy(self.window);
    }
}

/// Shows `text` for a few seconds at the top of `display`, then takes it
/// away by itself.
pub fn notice(display: Rect, text: &str, scale: f32) {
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
        },
    ) else {
        return;
    };
    show_on_top(made, rect);
    // SAFETY: our own window; the timer ends with it.
    unsafe {
        SetTimer(Some(window::handle(made)), NOTICE_TIMER, 4000, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
