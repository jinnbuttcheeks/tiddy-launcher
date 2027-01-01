//! The launcher window and the display it covers.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::mpsc::Sender;

use eframe::egui;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{CreateRectRgn, SetWindowRgn};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetSystemMetrics, GetWindowThreadProcessId, IsHungAppWindow, IsIconic,
    SHOW_WINDOW_CMD, SM_CXSCREEN, SM_CYSCREEN, SW_HIDE, SW_RESTORE, SW_SHOWNOACTIVATE,
    SetForegroundWindow, ShowWindow, ShowWindowAsync,
};

use crate::diagnostics::{Kind, note};

/// Size of the primary display in egui points, and its scale factor.
pub fn primary_display() -> ([f32; 2], f32) {
    // SAFETY: these calls take no pointers and have no preconditions.
    let (w, h, dpi) = unsafe {
        (
            GetSystemMetrics(SM_CXSCREEN),
            GetSystemMetrics(SM_CYSCREEN),
            GetDpiForSystem(),
        )
    };
    let scale = (dpi as f32 / 96.0).max(1.0);
    ([w as f32 / scale, h as f32 / scale], scale)
}

/// "No border", for `DWMWA_BORDER_COLOR`.
const DWM_COLOR_NONE: u32 = 0xFFFF_FFFE;

/// State shared between the interface and the background threads.
#[derive(Default)]
struct Shared {
    /// The last window in front that was not Tiddy, to hand the keyboard back to.
    previous: AtomicIsize,
    /// True while the window is hidden for a full-screen program.
    hidden: AtomicBool,
    /// True while the pill's panel is open.
    panel_open: AtomicBool,
    /// The owner asked for Tiddy and the interface has not answered yet.
    /// Until it has, the window is not hidden for a full-screen program.
    summoned: AtomicBool,
}

/// A handle to Tiddy's window that other threads can use.
///
/// It talks to Windows directly, so it works even when the interface thread
/// is not running its update loop.
#[derive(Clone)]
pub struct Win {
    hwnd: isize,
    ctx: egui::Context,
    /// In pill mode, where requests to open or close the panel are sent.
    home: Option<Sender<()>>,
    shared: Arc<Shared>,
}

impl Win {
    /// Captures the window created by eframe.
    pub fn new(cc: &eframe::CreationContext<'_>) -> Option<Self> {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let handle = cc.window_handle().ok()?;
        match handle.as_raw() {
            RawWindowHandle::Win32(win32) => Some(Self {
                hwnd: win32.hwnd.get(),
                ctx: cc.egui_ctx.clone(),
                home: None,
                shared: Arc::default(),
            }),
            _ => None,
        }
    }

