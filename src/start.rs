//! What a Tiddy that has just been started decides before anything else.

use std::path::Path;

use crate::{graphics_reset, installer, setup_window, update};

/// The flags with which Tiddy stays running, or opens a window, instead of
/// printing something and ending.
fn stays() -> [&'static str; 8] {
    [
        "--control",
        "--welcome",
        "--setup",
        installer::START_FLAG,
        installer::REMOVE_FLAG,
        setup_window::EXTRAS_FLAG,
        update::AFTER_FLAG,
        graphics_reset::FLAG,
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
/// priority for the processor, the disk and memory. Task Scheduler starts
/// programs below all three unless told otherwise, and a game started by
/// Steam started by Tiddy would inherit that. Returns whether anything had
/// to be changed.
pub fn at_ordinary_priority() -> bool {
    let processor = ordinary_processor_priority();
    let disk = ordinary_disk_priority();
    let memory = ordinary_memory_priority();
    processor || disk || memory
}

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQueryInformationProcess(
        process: windows::Win32::Foundation::HANDLE,
        class: u32,
        information: *mut core::ffi::c_void,
        length: u32,
        returned: *mut u32,
    ) -> i32;
    fn NtSetInformationProcess(
        process: windows::Win32::Foundation::HANDLE,
        class: u32,
        information: *const core::ffi::c_void,
        length: u32,
    ) -> i32;
}

/// `ProcessIoPriority`, and the ordinary one of its values.
const IO_PRIORITY: u32 = 33;
const IO_NORMAL: u32 = 2;

/// How soon this process gets its turn at the disk: 2 is ordinary, and what
/// is less waits for everybody else.
fn disk_priority() -> Option<u32> {
    use windows::Win32::System::Threading::GetCurrentProcess;
    let mut now = 0_u32;
    // SAFETY: about this process only; the number is a local of the size
    // given.
    let status = unsafe {
        NtQueryInformationProcess(
            GetCurrentProcess(),
            IO_PRIORITY,
            (&raw mut now).cast(),
            size_of::<u32>() as u32,
            std::ptr::null_mut(),
        )
    };
    (status >= 0).then_some(now)
}

fn set_disk_priority(priority: u32) -> bool {
    use windows::Win32::System::Threading::GetCurrentProcess;
    // SAFETY: as above.
    let status = unsafe {
        NtSetInformationProcess(
            GetCurrentProcess(),
            IO_PRIORITY,
            (&raw const priority).cast(),
            size_of::<u32>() as u32,
        )
    };
    status >= 0
}

fn ordinary_disk_priority() -> bool {
    disk_priority().is_some_and(|now| now < IO_NORMAL) && set_disk_priority(IO_NORMAL)
}

/// How long what this process has in memory is kept there when it runs
/// short: 5 is ordinary, and what is less goes first.
fn memory_priority() -> Option<u32> {
    use windows::Win32::System::Threading::{
        GetCurrentProcess, GetProcessInformation, MEMORY_PRIORITY_INFORMATION,
        ProcessMemoryPriority,
    };
    let mut now = MEMORY_PRIORITY_INFORMATION::default();
    // SAFETY: about this process only; the structure is a local of the size
    // given.
    unsafe {
        GetProcessInformation(
            GetCurrentProcess(),
            ProcessMemoryPriority,
            (&raw mut now).cast(),
            size_of::<MEMORY_PRIORITY_INFORMATION>() as u32,
        )
    }
    .is_ok()
    .then_some(now.MemoryPriority.0)
}

fn set_memory_priority(priority: u32) -> bool {
    use windows::Win32::System::Threading::{
        GetCurrentProcess, MEMORY_PRIORITY, MEMORY_PRIORITY_INFORMATION, ProcessMemoryPriority,
        SetProcessInformation,
    };
    let new = MEMORY_PRIORITY_INFORMATION {
        MemoryPriority: MEMORY_PRIORITY(priority),
    };
    // SAFETY: as above.
    unsafe {
        SetProcessInformation(
            GetCurrentProcess(),
            ProcessMemoryPriority,
            (&raw const new).cast(),
            size_of::<MEMORY_PRIORITY_INFORMATION>() as u32,
        )
    }
    .is_ok()
}

fn ordinary_memory_priority() -> bool {
    use windows::Win32::System::Threading::MEMORY_PRIORITY_NORMAL;
    memory_priority().is_some_and(|now| now < MEMORY_PRIORITY_NORMAL.0)
        && set_memory_priority(MEMORY_PRIORITY_NORMAL.0)
}

fn ordinary_processor_priority() -> bool {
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

    /// As Task Scheduler starts it.
    #[test]
    fn a_low_priority_for_disk_and_memory_is_made_ordinary() {
        assert!(set_disk_priority(1) && set_memory_priority(2));
        assert_eq!((disk_priority(), memory_priority()), (Some(1), Some(2)));
        assert!(at_ordinary_priority());
        assert_eq!((disk_priority(), memory_priority()), (Some(2), Some(5)));
        assert!(!at_ordinary_priority());
    }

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
