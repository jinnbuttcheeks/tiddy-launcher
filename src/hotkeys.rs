//! Global hotkeys: one brings the launcher home, one closes it.
//!
//! They run on their own thread with their own message loop, so the exit
//! hotkey still works if the interface thread has hung.

use std::sync::mpsc::{Receiver, channel};

use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_NOREPEAT, RegisterHotKey,
};
use windows::Win32::UI::WindowsAndMessaging::{GetMessageW, MSG, WM_HOTKEY};

use crate::win::Win;

const MOD_ALT: u32 = 0x1;
const MOD_CONTROL: u32 = 0x2;
const MOD_SHIFT: u32 = 0x4;
const MOD_WIN: u32 = 0x8;

const HOME_ID: i32 = 1;
const EXIT_ID: i32 = 2;

/// Parses text such as `Ctrl+Alt+Home` into Windows modifier flags and a
/// virtual-key code. At least one modifier is required, so a hotkey can never
/// swallow a plain key.
pub fn parse(text: &str) -> Option<(u32, u32)> {
    let mut modifiers = 0;
    let mut key = None;
    for part in text.split('+').map(str::trim) {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => modifiers |= MOD_CONTROL,
            "alt" => modifiers |= MOD_ALT,
            "shift" => modifiers |= MOD_SHIFT,
            "win" | "windows" => modifiers |= MOD_WIN,
            name => {
                if key.is_some() {
                    return None;
                }
                key = Some(virtual_key(name)?);
            }
        }
    }
    match (modifiers, key) {
        (0, _) | (_, None) => None,
        (modifiers, Some(key)) => Some((modifiers, key)),
    }
}

fn virtual_key(name: &str) -> Option<u32> {
    let code = match name {
        "home" => 0x24,
        "end" => 0x23,
        "insert" | "ins" => 0x2D,
        "delete" | "del" => 0x2E,
        "pageup" | "pgup" => 0x21,
        "pagedown" | "pgdn" => 0x22,
        "space" => 0x20,
        "tab" => 0x09,
        "esc" | "escape" => 0x1B,
        "enter" | "return" => 0x0D,
        "backspace" => 0x08,
        _ => {
            let bytes = name.as_bytes();
            if let Some(number) = name.strip_prefix('f').and_then(|n| n.parse::<u32>().ok()) {
                return (1..=24).contains(&number).then_some(0x70 + number - 1);
            }
            match bytes {
                [c @ b'a'..=b'z'] => u32::from(c.to_ascii_uppercase()),
                [c @ b'0'..=b'9'] => u32::from(*c),
                _ => return None,
            }
        }
    };
    Some(code)
}

/// Registers the home and exit hotkeys on a new thread. The receiver yields
/// the text of each hotkey that could not be registered (already taken by
/// another program, or not understood), then closes.
pub fn spawn(win: Win, home: &str, exit: &str) -> Receiver<String> {
    let (failed, failures) = channel();
    let wanted = [(HOME_ID, home.to_owned()), (EXIT_ID, exit.to_owned())];
    std::thread::spawn(move || {
        for (id, text) in &wanted {
            let registered = parse(text).is_some_and(|(modifiers, key)| {
                // SAFETY: registering against the calling thread's queue needs
                // no window handle and has no other preconditions.
                unsafe {
                    RegisterHotKey(None, *id, HOT_KEY_MODIFIERS(modifiers) | MOD_NOREPEAT, key)
                        .is_ok()
                }
            });
            if !registered {
                let _ = failed.send(text.clone());
            }
        }
        drop(failed);
        let mut message = MSG::default();
        // SAFETY: `message` is a valid, writable MSG for the whole loop.
        while unsafe { GetMessageW(&mut message, None, 0, 0) }.as_bool() {
            if message.message != WM_HOTKEY {
                continue;
            }
            match message.wParam.0 as i32 {
                HOME_ID => win.come_home(),
                // Leave at once, without waiting for the interface thread.
                EXIT_ID => {
                    crate::tray::remove();
                    crate::taskbar::restore_on_exit();
                    std::process::exit(0)
                }
                _ => {}
            }
        }
    });
    failures
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_reads_the_default_hotkeys() {
        assert_eq!(parse("Ctrl+Alt+Home"), Some((MOD_CONTROL | MOD_ALT, 0x24)));
        assert_eq!(
            parse("Ctrl+Alt+Shift+End"),
            Some((MOD_CONTROL | MOD_ALT | MOD_SHIFT, 0x23))
        );
    }

    #[test]
    fn parse_ignores_case_and_spaces() {
        assert_eq!(
            parse(" ctrl + ALT + f12 "),
            Some((MOD_CONTROL | MOD_ALT, 0x7B))
        );
        assert_eq!(parse("Win+Shift+g"), Some((MOD_WIN | MOD_SHIFT, 0x47)));
    }

    #[test]
    fn parse_requires_a_modifier_and_exactly_one_key() {
        assert_eq!(parse("Home"), None);
        assert_eq!(parse("Ctrl+Alt"), None);
        assert_eq!(parse("Ctrl+A+B"), None);
        assert_eq!(parse("Ctrl+Bogus"), None);
        assert_eq!(parse(""), None);
        assert_eq!(parse("Ctrl+F25"), None);
    }
}
