//! Carrying on after Windows has reset the graphics card.
//!
//! When the card stops answering, in a game for instance, Windows restarts
//! it, and every program that draws loses what it had there. The drawing
//! library cannot carry on from that and fails, which used to end Tiddy for
//! good. So a Tiddy that fails in this way starts itself again and ends; the
//! new one waits a little first, since a card that has just been reset may
//! be reset again.

use std::panic::PanicHookInfo;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use crate::update;

/// Given to the Tiddy started after a reset, followed by the process to wait
/// for and how many times in a row this has happened.
pub const FLAG: &str = "--after-reset";

/// After so many in a row, Tiddy stays closed: the card is not coming back.
const MOST: u32 = 5;
/// A Tiddy that ran for this long is past the reset before it.
const SETTLED: Duration = Duration::from_secs(600);

/// When this Tiddy began to draw, and how many resets in a row it follows.
/// Empty in every other program and in the tests, which never start again.
static BEGAN: OnceLock<(Instant, u32)> = OnceLock::new();

/// Waits for the Tiddy before this one, if this was started after a reset,
/// and has this one start again should the same happen to it.
pub fn begin(args: &[String]) {
    let after = parse(args);
    if let Some((process, attempt)) = after {
        update::wait_for(process);
        // The card answers again within moments, or is reset once more.
        std::thread::sleep(Duration::from_secs(2) * attempt);
    }
    let _ = BEGAN.set((Instant::now(), after.map_or(0, |(_, attempt)| attempt)));
}

/// Whether this Tiddy follows a reset.
pub fn follows_one() -> bool {
    BEGAN.get().is_some_and(|(_, attempt)| *attempt > 0)
}

/// Called from the panic hook, last. Starts Tiddy again and ends this one if
/// it could not draw any more; does nothing otherwise.
pub fn after_panic(panic: &PanicHookInfo<'_>) {
    let file = panic.location().map_or("", |location| location.file());
    if draws(file) && start_again() {
        end();
    }
}

/// Called when the window could not be made at all. Worth another try only
/// right after a reset.
pub fn after_failed_start() {
    if follows_one() {
        start_again();
    }
}

/// Whether `file` is part of the drawing library. What it says when the card
/// is gone depends on what it was doing just then, and only sometimes that
/// the card was lost, so where it failed decides.
fn draws(file: &str) -> bool {
    file.contains("wgpu")
}

/// How many resets in a row the next Tiddy follows, or `None` when it is
/// time to stop.
fn next_attempt(attempt: u32, ran: Duration) -> Option<u32> {
    let next = if ran >= SETTLED { 1 } else { attempt + 1 };
    (next <= MOST).then_some(next)
}

fn parse(args: &[String]) -> Option<(u32, u32)> {
    let at = args.iter().position(|arg| arg == FLAG)?;
    let number = |index: usize| args.get(index)?.parse::<u32>().ok();
    Some((number(at + 1)?, number(at + 2)?.clamp(1, MOST)))
}

/// What the next Tiddy is started with: what this one was, without what was
/// meant for this start alone.
fn arguments(mut args: Vec<String>, process: u32, attempt: u32) -> Vec<String> {
    for (flag, values) in [(FLAG, 2), (update::AFTER_FLAG, 1), ("--welcome", 0)] {
        while let Some(at) = args.iter().position(|arg| arg == flag) {
            args.drain(at..(at + 1 + values).min(args.len()));
        }
    }
    args.extend([FLAG.to_owned(), process.to_string(), attempt.to_string()]);
    args
}

fn start_again() -> bool {
    let Some((began, attempt)) = BEGAN.get() else {
        return false;
    };
    let Some(attempt) = next_attempt(*attempt, began.elapsed()) else {
        return false;
    };
    let args = std::env::args_os()
        .skip(1)
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    std::env::current_exe().is_ok_and(|program| {
        std::process::Command::new(program)
            .args(arguments(args, std::process::id(), attempt))
            .spawn()
            .is_ok()
    })
}

/// Ends this process at once. An ordinary exit would have the graphics
/// driver clean up, which may never return after a reset.
fn end() {
    use windows::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
    // SAFETY: the handle stands for this process.
    unsafe {
        let _ = TerminateProcess(GetCurrentProcess(), 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn a_lost_card_is_told_from_other_failures() {
        // Where the crash of 2027-01-01 was.
        assert!(draws(r"C:\src\wgpu-core-30.0.2\src\device\queue.rs"));
        // Where a device taken away in a test copy failed.
        assert!(draws(r"C:\src\egui-wgpu-0.38.0\src\renderer.rs"));
        // A mistake in Tiddy itself does not start it again.
        assert!(!draws(r"src\pill\mod.rs"));
    }

    #[test]
    fn tiddy_gives_up_after_a_few_resets_in_a_row() {
        let soon = Duration::from_secs(20);
        assert_eq!(next_attempt(0, soon), Some(1));
        assert_eq!(next_attempt(1, soon), Some(2));
        assert_eq!(next_attempt(MOST, soon), None);
        // One that ran for a while starts counting afresh.
        assert_eq!(next_attempt(MOST, SETTLED), Some(1));
    }

    #[test]
    fn the_next_start_keeps_the_arguments_and_replaces_its_own() {
        let first = arguments(words("--control C:\\x --welcome"), 10, 1);
        assert_eq!(first, words("--control C:\\x --after-reset 10 1"));
        assert_eq!(parse(&first), Some((10, 1)));
        let second = arguments(first, 20, 2);
        assert_eq!(second, words("--control C:\\x --after-reset 20 2"));
        let updated = arguments(words("--after-update 5"), 20, 1);
        assert_eq!(updated, words("--after-reset 20 1"));
        assert_eq!(parse(&words("--after-reset")), None);
    }
}
