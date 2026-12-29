//! Peek's browser: a second, small Tiddy process that owns one plain window
//! with a web page in it and nothing else.
//!
//! It is a process of its own because Tiddy may run with administrator
//! rights and web pages must not: Tiddy starts it as the owner's ordinary
//! programs are started, and it refuses to run with more. The window has no
//! frame and no taskbar button. Tiddy places it under the hole it cuts in
//! its panel; this process only shows, hides and fills it.
//!
//! While its window is hidden the page is paused. The process ends when
//! Tiddy asks, when Tiddy is gone, or after [`UNUSED`] without being shown.

use std::cell::{Cell, RefCell};
use std::ffi::OsString;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    COLORREF, CloseHandle, HANDLE, HWND, LPARAM, LRESULT, RECT, WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CLEARTYPE_QUALITY, CreateFontW, CreateSolidBrush, DT_CENTER, DT_NOPREFIX,
    DT_SINGLELINE, DT_VCENTER, DeleteObject, DrawTextW, EndPaint, FW_SEMIBOLD, FillRect, HGDIOBJ,
    InvalidateRect, PAINTSTRUCT, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{INFINITE, OpenProcess, PROCESS_SYNCHRONIZE};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GetClientRect, IDC_ARROW, IsWindow, LoadCursorW, MSG, MWMO_INPUTAVAILABLE,
    MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, PostQuitMessage, QS_ALLINPUT,
    RegisterClassW, SW_HIDE, SW_SHOWNA, SetTimer, SetWindowTextW, ShowWindow, TranslateMessage,
    WM_CLOSE, WM_COPYDATA, WM_DESTROY, WM_ERASEBKGND, WM_MOVE, WM_PAINT, WM_QUIT, WM_SETFOCUS,
    WM_SIZE, WM_TIMER, WNDCLASSW, WS_CLIPCHILDREN, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{HSTRING, PCWSTR, w};

use super::browser::{self, ADDRESS, HIDE, SHOW, YIELD};
use super::web::{self, Event, Web};
use super::window;

/// How long the page is kept, paused, without being shown.
const UNUSED: Duration = Duration::from_secs(20 * 60);
/// How often the hidden browser checks whether it is still needed, in
/// milliseconds.
const CHECK_MS: u32 = 30_000;
/// The same, when Windows does not let it wait for Tiddy to end.
const CHECK_OFTEN_MS: u32 = 2_000;

/// Colours as Windows takes them, blue first: the ground and the words shown
/// until the page is there.
const GROUND: COLORREF = COLORREF(0x001A_1614);
const WORDS: COLORREF = COLORREF(0x00B8_B0AA);

struct Host {
    window: Cell<isize>,
    /// Tiddy's window and process.
    owner: isize,
    process: u32,
    web: RefCell<Option<Web>>,
    /// The address asked for last.
    address: RefCell<String>,
    /// Tiddy wants the window seen.
    shown: Cell<bool>,
    /// The page asked for has something to show.
    ready: Cell<bool>,
    hidden_since: Cell<Instant>,
    problem: RefCell<Option<String>>,
}

thread_local! {
    static HOST: RefCell<Option<Rc<Host>>> = const { RefCell::new(None) };
}

fn host() -> Option<Rc<Host>> {
    HOST.with(|host| host.borrow().clone())
}

/// Runs the browser until it is no longer needed. `arguments` are those
/// [`browser::arguments`] made. Returns the exit code.
pub fn run(arguments: &[OsString]) -> i32 {
    let Some(start) = browser::read_arguments(arguments) else {
        return 2;
    };
    if crate::trimmer::windows::is_elevated() {
        return 3;
    }
    // SAFETY: called once, before this process makes any window; both fail
    // harmlessly.
    unsafe {
        let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        );
        let _ = windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
        );
    }
    let host = Rc::new(Host {
        window: Cell::new(0),
        owner: start.owner,
        process: start.process,
        web: RefCell::default(),
        address: RefCell::default(),
        shown: Cell::new(false),
        ready: Cell::new(false),
        hidden_since: Cell::new(Instant::now()),
        problem: RefCell::default(),
    });
    HOST.with(|slot| *slot.borrow_mut() = Some(Rc::clone(&host)));
    let Some(made) = make_window(&start.class) else {
        return 4;
    };
    host.window.set(made);
    let folder: PathBuf = start.folder;
    let _ = std::fs::create_dir_all(&folder);
    let told = Rc::clone(&host);
    web::start(made, &folder, Rc::new(move |event| told.event(event)));

    // SAFETY: only the right to wait for Tiddy to end is asked for; the
    // handle is closed below.
    let tiddy = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, start.process) }.ok();
    let often = if tiddy.is_some() {
        CHECK_MS
    } else {
        CHECK_OFTEN_MS
    };
    // SAFETY: a timer on this thread's own window.
    unsafe {
        SetTimer(Some(window::handle(made)), 1, often, None);
    }
    pump(tiddy);
    if let Some(tiddy) = tiddy {
        // SAFETY: opened above, closed once.
        unsafe {
            let _ = CloseHandle(tiddy);
        }
    }
    0
}

