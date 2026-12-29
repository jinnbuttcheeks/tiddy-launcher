//! Tiddy's icon in the notification area.
//!
//! A left click opens or closes the panel; a right click shows a small
//! menu with Open Tiddy, Settings and Quit. Explorer forgets every icon
//! when it restarts and then sends the `TaskbarCreated` message, on which
//! the icon is added again.
//!
//! It costs nothing while idle: Explorer sends messages to Tiddy's own
//! window, which a subclass of that window answers. There is no polling and
//! no hook into any other process. Only an icon that Explorer was too busy
//! to take, as at sign-in, is offered again a few times, by a timer.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::mpsc::Sender;

use eframe::egui;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Shell::{
    DefSubclassProc, NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE,
    NIM_SETVERSION, NIN_SELECT, NOTIFYICON_VERSION_4, NOTIFYICONDATAW, RemoveWindowSubclass,
    SetWindowSubclass, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{HICON, WM_APP, WM_CONTEXTMENU, WM_TIMER};
use windows::core::w;

/// What the icon asks of the interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCommand {
    /// A left click: open the panel, or close it if it is open.
    Toggle,
    /// Open Tiddy, from the menu.
    Open,
    /// Settings, from the menu: open the panel on the Settings screen.
    Settings,
    /// Quit, from the menu: close Tiddy.
    Quit,
}

/// The menu's items, with the number each is chosen by and its words.
pub const MENU: [(TrayCommand, usize, &str); 3] = [
    (TrayCommand::Open, 1, "Open Tiddy"),
    (TrayCommand::Settings, 2, "Settings"),
    (TrayCommand::Quit, 3, "Quit"),
];

/// The command for a menu item's number, if it is one of the menu's.
pub fn command_for(item: usize) -> Option<TrayCommand> {
    MENU.iter()
        .find(|(_, number, _)| *number == item)
        .map(|(command, _, _)| *command)
}

/// The message Explorer sends to the window about the icon.
const CALLBACK: u32 = WM_APP + 0x51;
/// The icon chosen with the keyboard (Enter or Space in the notification
/// area): `NIN_SELECT` with the keyboard flag, `NINF_KEY`.
const NIN_KEYSELECT: u32 = NIN_SELECT | 0x1;
/// The icon's number among Tiddy's own icons. It has only the one.
const ICON_ID: u32 = 1;
/// The subclass's number on Tiddy's window, apart from the one that keeps
/// the window's surface black.
const SUBCLASS_ID: usize = 2;

/// The window the icon belongs to, or zero while there is no icon.
static WINDOW: AtomicIsize = AtomicIsize::new(0);
/// True while the icon should be showing: from [`add`] until [`remove`].
static WANTED: AtomicBool = AtomicBool::new(false);
/// The number Windows gave the `TaskbarCreated` message.
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
/// Where the icon's requests go, and the interface to wake for them.
static LISTENER: Mutex<Option<(Sender<TrayCommand>, egui::Context)>> = Mutex::new(None);
/// The words shown when the pointer rests on the icon.
static TIP: Mutex<String> = Mutex::new(String::new());

/// Adds the icon for `hwnd`, Tiddy's own window, sending what it is asked
/// to `commands` and waking `ctx`. `tip` is shown when the pointer rests on
/// it. Returns false if Explorer refused the icon; it is still added again
/// when Explorer next starts. Must be called on the window's own thread.
pub fn add(hwnd: isize, tip: &str, commands: Sender<TrayCommand>, ctx: egui::Context) -> bool {
    if let Ok(mut listener) = LISTENER.lock() {
        *listener = Some((commands, ctx));
    }
    if let Ok(mut words) = TIP.lock() {
        *words = tip.to_owned();
    }
    let window = HWND(hwnd as *mut _);
    // SAFETY: the handle is Tiddy's own window, created on this thread; the
    // procedure is a plain function that lives for the whole program, and
    // the message name is a constant string.
    unsafe {
        if TASKBAR_CREATED.load(Ordering::Relaxed) == 0 {
            use windows::Win32::UI::WindowsAndMessaging::{
                ChangeWindowMessageFilterEx, MSGFLT_ALLOW, RegisterWindowMessageW,
            };
            let message = RegisterWindowMessageW(w!("TaskbarCreated"));
            TASKBAR_CREATED.store(message, Ordering::Relaxed);
            // With administrator rights the window would not otherwise
            // hear from an Explorer running without them.
            let _ = ChangeWindowMessageFilterEx(window, message, MSGFLT_ALLOW, None);
            let _ = ChangeWindowMessageFilterEx(window, CALLBACK, MSGFLT_ALLOW, None);
        }
        if !WANTED.swap(true, Ordering::Relaxed) {
            let _ = SetWindowSubclass(window, Some(tray_proc), SUBCLASS_ID, 0);
        }
    }
    WINDOW.store(hwnd, Ordering::Relaxed);
    let added = show(window);
    TRIES_LEFT.store(if added { 0 } else { TRIES }, Ordering::Relaxed);
    if !added {
        try_later(window);
    }
    added
}