    /// Stops Windows drawing its own thin border and rounded corners round
    /// the window. Windows 11 adds both to every top-level window, which
    /// showed as a box around the panel.
    pub fn remove_system_frame(&self) {
        // SAFETY: each call passes a pointer to a value of exactly the size
        // given, for attributes that take a 32-bit value.
        unsafe {
            let none = DWM_COLOR_NONE;
            let _ = DwmSetWindowAttribute(
                self.handle(),
                DWMWA_BORDER_COLOR,
                (&raw const none).cast(),
                4,
            );
            let square = DWMWCP_DONOTROUND.0;
            let _ = DwmSetWindowAttribute(
                self.handle(),
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&raw const square).cast(),
                4,
            );
        }
    }

    /// Keeps the window's own Windows drawing surface black, so that only
    /// what the graphics card draws shows. The card's picture is put on
    /// screen through DirectComposition, above that surface, and Windows
    /// shows a black surface as fully see-through because the window was
    /// created transparent. Left alone, the surface would be filled with the
    /// window class's background and show as an opaque box behind the panel.
    ///
    /// It also makes the drawing surface cover the whole window. For a
    /// window without a title bar, winit keeps one row of pixels at the top
    /// for Windows' own frame, to get a drop shadow; Windows draws that row
    /// as an opaque light line across the top of the pill and the panel.
    pub fn keep_surface_black(&self) {
        use windows::Win32::UI::Shell::SetWindowSubclass;
        use windows::Win32::UI::WindowsAndMessaging::{
            SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos,
        };
        // SAFETY: the handle is Tiddy's own window, created on this thread,
        // and the procedure is a plain function that lives for the whole
        // program.
        unsafe {
            let _ = SetWindowSubclass(self.handle(), Some(black_surface_proc), 1, 0);
            // Has Windows work out the window's frame again, now through
            // the procedure above.
            let _ = SetWindowPos(
                self.handle(),
                None,
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
            fill_black(self.handle());
        }
    }

    /// Cuts the window to a plain rectangle, given in pixels from the
    /// window's corner as `(left, top, right, bottom)`. The panel draws its
    /// own rounded corners, which are see-through outside the curve; the
    /// rectangle is there so that clicks beside the pill reach whatever is
    /// underneath.
    pub fn set_shape(&self, shape: (i32, i32, i32, i32)) {
        self.set_shape_with_hole(shape, None);
    }

    /// Like `set_shape`, with `hole` cut out of the shape: there the window
    /// is neither drawn nor hit, so the window below it shows and takes the
    /// pointer. All rectangles are in pixels within the window.
    pub fn set_shape_with_hole(
        &self,
        shape: (i32, i32, i32, i32),
        hole: Option<(i32, i32, i32, i32)>,
    ) {
        use windows::Win32::Graphics::Gdi::{CombineRgn, DeleteObject, RGN_DIFF};
        let (left, top, right, bottom) = shape;
        // SAFETY: the regions are created here; the hole's region is freed
        // after it is combined, and the shape's region is handed to the
        // window, which owns it from then on.
        unsafe {
            let region = CreateRectRgn(left, top, right, bottom);
            if let Some((hole_left, hole_top, hole_right, hole_bottom)) = hole {
                let cut = CreateRectRgn(hole_left, hole_top, hole_right, hole_bottom);
                CombineRgn(Some(region), Some(region), Some(cut), RGN_DIFF);
                let _ = DeleteObject(cut.into());
            }
            SetWindowRgn(self.handle(), Some(region), true);
        }
    }

    /// Gives the window `size` points at the top centre of its display, and
    /// keeps it there. See [`crate::placement`].
    pub fn hang(&self, size: (f32, f32)) {
        crate::placement::hang(self.handle(), size);
    }

    /// Puts the window right if it is not where it was last hung.
    pub fn check_place(&self) {
        crate::placement::check(self.handle());
    }

    /// Where the window is on the desktop, in pixels, as
    /// `(x, y, width, height)`.
    pub fn screen_rect(&self) -> Option<(i32, i32, i32, i32)> {
        use windows::Win32::Foundation::RECT;
        use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;
        let mut rect = RECT::default();
        // SAFETY: the handle is Tiddy's own window and the rectangle is a
        // local that Windows fills.
        unsafe { GetWindowRect(self.handle(), &mut rect) }.ok()?;
        Some((
            rect.left,
            rect.top,
            rect.right - rect.left,
            rect.bottom - rect.top,
        ))
    }

    /// The bounding box of the region the window is cut to, in pixels from
    /// the window's corner as `(left, top, right, bottom)`; `None` when the
    /// window has no region. For the control test hook's report.
    pub fn region_box(&self) -> Option<(i32, i32, i32, i32)> {
        use windows::Win32::Foundation::RECT;
        use windows::Win32::Graphics::Gdi::{GDI_ERROR, GetWindowRgnBox};
        let mut rect = RECT::default();
        // SAFETY: the handle is Tiddy's own window and the rectangle is a
        // local that Windows fills.
        let kind = unsafe { GetWindowRgnBox(self.handle(), &mut rect) };
        // 0 is ERROR: the window has no region.
        if kind.0 == 0 || kind.0 == GDI_ERROR {
            return None;
        }
        Some((rect.left, rect.top, rect.right, rect.bottom))
    }

    /// True while the window is in the topmost band. For the control test
    /// hook's report.
    pub fn is_topmost(&self) -> bool {
        use windows::Win32::UI::WindowsAndMessaging::{
            GWL_EXSTYLE, GetWindowLongPtrW, WS_EX_TOPMOST,
        };
        // SAFETY: the handle is Tiddy's own window.
        let style = unsafe { GetWindowLongPtrW(self.handle(), GWL_EXSTYLE) } as u32;
        style & WS_EX_TOPMOST.0 != 0
    }

    /// True while Windows shows the window.
    pub fn is_visible(&self) -> bool {
        use windows::Win32::UI::WindowsAndMessaging::IsWindowVisible;
        // SAFETY: the handle is Tiddy's own window.
        unsafe { IsWindowVisible(self.handle()) }.as_bool()
    }

    /// Makes the home hotkey and the controller chord ask the pill to open or
    /// close, by sending on `requests`, instead of raising a full-screen window.
    pub fn with_home_requests(mut self, requests: Sender<()>) -> Self {
        self.home = Some(requests);
        self
    }

    fn handle(&self) -> HWND {
        HWND(self.hwnd as *mut _)
    }

    /// The raw window handle, for comparing with other windows.
    pub fn raw(&self) -> isize {
        self.hwnd
    }

    /// The owner asked for Tiddy: the home hotkey or the controller chord.
    pub fn come_home(&self) {
        match &self.home {
            Some(requests) => {
                self.summon();
                let _ = requests.send(());
            }
            None => bring_to_front(self.hwnd),
        }
        self.ctx.request_repaint();
    }

    /// True while Tiddy is the window the owner is using.
    pub fn is_in_front(&self) -> bool {
        // SAFETY: GetForegroundWindow takes no arguments.
        unsafe { GetForegroundWindow() }.0 as isize == self.hwnd
    }

    /// The interface's context, which any thread can wake.
    pub fn context(&self) -> &egui::Context {
        &self.ctx
    }

    /// Asks the interface to draw a frame, from any thread.
    pub fn request_repaint(&self) {
        self.ctx.request_repaint();
    }

    /// Records the window in front, unless it is Tiddy, so the keyboard can
    /// be handed back to it later.
    pub fn note_foreground(&self) {
        // SAFETY: GetForegroundWindow takes no arguments.
        let front = unsafe { GetForegroundWindow() }.0 as isize;
        if front != 0 && front != self.hwnd && !crate::peek::window::guest_in_front() {
            self.shared.previous.store(front, Ordering::Relaxed);
        }
    }

    /// The window that was in front before the panel took the keyboard, or
    /// 0 if none has been seen.
    pub fn previous_foreground(&self) -> isize {
        self.shared.previous.load(Ordering::Relaxed)
    }

    /// Takes the keyboard for the panel. Returns false if Windows refused.
    pub fn take_focus(&self) -> bool {
        self.note_foreground();
        // SAFETY: the handles are Tiddy's own window and whatever window is
        // in front; both calls tolerate a window that has since closed.
        unsafe {
            let _ = SetForegroundWindow(self.handle());
            if self.is_in_front() {
                return true;
            }
            // Windows refuses a request that does not follow the owner's own
            // input, such as one from the controller thread. Joining the
            // input queue of the window in front makes the request count as
            // coming from it.
            let front = GetForegroundWindow();
            let front_thread = GetWindowThreadProcessId(front, None);
            let this_thread = GetCurrentThreadId();
            // Joined to a window that hangs, this thread would hang too.
            if front_thread != 0 && front_thread != this_thread && !IsHungAppWindow(front).as_bool() {
                let _ = AttachThreadInput(this_thread, front_thread, true);
                let _ = SetForegroundWindow(self.handle());
                let _ = AttachThreadInput(this_thread, front_thread, false);
            }
        }
        self.is_in_front()
    }

    /// Hands the keyboard back to the window that had it before the panel
    /// opened, if that window still exists.
    pub fn give_focus_back(&self) {
        let previous = self.shared.previous.load(Ordering::Relaxed);
        if previous == 0 || !self.is_in_front() {
            return;
        }
        // A window that has been hidden since must not get the keyboard: what
        // is typed would go nowhere anybody can see.
        if crate::peek::window::exists(previous) && crate::peek::window::is_visible(previous) {
            // A full-screen game minimizes itself when it loses the
            // keyboard, so it is brought back up as well as put in front.
            bring_to_front(previous);
        }
    }

    /// The owner asks for Tiddy, which is about to be told. The pill may be
    /// hidden for a full-screen program; it has to be showing before it can
    /// be given frames to draw, and stay so until it has [`answered`].
    ///
    /// [`answered`]: Self::answered
    pub fn summon(&self) {
        self.shared.summoned.store(true, Ordering::SeqCst);
        self.show_quietly();
    }

    /// The interface is about to take in whatever the owner asked for.
    pub fn answered(&self) {
        if self.shared.summoned.swap(false, Ordering::SeqCst) {
            crate::quiet::ring();
        }
    }

    /// Whether the owner has asked for Tiddy and it has not answered yet.
    pub fn is_summoned(&self) -> bool {
        self.shared.summoned.load(Ordering::SeqCst)
    }

    /// Hides the window without closing it, unless the owner asks for it at
    /// this very moment.
    pub fn hide(&self) {
        self.shared.hidden.store(true, Ordering::SeqCst);
        self.show_as(SW_HIDE);
        note(Kind::Window, || "hidden for a full-screen program".to_owned());
        crate::quiet::ring();
        // Whoever asked just before saw a window that was not hidden yet, or
        // had it shown before it was hidden. Asked for last, showing wins.
        if self.is_summoned() {
            self.shared.hidden.store(false, Ordering::SeqCst);
            self.show_as(SW_SHOWNOACTIVATE);
        }
    }

    /// Shows the window without taking the keyboard from the window in use.
    pub fn show_quietly(&self) {
        if !self.shared.hidden.swap(false, Ordering::SeqCst) {
            return;
        }
        self.show_as(SW_SHOWNOACTIVATE);
        note(Kind::Window, || "shown again".to_owned());
        crate::quiet::ring();
    }

    /// Hides or shows the window. From another thread it is asked for and
    /// not waited for, so that a busy interface never holds that thread up.
    fn show_as(&self, how: SHOW_WINDOW_CMD) {
        // SAFETY: the handle is Tiddy's own window.
        unsafe {
            let own = GetWindowThreadProcessId(self.handle(), None) == GetCurrentThreadId();
            let _ = if own {
                ShowWindow(self.handle(), how)
            } else {
                ShowWindowAsync(self.handle(), how)
            };
        }
    }

    /// True while the window is hidden for a full-screen program.
    pub fn is_hidden(&self) -> bool {
        self.shared.hidden.load(Ordering::SeqCst)
    }

    /// Tells the background threads whether the panel is open.
    pub fn set_panel_open(&self, open: bool) {
        if self.shared.panel_open.swap(open, Ordering::Relaxed) != open {
            crate::quiet::ring();
        }
    }

    /// True while the pill's panel is open.
    pub fn panel_open(&self) -> bool {
        self.shared.panel_open.load(Ordering::Relaxed)
    }
}

