//! The launcher window and the display it covers.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::mpsc::Sender;

use eframe::egui;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{CreateRoundRectRgn, SetWindowRgn};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetSystemMetrics, GetWindowThreadProcessId, IsIconic, IsWindow,
    SM_CXSCREEN, SM_CYSCREEN, SW_HIDE, SW_RESTORE, SW_SHOWNOACTIVATE, SetForegroundWindow,
    ShowWindow,
};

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

    /// Leaves the window out of screen captures, or puts it back in. While it
    /// is left out, a picture of the screen shows what is behind the window,
    /// which is how the panel photographs its own background.
    pub fn exclude_from_capture(&self, exclude: bool) {
        use windows::Win32::UI::WindowsAndMessaging::{
            SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE, WDA_NONE,
        };
        let affinity = if exclude {
            WDA_EXCLUDEFROMCAPTURE
        } else {
            WDA_NONE
        };
        // SAFETY: the handle is Tiddy's own window.
        unsafe {
            let _ = SetWindowDisplayAffinity(self.handle(), affinity);
        }
    }

    /// Cuts the window to a rounded rectangle, given in pixels from the
    /// window's corner as `(left, top, right, bottom, corner diameter)`.
    /// Nothing outside it is drawn or blurred, and clicks there pass through.
    pub fn set_shape(&self, shape: (i32, i32, i32, i32, i32)) {
        let (left, top, right, bottom, diameter) = shape;
        // SAFETY: the region is created here and handed to the window, which
        // owns it from then on.
        unsafe {
            let region = CreateRoundRectRgn(left, top, right, bottom, diameter, diameter);
            SetWindowRgn(self.handle(), Some(region), true);
        }
    }

    /// Moves and sizes the window, in pixels on the desktop, as
    /// `(x, y, width, height)`, without taking the keyboard.
    pub fn place(&self, rect: (i32, i32, i32, i32)) {
        use windows::Win32::UI::WindowsAndMessaging::{
            SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos,
        };
        let (x, y, width, height) = rect;
        // SAFETY: the handle is Tiddy's own window.
        unsafe {
            let _ = SetWindowPos(
                self.handle(),
                None,
                x,
                y,
                width,
                height,
                SWP_NOACTIVATE | SWP_NOZORDER,
            );
        }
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
                // The pill may be hidden for a full-screen program; it has to
                // be showing before it can be given frames to draw.
                self.show_quietly();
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

    /// Asks the interface to draw a frame, from any thread.
    pub fn request_repaint(&self) {
        self.ctx.request_repaint();
    }

    /// Records the window in front, unless it is Tiddy, so the keyboard can
    /// be handed back to it later.
    pub fn note_foreground(&self) {
        // SAFETY: GetForegroundWindow takes no arguments.
        let front = unsafe { GetForegroundWindow() }.0 as isize;
        if front != 0 && front != self.hwnd {
            self.shared.previous.store(front, Ordering::Relaxed);
        }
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
            if front_thread != 0 && front_thread != this_thread {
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
        // SAFETY: IsWindow accepts any value.
        if unsafe { IsWindow(Some(HWND(previous as *mut _))) }.as_bool() {
            // A full-screen game minimizes itself when it loses the
            // keyboard, so it is brought back up as well as put in front.
            bring_to_front(previous);
        }
    }

    /// Hides the window without closing it.
    pub fn hide(&self) {
        self.shared.hidden.store(true, Ordering::Relaxed);
        // SAFETY: the handle is Tiddy's own window.
        unsafe {
            let _ = ShowWindow(self.handle(), SW_HIDE);
        }
    }

    /// Shows the window without taking the keyboard from the window in use.
    pub fn show_quietly(&self) {
        if !self.shared.hidden.swap(false, Ordering::Relaxed) {
            return;
        }
        // SAFETY: the handle is Tiddy's own window.
        unsafe {
            let _ = ShowWindow(self.handle(), SW_SHOWNOACTIVATE);
        }
    }

    /// True while the window is hidden for a full-screen program.
    pub fn is_hidden(&self) -> bool {
        self.shared.hidden.load(Ordering::Relaxed)
    }

    /// Tells the background threads whether the panel is open.
    pub fn set_panel_open(&self, open: bool) {
        self.shared.panel_open.store(open, Ordering::Relaxed);
    }

    /// True while the pill's panel is open.
    pub fn panel_open(&self) -> bool {
        self.shared.panel_open.load(Ordering::Relaxed)
    }
}

fn bring_to_front(hwnd: isize) {
    let hwnd = HWND(hwnd as *mut _);
    // SAFETY: the handle came from a live window; these calls tolerate a
    // handle whose window has since closed.
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        let _ = SetForegroundWindow(hwnd);
    }
}