/// The message loop. Ends with the window, or closes it when Tiddy ends.
fn pump(tiddy: Option<HANDLE>) {
    let mut waiting: Vec<HANDLE> = tiddy.into_iter().collect();
    let mut message = MSG::default();
    loop {
        // SAFETY: the handle is live for the whole loop; `message` is a
        // local.
        unsafe {
            let woke = MsgWaitForMultipleObjectsEx(
                Some(&waiting),
                INFINITE,
                QS_ALLINPUT,
                MWMO_INPUTAVAILABLE,
            );
            if !waiting.is_empty() && woke == WAIT_OBJECT_0 {
                waiting.clear();
                if let Some(host) = host() {
                    host.close();
                }
            }
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                if message.message == WM_QUIT {
                    return;
                }
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }
}

fn make_window(class: &str) -> Option<isize> {
    let class = HSTRING::from(class);
    // SAFETY: the strings outlive the calls; the window belongs to this
    // thread.
    unsafe {
        let module = GetModuleHandleW(None).ok()?;
        let made = WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: module.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: PCWSTR(class.as_ptr()),
            ..Default::default()
        };
        if RegisterClassW(&made) == 0 {
            return None;
        }
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            &class,
            w!("Tiddy Peek"),
            WS_POPUP | WS_CLIPCHILDREN,
            0,
            0,
            1280,
            800,
            None,
            None,
            Some(module.into()),
            None,
        )
        .ok()
        .map(window::raw)
    }
}

impl Host {
    fn event(&self, event: Event) {
        match event {
            Event::Ready(web) => {
                let mut client = RECT::default();
                // SAFETY: a local the call writes to.
                unsafe {
                    let _ = GetClientRect(window::handle(self.window.get()), &mut client);
                }
                web.resize(client.right, client.bottom);
                *self.web.borrow_mut() = Some(web.clone());
                let address = self.address.borrow().clone();
                if !address.is_empty() {
                    web.go(&address);
                }
                self.update();
            }
            Event::Failed(why) => {
                *self.problem.borrow_mut() = Some(why);
                self.repaint();
            }
            Event::Content => {
                if !self.ready.replace(true) {
                    self.update();
                }
            }
            Event::Title(title) => {
                // SAFETY: this thread's own window; the string outlives the
                // call.
                unsafe {
                    let _ = SetWindowTextW(
                        window::handle(self.window.get()),
                        &HSTRING::from(title.trim()),
                    );
                }
            }
            Event::Gone => {
                self.web.borrow_mut().take();
                self.close();
            }
        }
    }

    fn web(&self) -> Option<Web> {
        self.web.borrow().clone()
    }

    fn go(&self, address: String) {
        *self.address.borrow_mut() = address.clone();
        if let Some(web) = self.web()
            && web.go(&address)
        {
            // The page before it is not shown under the new page's name.
            self.ready.set(false);
            self.update();
            self.repaint();
        }
    }

    /// Draws or pauses the page, as wanted now.
    fn update(&self) {
        if let Some(web) = self.web() {
            web.set_drawn(self.shown.get() && self.ready.get());
            if !self.shown.get() {
                web.pause();
            }
        }
    }

    fn show(&self, shown: bool) {
        self.shown.set(shown);
        if !shown {
            self.hidden_since.set(Instant::now());
        }
        // SAFETY: this thread's own window.
        unsafe {
            let _ = ShowWindow(
                window::handle(self.window.get()),
                if shown { SW_SHOWNA } else { SW_HIDE },
            );
        }
        self.update();
    }

    /// A slow look at whether this process is still needed.
    fn check(&self) {
        // SAFETY: IsWindow accepts any value.
        let tiddy_gone = !unsafe { IsWindow(Some(window::handle(self.owner))) }.as_bool();
        let unused = !self.shown.get() && self.hidden_since.get().elapsed() >= UNUSED;
        if tiddy_gone || unused {
            self.close();
        } else if !self.shown.get() {
            // A page that was still loading could not be paused before.
            self.update();
        }
    }

