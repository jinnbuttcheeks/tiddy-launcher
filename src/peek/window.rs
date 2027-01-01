//! Small questions and moves on top-level windows, Tiddy's own and the
//! reference window, through plain Windows calls. Nothing here reads a
//! window's contents beyond its title.

use std::sync::atomic::{AtomicIsize, Ordering};

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetWindowRect, GetWindowTextLengthW,
    GetWindowTextW, GetWindowThreadProcessId, IsWindow, IsWindowVisible,
};
use windows::core::{BOOL, PWSTR};

/// A rectangle in desktop pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    pub fn from_size(left: i32, top: i32, width: i32, height: i32) -> Self {
        Self::new(left, top, left + width, top + height)
    }

    pub fn width(self) -> i32 {
        self.right - self.left
    }

    pub fn height(self) -> i32 {
        self.bottom - self.top
    }

    pub fn is_empty(self) -> bool {
        self.width() <= 0 || self.height() <= 0
    }

    /// The overlap of two rectangles, empty if they do not meet.
    pub fn intersect(self, other: Rect) -> Rect {
        Rect::new(
            self.left.max(other.left),
            self.top.max(other.top),
            self.right.min(other.right),
            self.bottom.min(other.bottom),
        )
    }

    pub fn offset(self, dx: i32, dy: i32) -> Rect {
        Rect::new(
            self.left + dx,
            self.top + dy,
            self.right + dx,
            self.bottom + dy,
        )
    }

    pub fn win32(self) -> RECT {
        RECT {
            left: self.left,
            top: self.top,
            right: self.right,
            bottom: self.bottom,
        }
    }

    pub fn from_win32(rect: RECT) -> Self {
        Self::new(rect.left, rect.top, rect.right, rect.bottom)
    }
}

/// A window handle as a number, as it is kept in files and shared between
/// threads.
pub fn handle(raw: isize) -> HWND {
    HWND(raw as *mut _)
}

pub fn raw(window: HWND) -> isize {
    window.0 as isize
}

/// True while `window` is a window.
pub fn exists(window: isize) -> bool {
    // SAFETY: IsWindow accepts any value.
    window != 0 && unsafe { IsWindow(Some(handle(window))) }.as_bool()
}

pub fn is_visible(window: isize) -> bool {
    // SAFETY: IsWindowVisible accepts any handle.
    unsafe { IsWindowVisible(handle(window)) }.as_bool()
}

/// The window's class name.
pub fn class_name(window: isize) -> String {
    let mut buffer = [0_u16; 256];
    // SAFETY: the buffer is a local of the size passed.
    let length = unsafe { GetClassNameW(handle(window), &mut buffer) }.max(0) as usize;
    String::from_utf16_lossy(&buffer[..length])
}

/// The window's title.
pub fn title(window: isize) -> String {
    // SAFETY: the buffer is sized from the length Windows reports, plus the
    // terminator.
    unsafe {
        let length = GetWindowTextLengthW(handle(window)).max(0) as usize;
        let mut buffer = vec![0_u16; length + 1];
        let copied = GetWindowTextW(handle(window), &mut buffer).max(0) as usize;
        String::from_utf16_lossy(&buffer[..copied.min(length)])
    }
}

/// The process that owns the window, or 0.
pub fn process_id(window: isize) -> u32 {
    let mut id = 0_u32;
    // SAFETY: `id` is a local the call writes to.
    unsafe {
        GetWindowThreadProcessId(handle(window), Some(&mut id));
    }
    id
}

/// The full path of a process's program, or an empty string.
pub fn program_of(process: u32) -> String {
    if process == 0 {
        return String::new();
    }
    // SAFETY: the handle is closed before returning; the buffer is a local
    // of the length passed.
    unsafe {
        let Ok(opened) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process) else {
            return String::new();
        };
        let mut buffer = [0_u16; 1024];
        let mut length = buffer.len() as u32;
        let named = QueryFullProcessImageNameW(
            opened,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut length,
        );
        let _ = CloseHandle(opened);
        if named.is_err() {
            return String::new();
        }
        String::from_utf16_lossy(&buffer[..length as usize])
    }
}

