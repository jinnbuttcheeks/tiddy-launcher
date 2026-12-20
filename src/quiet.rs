//! Keeping Tiddy quiet while a game is in front.
//!
//! Every background thread Tiddy starts has a name, so a per-thread view of
//! the process (Task Manager's details, a profiler, or the test hook's
//! report) shows which part of Tiddy woke and how often. Each recurring
//! source also counts its own wake-ups here, in a single relaxed atomic
//! addition, so the test hook can report how often each one ran.

use std::sync::atomic::{AtomicU64, Ordering};

/// A recurring piece of work that wakes Tiddy up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// A frame drawn by the interface thread.
    Frame,
    /// A look at the controllers.
    PadPoll,
    /// A look at the pointer for the bars on the other displays.
    GhostTick,
    /// A read of Afterburner's readings.
    ReadingsRead,
    /// A look at the window in front, to see whether it is full screen.
    ForegroundCheck,
    /// A look at the desktop folders for "Keep tidy".
    TidyCheck,
    /// A look at whether the taskbar Tiddy hides has come back.
    TaskbarCheck,
    /// A read of the test hook's command file.
    HookPoll,
}

impl Source {
    /// Every source, in the order the report lists them.
    pub const ALL: [Source; 8] = [
        Source::Frame,
        Source::PadPoll,
        Source::GhostTick,
        Source::ReadingsRead,
        Source::ForegroundCheck,
        Source::TidyCheck,
        Source::TaskbarCheck,
        Source::HookPoll,
    ];

    /// The short name the report uses.
    pub fn name(self) -> &'static str {
        match self {
            Source::Frame => "frame",
            Source::PadPoll => "pad",
            Source::GhostTick => "ghost",
            Source::ReadingsRead => "readings",
            Source::ForegroundCheck => "foreground",
            Source::TidyCheck => "tidy",
            Source::TaskbarCheck => "taskbar",
            Source::HookPoll => "hook",
        }
    }

    fn index(self) -> usize {
        Source::ALL
            .iter()
            .position(|source| *source == self)
            .unwrap_or(0)
    }
}

static COUNTS: [AtomicU64; Source::ALL.len()] = [const { AtomicU64::new(0) }; Source::ALL.len()];

/// Notes that `source` ran once.
pub fn count(source: Source) {
    COUNTS[source.index()].fetch_add(1, Ordering::Relaxed);
}

/// How many times each source has run since Tiddy started.
pub fn tally() -> Vec<(Source, u64)> {
    Source::ALL
        .iter()
        .map(|source| (*source, COUNTS[source.index()].load(Ordering::Relaxed)))
        .collect()
}

/// The tally as one `name=count` line per source.
pub fn report() -> String {
    tally()
        .into_iter()
        .map(|(source, count)| format!("{}={count}\n", source.name()))
        .collect()
}

/// Starts a thread with a name, which Windows shows as the thread's
/// description. Panics only if the system cannot make a thread at all,
/// as `std::thread::spawn` does.
pub fn spawn<F>(name: &str, work: F) -> std::thread::JoinHandle<()>
where
    F: FnOnce() + Send + 'static,
{
    std::thread::Builder::new()
        .name(name.to_owned())
        .spawn(work)
        .expect("a thread could not be started")
}

/// Names the calling thread, for a thread Tiddy did not start itself, such
/// as the interface thread.
pub fn name_this_thread(name: &str) {
    use windows::Win32::System::Threading::{GetCurrentThread, SetThreadDescription};
    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: the string is null-terminated and outlives the call; the
    // pseudo handle needs no closing.
    unsafe {
        let _ = SetThreadDescription(GetCurrentThread(), windows::core::PCWSTR(wide.as_ptr()));
    }
}

/// A doorbell a background thread waits on instead of waking on a timer.
/// [`ring`] rings every doorbell at once: whenever something a background
/// thread decides on has changed, such as the panel opening or closing, the
/// window being hidden for a full-screen program or shown again, or a
/// setting being switched.
pub struct Doorbell(isize);

/// Every doorbell made so far, as raw event handles.
static DOORBELLS: std::sync::Mutex<Vec<isize>> = std::sync::Mutex::new(Vec::new());

impl Doorbell {
    /// Makes a doorbell and hangs it with the others. Doorbells live as
    /// long as Tiddy does.
    pub fn new() -> Self {
        use windows::Win32::System::Threading::CreateEventW;
        // SAFETY: an unnamed auto-reset event with default security.
        let event = unsafe { CreateEventW(None, false, false, None) }
            .map(|handle| handle.0 as isize)
            .unwrap_or(0);
        if event != 0
            && let Ok(mut all) = DOORBELLS.lock()
        {
            all.push(event);
        }
        Self(event)
    }

    /// The event handle, for waiting on it together with window messages.
    pub fn handle(&self) -> windows::Win32::Foundation::HANDLE {
        windows::Win32::Foundation::HANDLE(self.0 as *mut _)
    }

