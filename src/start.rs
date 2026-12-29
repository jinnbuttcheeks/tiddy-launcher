//! What a Tiddy that has just been started decides before anything else.

use std::path::Path;

use crate::{installer, setup_window, update};

/// The flags with which Tiddy stays running, or opens a window, instead of
/// printing something and ending.
fn stays() -> [&'static str; 7] {
    [
        "--control",
        "--welcome",
        "--setup",
        installer::START_FLAG,
        installer::REMOVE_FLAG,
        setup_window::EXTRAS_FLAG,
        update::AFTER_FLAG,
    ]
}

/// Whether what these arguments ask for is printed, so that Tiddy borrows
/// the terminal it was started from. One that stays running must not:
/// Windows ends every program that shares a terminal when that closes.
pub fn prints(args: &[String]) -> bool {
    let has = |flag: &str| args.iter().any(|arg| arg == flag);
    args.iter().any(|arg| arg.starts_with("--")) && !stays().into_iter().any(has)
}

/// Whether this start is skipped because Shift is held: the way out if Tiddy
/// ever misbehaves at sign-in. It is for that start alone. One that takes
/// over from a Tiddy that has just closed, or that was asked for in some
/// other way, happens while the owner may be holding Shift for a game.
pub fn is_skipped(args: &[String], shift: bool, restarting: bool) -> bool {
    shift && !restarting && !args.iter().any(|arg| arg.starts_with("--"))
}

/// Runs Tiddy, and with it every program it starts, at the ordinary
/// priority. Task Scheduler starts programs below it unless told otherwise,
/// and a game started by Steam started by Tiddy would inherit that. Returns
/// whether anything had to be changed.
pub fn at_ordinary_priority() -> bool {
    use windows::Win32::System::Threading::{
        BELOW_NORMAL_PRIORITY_CLASS, GetCurrentProcess, GetPriorityClass, IDLE_PRIORITY_CLASS,
        NORMAL_PRIORITY_CLASS, SetPriorityClass,
    };
    // SAFETY: about this process only.
    unsafe {
        let now = GetPriorityClass(GetCurrentProcess());
        let low = now == BELOW_NORMAL_PRIORITY_CLASS.0 || now == IDLE_PRIORITY_CLASS.0;
        low && SetPriorityClass(GetCurrentProcess(), NORMAL_PRIORITY_CLASS).is_ok()
    }
}

/// Whether a test copy would work on the owner's own settings, as it does
/// when nobody gave it a place of its own: `local` is where it would keep
/// them, and `owner` where the owner's are.
pub fn is_owners(local: Option<&Path>, owner: Option<&Path>) -> bool {
    match (local, owner) {
        (Some(local), Some(owner)) => crate::autostart::same_file(local, owner),
        // Without a place of its own there is no telling.
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn only_what_prints_and_ends_borrows_the_terminal() {
        assert!(prints(&words("--dump-home")));
        assert!(prints(&words("--trimmer-apply gamebar --out log.txt")));
        assert!(!prints(&[]));
        for stays in [
            "--control C:/test --control-quiet",
            "--welcome",
            "--start",
            "--after-update 1234",
        ] {
            assert!(!prints(&words(stays)), "{stays}");
        }
    }

    #[test]
    fn shift_skips_the_start_at_sign_in_and_no_other() {
        assert!(is_skipped(&[], true, false));
        assert!(!is_skipped(&[], false, false));
        // A restart Tiddy itself asked for, through the same task.
        assert!(!is_skipped(&[], true, true));
        for other in [
            "--after-update 1234",
            "--control C:/test",
            "--welcome",
            "--start",
        ] {
            assert!(!is_skipped(&words(other), true, false), "{other}");
        }
    }

    #[test]
    fn a_test_copy_keeps_away_from_the_owners_settings() {
        let owner = Path::new(r"C:\Users\Jo\AppData\Local");
        assert!(is_owners(
            Some(Path::new(r"c:\users\jo\appdata\local")),
            Some(owner)
        ));
        assert!(is_owners(None, Some(owner)));
        assert!(!is_owners(Some(Path::new(r"D:\test\data")), Some(owner)));
    }
}