/// The program's file name in lower case, from a full path.
pub fn file_name(path: &str) -> String {
    path.rsplit(['\\', '/'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// Where the window is on the desktop.
pub fn rect(window: isize) -> Option<Rect> {
    let mut rect = RECT::default();
    // SAFETY: `rect` is a local the call writes to.
    unsafe { GetWindowRect(handle(window), &mut rect) }.ok()?;
    Some(Rect::from_win32(rect))
}

/// Every top-level window, in Z order from the top.
pub fn top_level() -> Vec<isize> {
    unsafe extern "system" fn each(window: HWND, found: LPARAM) -> BOOL {
        // SAFETY: `found` is the list passed below, alive for the call.
        unsafe { (*(found.0 as *mut Vec<isize>)).push(raw(window)) };
        true.into()
    }
    let mut found: Vec<isize> = Vec::new();
    // SAFETY: the callback runs only during the call and writes only to
    // `found`.
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(std::ptr::from_mut(&mut found) as isize));
    }
    found
}

/// The window in front, or 0.
pub fn foreground() -> isize {
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    // SAFETY: takes no arguments.
    raw(unsafe { GetForegroundWindow() })
}

/// The window in front, taking a menu or box opened by `page` for `page`
/// itself.
pub fn front_as(page: isize) -> isize {
    use windows::Win32::UI::WindowsAndMessaging::{GA_ROOTOWNER, GetAncestor};
    let front = foreground();
    // SAFETY: GetAncestor accepts any handle.
    if front != 0 && raw(unsafe { GetAncestor(handle(front), GA_ROOTOWNER) }) == page {
        return page;
    }
    front
}

/// Another program's window that the panel holds, Peek's page or Spotifast's.
/// Each has its own place here.
#[derive(Debug, Clone, Copy)]
pub enum Guest {
    Peek,
    Spotifast,
}

static GUESTS: [AtomicIsize; 2] = [const { AtomicIsize::new(0) }; 2];

/// Notes the window the panel holds as `guest`, or 0 for none any more.
pub fn set_guest(guest: Guest, window: isize) {
    GUESTS[guest as usize].store(window, Ordering::Relaxed);
}

/// Whether the window in front is one the panel holds, or a menu of one.
/// The owner is using Tiddy then, and the keyboard goes back to whatever they
/// used before, never to such a window: it is hidden by then.
pub fn guest_in_front() -> bool {
    GUESTS.iter().any(|guest| {
        let guest = guest.load(Ordering::Relaxed);
        guest != 0 && front_as(guest) == guest
    })
}

/// Asks Windows to put `window` in front. Windows allows it only while
/// Tiddy is handling the owner's own input, such as a hotkey press, or
/// while Tiddy is in front itself. If the plain request is refused, it is
/// made once more as part of the input queue of the window in front, which
/// Windows also accepts; nothing is retried after that. Returns whether
/// `window` is in front afterwards.
pub fn bring_forward(window: isize) -> bool {
    use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows::Win32::UI::WindowsAndMessaging::{
        IsHungAppWindow, IsIconic, SW_RESTORE, SetForegroundWindow, ShowWindowAsync,
    };
    if !exists(window) {
        return false;
    }
    // SAFETY: plain calls on live windows; a window that closes meanwhile
    // makes them fail harmlessly.
    unsafe {
        if IsIconic(handle(window)).as_bool() {
            // Not waited for: a window that hangs would hang Tiddy too.
            let _ = ShowWindowAsync(handle(window), SW_RESTORE);
        }
        let _ = SetForegroundWindow(handle(window));
        if foreground() == window {
            return true;
        }
        let front = foreground();
        let front_thread = GetWindowThreadProcessId(handle(front), None);
        let this_thread = GetCurrentThreadId();
        // Joined to a window that hangs, this thread would hang too.
        if front_thread != 0
            && front_thread != this_thread
            && !IsHungAppWindow(handle(front)).as_bool()
        {
            let _ = AttachThreadInput(this_thread, front_thread, true);
            let _ = SetForegroundWindow(handle(window));
            let _ = AttachThreadInput(this_thread, front_thread, false);
        }
    }
    foreground() == window
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rectangles_meet_move_and_measure() {
        let a = Rect::from_size(0, 0, 100, 50);
        assert_eq!((a.width(), a.height()), (100, 50));
        assert_eq!(
            a.intersect(Rect::new(50, 25, 200, 200)),
            Rect::new(50, 25, 100, 50)
        );
        assert!(a.intersect(Rect::new(200, 200, 300, 300)).is_empty());
        assert_eq!(a.offset(10, -5), Rect::new(10, -5, 110, 45));
        assert_eq!(Rect::from_win32(a.win32()), a);
    }

    #[test]
    fn program_names_are_compared_in_lower_case() {
        assert_eq!(
            file_name(r"C:\Program Files\BraveSoftware\Brave-Browser\Application\Brave.EXE"),
            "brave.exe"
        );
        assert_eq!(file_name("brave.exe"), "brave.exe");
        assert_eq!(file_name(""), "");
    }
}
