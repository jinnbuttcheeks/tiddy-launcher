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

#[cfg(test)]
mod tests {
    use super::*;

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