/// The most UTF-16 units read from the clipboard. A paste only ever fills
/// a short field, so anything past this is never looked at.
const CLIPBOARD_MAX_UNITS: usize = 64 * 1024;
/// How many times opening the clipboard is tried, 10 ms apart.
const CLIPBOARD_TRIES: usize = 5;

/// The clipboard's text, if it holds any.
///
/// Called only when the owner presses the paste keys while a text field is
/// being edited; Tiddy never watches the clipboard. Text longer than
/// [`CLIPBOARD_MAX_UNITS`] is cut short.
pub fn clipboard_text() -> Option<String> {
    use windows::Win32::System::DataExchange::{CloseClipboard, OpenClipboard};
    // Another program may hold the clipboard for a moment, as clipboard
    // history does right after a copy: a few short tries ride that out.
    let opened = (0..CLIPBOARD_TRIES).any(|attempt| {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        // SAFETY: opening the clipboard takes no pointers.
        unsafe { OpenClipboard(None) }.is_ok()
    });
    if !opened {
        return None;
    }
    // SAFETY: the clipboard is open on this thread, and is closed again
    // right after the read.
    unsafe {
        let text = read_clipboard_text();
        let _ = CloseClipboard();
        text
    }
}

/// Puts `text` on the clipboard, in place of what is there. Called only
/// when the owner chooses to copy something. False if it could not be done.
pub fn set_clipboard_text(text: &str) -> bool {
    use windows::Win32::Foundation::{GlobalFree, HANDLE};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
    use windows::Win32::System::Ole::CF_UNICODETEXT;
    let units: Vec<u16> = text.encode_utf16().chain([0]).collect();
    let opened = (0..CLIPBOARD_TRIES).any(|attempt| {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        // SAFETY: opening the clipboard takes no pointers.
        unsafe { OpenClipboard(None) }.is_ok()
    });
    if !opened {
        return false;
    }
    // SAFETY: the clipboard is open on this thread until it is closed below.
    // The memory is as large as what is copied into it, and belongs to
    // Windows once it has been handed over; until then it is freed here.
    unsafe {
        let copy = || {
            let memory = GlobalAlloc(GMEM_MOVEABLE, units.len() * 2).ok()?;
            let data = GlobalLock(memory).cast::<u16>();
            if data.is_null() {
                let _ = GlobalFree(Some(memory));
                return None;
            }
            std::ptr::copy_nonoverlapping(units.as_ptr(), data, units.len());
            let _ = GlobalUnlock(memory);
            let handed = EmptyClipboard().is_ok()
                && SetClipboardData(u32::from(CF_UNICODETEXT.0), Some(HANDLE(memory.0))).is_ok();
            if !handed {
                let _ = GlobalFree(Some(memory));
            }
            handed.then_some(())
        };
        let done = copy().is_some();
        let _ = CloseClipboard();
        done
    }
}