    /// Waits until the doorbell rings or `timeout` has passed; `None` waits
    /// for the doorbell alone. Returns true when it rang.
    pub fn wait(&self, timeout: Option<std::time::Duration>) -> bool {
        use windows::Win32::System::Threading::{INFINITE, WaitForSingleObject};
        if self.0 == 0 {
            // No event could be made: fall back to sleeping, so the caller
            // still runs on its schedule.
            std::thread::sleep(timeout.unwrap_or(std::time::Duration::from_secs(1)));
            return false;
        }
        let millis = timeout.map_or(INFINITE, |timeout| {
            u32::try_from(timeout.as_millis()).unwrap_or(INFINITE - 1)
        });
        // SAFETY: the handle is this doorbell's own event, never closed.
        unsafe { WaitForSingleObject(self.handle(), millis) }.0 == 0
    }
}

impl Default for Doorbell {
    fn default() -> Self {
        Self::new()
    }
}

/// Rings every doorbell: the resting state may have changed.
pub fn ring() {
    use windows::Win32::System::Threading::SetEvent;
    if let Ok(all) = DOORBELLS.lock() {
        for event in all.iter() {
            // SAFETY: each handle is a doorbell's event, never closed.
            unsafe {
                let _ = SetEvent(windows::Win32::Foundation::HANDLE(*event as *mut _));
            }
        }
    }
}

/// Marks the calling thread as background work: it runs below the normal
/// priority, so it never takes a processor from a game's threads while one
/// is free elsewhere, and it is offered to Windows as power-efficient work
/// (EcoQoS). Only for threads whose work can wait a few milliseconds.
pub fn background_thread() {
    use windows::Win32::System::Threading::{
        GetCurrentThread, SetThreadInformation, SetThreadPriority, THREAD_POWER_THROTTLING_CURRENT_VERSION,
        THREAD_POWER_THROTTLING_EXECUTION_SPEED, THREAD_POWER_THROTTLING_STATE,
        THREAD_PRIORITY_BELOW_NORMAL, ThreadPowerThrottling,
    };
    let throttling = THREAD_POWER_THROTTLING_STATE {
        Version: THREAD_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: THREAD_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: THREAD_POWER_THROTTLING_EXECUTION_SPEED,
    };
    // SAFETY: the pseudo handle is the calling thread's own; the structure
    // is passed with its exact size.
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
        let _ = SetThreadInformation(
            GetCurrentThread(),
            ThreadPowerThrottling,
            (&raw const throttling).cast(),
            std::mem::size_of::<THREAD_POWER_THROTTLING_STATE>() as u32,
        );
    }
}

/// Marks the calling thread as work nobody is waiting for, such as reading
/// the library at start-up: Windows runs it at background priority for the
/// processor, the disk and memory alike, so it never competes with a game.
/// Only for threads that end once their work is done.
pub fn background_work() {
    use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN};
    // SAFETY: the pseudo handle is the calling thread's own.
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN);
    }
}

/// Puts the calling thread back to normal priority and lets Windows run it
/// at full speed, for a thread that has work the owner is waiting on.
pub fn foreground_thread() {
    use windows::Win32::System::Threading::{
        GetCurrentThread, SetThreadInformation, SetThreadPriority, THREAD_POWER_THROTTLING_CURRENT_VERSION,
        THREAD_POWER_THROTTLING_EXECUTION_SPEED, THREAD_POWER_THROTTLING_STATE,
        THREAD_PRIORITY_NORMAL, ThreadPowerThrottling,
    };
    let throttling = THREAD_POWER_THROTTLING_STATE {
        Version: THREAD_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: THREAD_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: 0,
    };
    // SAFETY: as in `background_thread`.
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_NORMAL);
        let _ = SetThreadInformation(
            GetCurrentThread(),
            ThreadPowerThrottling,
            (&raw const throttling).cast(),
            std::mem::size_of::<THREAD_POWER_THROTTLING_STATE>() as u32,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rung_doorbell_wakes_its_waiter_and_a_silent_one_times_out() {
        let bell = Doorbell::new();
        let started = std::time::Instant::now();
        assert!(!bell.wait(Some(std::time::Duration::from_millis(20))));
        assert!(started.elapsed() >= std::time::Duration::from_millis(15));
        ring();
        assert!(bell.wait(Some(std::time::Duration::from_secs(5))));
        // An auto-reset doorbell rings once per ring.
        assert!(!bell.wait(Some(std::time::Duration::ZERO)));
    }

    #[test]
    fn every_source_has_its_own_name_and_counter() {
        let names: std::collections::HashSet<&str> =
            Source::ALL.iter().map(|source| source.name()).collect();
        assert_eq!(names.len(), Source::ALL.len());
        let before = tally()
            .into_iter()
            .find(|(source, _)| *source == Source::TidyCheck)
            .map(|(_, count)| count)
            .unwrap_or(0);
        count(Source::TidyCheck);
        let after = tally()
            .into_iter()
            .find(|(source, _)| *source == Source::TidyCheck)
            .map(|(_, count)| count)
            .unwrap_or(0);
        assert!(after > before);
        assert!(report().contains("tidy="));
    }
}