    fn close(&self) {
        let web = self.web.borrow_mut().take();
        if let Some(web) = web {
            web.close();
        }
        // SAFETY: this thread's own window.
        unsafe {
            let _ = DestroyWindow(window::handle(self.window.get()));
        }
    }

    fn repaint(&self) {
        // SAFETY: this thread's own window.
        unsafe {
            let _ = InvalidateRect(Some(window::handle(self.window.get())), None, false);
        }
    }

    /// What the window says until the page covers it.
    fn words(&self) -> String {
        match &*self.problem.borrow() {
            Some(why) => format!("Windows could not start its web view: {why}"),
            None => "Opening\u{2026}".to_owned(),
        }
    }

    fn paint(&self, target: HWND) {
        let mut words: Vec<u16> = self.words().encode_utf16().collect();
        // SAFETY: everything made here is let go here, and the paint is
        // begun and ended on this thread's own window.
        unsafe {
            let mut paint = PAINTSTRUCT::default();
            let dc = BeginPaint(target, &mut paint);
            let mut client = RECT::default();
            let _ = GetClientRect(target, &mut client);
            let ground = CreateSolidBrush(GROUND);
            FillRect(dc, &client, ground);
            let _ = DeleteObject(HGDIOBJ(ground.0));
            let font = CreateFontW(
                -(18 * GetDpiForWindow(target) as i32 / 96),
                0,
                0,
                0,
                FW_SEMIBOLD.0 as i32,
                0,
                0,
                0,
                Default::default(),
                Default::default(),
                Default::default(),
                CLEARTYPE_QUALITY,
                0,
                w!("Segoe UI"),
            );
            let before = SelectObject(dc, HGDIOBJ(font.0));
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, WORDS);
            DrawTextW(
                dc,
                &mut words,
                &mut client,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
            SelectObject(dc, before);
            let _ = DeleteObject(HGDIOBJ(font.0));
            let _ = EndPaint(target, &paint);
        }
    }
}

/// The address in a request from Tiddy, checked as if the owner had just
/// typed it: any program of the owner's could send one.
///
/// # Safety
/// `data` must be the parameter of a `WM_COPYDATA` message being handled.
unsafe fn address_in(data: LPARAM) -> Option<String> {
    // SAFETY: Windows keeps the structure and its copied bytes valid while
    // the message is handled; the length is in bytes.
    let units: Vec<u16> = unsafe {
        let data = (data.0 as *const COPYDATASTRUCT).as_ref()?;
        if data.dwData != ADDRESS || data.lpData.is_null() {
            return None;
        }
        std::slice::from_raw_parts(data.lpData.cast::<u8>(), data.cbData as usize)
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect()
    };
    super::store::validate_address(&String::from_utf16(&units).ok()?).ok()
}

unsafe extern "system" fn procedure(
    target: HWND,
    message: u32,
    wide: WPARAM,
    long: LPARAM,
) -> LRESULT {
    if let Some(host) = host()
        && host.window.get() == window::raw(target)
    {
        match message {
            SHOW => host.show(true),
            HIDE => host.show(false),
            // SAFETY: takes a process id and fails harmlessly.
            YIELD => unsafe {
                let _ = AllowSetForegroundWindow(host.process);
            },
            WM_COPYDATA => {
                // SAFETY: this is the message's own parameter.
                let Some(address) = (unsafe { address_in(long) }) else {
                    return LRESULT(0);
                };
                host.go(address);
                return LRESULT(1);
            }
            WM_SIZE => {
                if let Some(web) = host.web() {
                    web.resize((long.0 & 0xFFFF) as i32, (long.0 >> 16 & 0xFFFF) as i32);
                }
            }
            WM_MOVE => {
                if let Some(web) = host.web() {
                    web.moved();
                }
            }
            WM_SETFOCUS => {
                if let Some(web) = host.web() {
                    web.focus();
                }
            }
            WM_TIMER => host.check(),
            WM_ERASEBKGND => return LRESULT(1),
            WM_PAINT => host.paint(target),
            WM_CLOSE => host.close(),
            // SAFETY: ends this thread's loop.
            WM_DESTROY => unsafe { PostQuitMessage(0) },
            // SAFETY: the message as it came.
            _ => return unsafe { DefWindowProcW(target, message, wide, long) },
        }
        return LRESULT(0);
    }
    // SAFETY: the message as it came.
    unsafe { DefWindowProcW(target, message, wide, long) }
}