/// How many more times an icon Explorer did not take is offered to it.
static TRIES_LEFT: AtomicU32 = AtomicU32::new(0);
const TRIES: u32 = 20;
/// How long between two of those times, in milliseconds.
const TRY_AGAIN: u32 = 3000;
/// The number of the timer for that, apart from the others on the window.
const TIMER: usize = 0x71DE;

fn try_later(window: HWND) {
    // SAFETY: a timer on Tiddy's own window that sends it a message; one set
    // before under this number is replaced.
    unsafe {
        windows::Win32::UI::WindowsAndMessaging::SetTimer(Some(window), TIMER, TRY_AGAIN, None);
    }
}

/// Offers the icon once more, for the last time if none are left.
fn try_again(window: HWND) {
    // SAFETY: the timer is this window's own.
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::KillTimer(Some(window), TIMER);
    }
    let left = TRIES_LEFT.load(Ordering::Relaxed).saturating_sub(1);
    let added = show(window);
    TRIES_LEFT.store(if added { 0 } else { left }, Ordering::Relaxed);
    if !added && left > 0 {
        try_later(window);
    }
}

/// Takes the icon away. Safe to call from any thread, and when there is no
/// icon.
pub fn remove() {
    WANTED.store(false, Ordering::Relaxed);
    let hwnd = WINDOW.swap(0, Ordering::Relaxed);
    if hwnd == 0 {
        return;
    }
    let data = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: HWND(hwnd as *mut _),
        uID: ICON_ID,
        ..Default::default()
    };
    // SAFETY: the data is a complete, local NOTIFYICONDATAW. The subclass
    // stays in place, answering nothing once the icon is unwanted; it is
    // taken off by the window's own thread only, in `tray_proc`.
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &data);
    }
}

/// True while the icon is wanted and has a window.
pub fn is_shown() -> bool {
    WANTED.load(Ordering::Relaxed) && WINDOW.load(Ordering::Relaxed) != 0
}

/// Tiddy's own icon, at the size of a small icon, from the program's
/// resources; Windows' plain program icon if it has none.
fn icon() -> HICON {
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, IDI_APPLICATION, IMAGE_ICON, LR_DEFAULTCOLOR, LR_SHARED, LoadIconW, LoadImageW,
        SM_CXSMICON, SM_CYSMICON,
    };
    // SAFETY: the resource is asked for by number, as MAKEINTRESOURCE does,
    // from this program's own module; the plain icon is a system one.
    unsafe {
        let module = GetModuleHandleW(None).ok();
        let own = LoadImageW(
            module.map(Into::into),
            windows::core::PCWSTR(1 as *const u16),
            IMAGE_ICON,
            GetSystemMetrics(SM_CXSMICON),
            GetSystemMetrics(SM_CYSMICON),
            // Shared: Windows keeps one copy however often this is asked.
            LR_DEFAULTCOLOR | LR_SHARED,
        );
        match own {
            Ok(handle) if !handle.is_invalid() => HICON(handle.0),
            _ => LoadIconW(None, IDI_APPLICATION).unwrap_or_default(),
        }
    }
}

/// Adds the icon to the notification area. Returns false if Explorer
/// refused it, as it does while it is not running.
fn show(window: HWND) -> bool {
    let mut data = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uID: ICON_ID,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
        uCallbackMessage: CALLBACK,
        hIcon: icon(),
        ..Default::default()
    };
    let tip = TIP.lock().map(|tip| tip.clone()).unwrap_or_default();
    // The last place is kept for the closing zero.
    let room = data.szTip.len() - 1;
    for (slot, unit) in data.szTip.iter_mut().zip(tip.encode_utf16().take(room)) {
        *slot = unit;
    }
    data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
    // SAFETY: the data is a complete, local NOTIFYICONDATAW for Tiddy's own
    // window. Adding an icon that is already there fails harmlessly, so it
    // is taken away first.
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &data);
        let added = Shell_NotifyIconW(NIM_ADD, &data).as_bool();
        if added {
            // Version 4 reports a left click as one selection, with the
            // pointer's position, and a right click as a context menu.
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &data);
        }
        added
    }
}