/// Reads the open clipboard's Unicode text.
///
/// # Safety
///
/// The clipboard must be open on this thread.
unsafe fn read_clipboard_text() -> Option<String> {
    use windows::Win32::Foundation::HGLOBAL;
    use windows::Win32::System::DataExchange::GetClipboardData;
    use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    use windows::Win32::System::Ole::CF_UNICODETEXT;
    // SAFETY: the clipboard is open, so the handle it gives stays valid
    // until it is closed; the memory is read only between GlobalLock and
    // GlobalUnlock, and never past the size Windows reports for it.
    unsafe {
        let handle = GetClipboardData(u32::from(CF_UNICODETEXT.0)).ok()?;
        let memory = HGLOBAL(handle.0);
        let units = (GlobalSize(memory) / 2).min(CLIPBOARD_MAX_UNITS);
        let data = GlobalLock(memory).cast::<u16>();
        if data.is_null() {
            return None;
        }
        let slice = std::slice::from_raw_parts(data, units);
        let end = slice.iter().position(|&unit| unit == 0).unwrap_or(units);
        let text = String::from_utf16_lossy(&slice[..end]);
        let _ = GlobalUnlock(memory);
        Some(text)
    }
}

fn bring_to_front(hwnd: isize) {
    let hwnd = HWND(hwnd as *mut _);
    // SAFETY: the handle came from a live window; these calls tolerate a
    // handle whose window has since closed.
    unsafe {
        if IsIconic(hwnd).as_bool() {
            // Never waited for: a window that hangs, or has only just begun
            // to, would hang this thread too.
            let _ = ShowWindowAsync(hwnd, SW_RESTORE);
        }
        let _ = SetForegroundWindow(hwnd);
    }
}

/// Fills the window's Windows drawing surface with black, which shows as
/// see-through.
///
/// # Safety
///
/// `hwnd` must be a live window.
unsafe fn fill_black(hwnd: HWND) {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::{
        BLACK_BRUSH, FillRect, GetDC, GetStockObject, HBRUSH, ReleaseDC,
    };
    use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
    let mut rect = RECT::default();
    // SAFETY: the caller promises a live window; the device context is
    // released before returning, and stock brushes need no freeing.
    unsafe {
        if GetClientRect(hwnd, &mut rect).is_err() {
            return;
        }
        let surface = GetDC(Some(hwnd));
        if surface.is_invalid() {
            return;
        }
        FillRect(surface, &rect, HBRUSH(GetStockObject(BLACK_BRUSH).0));
        ReleaseDC(Some(hwnd), surface);
    }
}

/// Added in front of the window's own message handling by
/// [`Win::keep_surface_black`]. Windows asks for the background to be
/// erased, and resizes the surface, at moments of its own choosing; each
/// time, the surface is filled black again. When Windows asks how much of
/// the window is frame, the answer is none, so the surface covers it all.
///
/// Windows still thinks the window has a frame to paint, and left to the
/// default handling it paints a classic title bar, with the window's name,
/// icon and buttons, across the top of the panel when the window is
/// activated or the theme changes. So nothing of the frame is ever painted:
/// the requests to paint it are answered without painting.
unsafe extern "system" fn black_surface_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    use windows::Win32::UI::Shell::DefSubclassProc;
    use windows::Win32::UI::WindowsAndMessaging::{
        IsZoomed, WM_ERASEBKGND, WM_NCACTIVATE, WM_NCCALCSIZE, WM_NCPAINT, WM_SIZE,
    };
    /// Undocumented: asks the window to draw its themed title bar.
    const WM_NCUAHDRAWCAPTION: u32 = 0x00AE;
    /// Undocumented: asks the window to draw its themed frame.
    const WM_NCUAHDRAWFRAME: u32 = 0x00AF;
    if crate::placement::before(hwnd, message, wparam) {
        return LRESULT(0);
    }
    // SAFETY: Windows calls this only for Tiddy's own, live window, and
    // passes every other message on unchanged.
    let answer = unsafe {
        match message {
            // Answering zero, with the proposed rectangle left as it is,
            // makes the whole window the drawing surface. A maximized
            // window, which Tiddy's never is, is left to winit.
            WM_NCCALCSIZE if wparam.0 != 0 && !IsZoomed(hwnd).as_bool() => LRESULT(0),
            // The frame is never painted, by any of the routes Windows
            // uses to paint it.
            WM_NCPAINT | WM_NCUAHDRAWCAPTION | WM_NCUAHDRAWFRAME => LRESULT(0),
            // Activation is still recorded, but a last argument of -1 tells
            // the default handling not to repaint the frame to show it.
            WM_NCACTIVATE => DefSubclassProc(hwnd, message, wparam, LPARAM(-1)),
            WM_ERASEBKGND => {
                fill_black(hwnd);
                // Tells Windows the background has been erased.
                LRESULT(1)
            }
            WM_SIZE => {
                let result = DefSubclassProc(hwnd, message, wparam, lparam);
                fill_black(hwnd);
                result
            }
            _ => DefSubclassProc(hwnd, message, wparam, lparam),
        }
    };
    crate::placement::after(hwnd, message, wparam, lparam);
    answer
}

/// Where the pointer is on the desktop, in pixels.
pub fn cursor() -> Option<(i32, i32)> {
    let mut point = windows::Win32::Foundation::POINT::default();
    // SAFETY: a local the call writes to.
    unsafe { windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut point) }.ok()?;
    Some((point.x, point.y))
}