/// Sends `command` to the interface and wakes it.
fn send(command: TrayCommand) {
    if let Ok(listener) = LISTENER.lock()
        && let Some((commands, ctx)) = listener.as_ref()
    {
        let _ = commands.send(command);
        ctx.request_repaint();
    }
}

/// Shows the menu at `(x, y)` on the screen and sends what was chosen.
///
/// # Safety
///
/// `window` must be Tiddy's own, live window, and this must run on its
/// thread.
unsafe fn menu(window: HWND, x: i32, y: i32) {
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, DestroyMenu, MF_SEPARATOR, MF_STRING, PostMessageW,
        SetForegroundWindow, TPM_BOTTOMALIGN, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON,
        TrackPopupMenu, WM_NULL,
    };
    // SAFETY: the caller promises a live window on this thread. The menu is
    // made, shown and destroyed here; the item words outlive the calls that
    // read them.
    unsafe {
        let Ok(popup) = CreatePopupMenu() else {
            return;
        };
        for (command, number, words) in MENU {
            if command == TrayCommand::Quit {
                let _ = AppendMenuW(popup, MF_SEPARATOR, 0, None);
            }
            let wide: Vec<u16> = words.encode_utf16().chain(Some(0)).collect();
            let _ = AppendMenuW(
                popup,
                MF_STRING,
                number,
                windows::core::PCWSTR(wide.as_ptr()),
            );
        }
        // Without this the menu would not close when the owner clicks
        // somewhere else.
        let _ = SetForegroundWindow(window);
        let chosen = TrackPopupMenu(
            popup,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN,
            x,
            y,
            None,
            window,
            None,
        );
        // Lets the window's thread finish with the menu, as Windows asks.
        let _ = PostMessageW(Some(window), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(popup);
        if let Some(command) = command_for(chosen.0 as usize) {
            send(command);
        }
    }
}

/// Added in front of the window's own message handling by [`add`]. It
/// answers Explorer's messages about the icon and adds the icon again when
/// Explorer restarts; every other message passes on unchanged.
unsafe extern "system" fn tray_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    _data: usize,
) -> LRESULT {
    // SAFETY: Windows calls this only for Tiddy's own, live window, on its
    // own thread.
    unsafe {
        if !WANTED.load(Ordering::Relaxed) {
            // The icon was taken away: take this procedure away too, and the
            // timer nobody would stop after it.
            let _ = windows::Win32::UI::WindowsAndMessaging::KillTimer(Some(hwnd), TIMER);
            let _ = RemoveWindowSubclass(hwnd, Some(tray_proc), id);
            return DefSubclassProc(hwnd, message, wparam, lparam);
        }
        if message == CALLBACK {
            // With version 4 the event is in the low word of `lparam`, and
            // the pointer's position in `wparam`.
            let event = (lparam.0 & 0xFFFF) as u32;
            match event {
                NIN_SELECT | NIN_KEYSELECT => send(TrayCommand::Toggle),
                WM_CONTEXTMENU => {
                    let x = i32::from((wparam.0 & 0xFFFF) as u16 as i16);
                    let y = i32::from(((wparam.0 >> 16) & 0xFFFF) as u16 as i16);
                    menu(hwnd, x, y);
                }
                _ => {}
            }
            return LRESULT(0);
        }
        if message == WM_TIMER && wparam.0 == TIMER {
            try_again(hwnd);
            return LRESULT(0);
        }
        let created = TASKBAR_CREATED.load(Ordering::Relaxed);
        if created != 0 && message == created {
            // Explorer has restarted and forgotten the icon.
            TRIES_LEFT.store(TRIES, Ordering::Relaxed);
            try_again(hwnd);
        }
        DefSubclassProc(hwnd, message, wparam, lparam)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menu_offers_open_settings_and_quit_in_that_order() {
        let words: Vec<&str> = MENU.iter().map(|(_, _, words)| *words).collect();
        assert_eq!(words, ["Open Tiddy", "Settings", "Quit"]);
    }

    #[test]
    fn each_menu_number_leads_to_its_own_command_and_nothing_else_does() {
        assert_eq!(command_for(1), Some(TrayCommand::Open));
        assert_eq!(command_for(2), Some(TrayCommand::Settings));
        assert_eq!(command_for(3), Some(TrayCommand::Quit));
        // Closing the menu without a choice returns zero.
        assert_eq!(command_for(0), None);
        assert_eq!(command_for(4), None);
    }

    #[test]
    fn removing_without_an_icon_does_nothing() {
        remove();
        assert!(!is_shown());
    }
}
