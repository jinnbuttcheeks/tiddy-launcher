//! Closing programs, ending them, and moving their windows.
//!
//! Every order is carried out on a short-lived thread of its own, so a
//! program that hangs never holds up the panel or the next order. What is
//! said afterwards is what was seen to happen, not what was asked for.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::{E_ACCESSDENIED, LPARAM, WAIT_OBJECT_0, WPARAM};
use windows::Win32::System::Threading::{
    PROCESS_ACCESS_RIGHTS, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    PROCESS_TERMINATE, TerminateProcess, WaitForSingleObject,
};

use super::read::{self, Handle};
use super::{Key, Process, Why};
use crate::peek::window;

/// How long an app has to close its windows before that is reported. It
/// can still close them later.
const CLOSE_WAIT: Duration = Duration::from_secs(6);
/// How long an app has to be gone before it is started again: saving can
/// take a while.
const RESTART_WAIT: Duration = Duration::from_secs(30);
/// How long Windows has to clear away a process that was ended.
const END_WAIT: Duration = Duration::from_secs(4);

/// A process as it was shown when the owner chose it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chosen {
    pub key: Key,
    pub program: String,
}

impl From<&Process> for Chosen {
    fn from(process: &Process) -> Self {
        Self {
            key: process.key,
            program: process.facts.program.clone(),
        }
    }
}

/// Windows to close, and the processes that are the app itself.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Closing {
    /// Each window with the number of the process it was seen with.
    pub windows: Vec<(isize, u32)>,
    pub app: Vec<Chosen>,
    /// Only a window of several: the app is meant to stay.
    pub one_window: bool,
}

/// Starts an app again the way Tiddy starts it.
pub type Launch = Box<dyn FnOnce() -> Result<(), String> + Send>;

pub enum Order {
    Switch(isize),
    Minimize(isize),
    Restore(isize),
    /// Asks, as the window's own close button does.
    Close(Closing),
    /// Asks several apps to close, each by its name. None is ever ended.
    CloseAll(Vec<(String, Closing)>),
    /// Ends these at once. What was not saved is lost.
    End(Vec<Chosen>),
    /// Asks the app to close, and starts it again once it is gone.
    Restart(Closing, Launch),
}

/// What came of an order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Done,
    /// Its windows are gone and it runs on.
    InBackground,
    /// A window is still there: it may be asking something.
    StillOpen,
    NotResponding,
    /// It had ended by itself.
    AlreadyGone,
    NeedsAdmin,
    Refused(Why),
    /// So many of so many ended.
    Partly(usize, usize),
    /// What came of each of several apps.
    Each(Vec<(String, Outcome)>),
    /// A test copy leaves other programs alone.
    TestCopy,
    Failed(String),
}

impl Order {
    /// What happened to `name`, and whether it is what was asked for.
    pub fn say(&self, name: &str, outcome: &Outcome) -> (String, bool) {
        if let Outcome::Each(each) = outcome {
            return say_each(each);
        }
        let ended = matches!(self, Order::End(_));
        let text = match outcome {
            Outcome::Done => match self {
                Order::Close(closing) if closing.one_window => format!("Closed a window of {name}"),
                Order::Close(_) | Order::CloseAll(_) => format!("Closed {name}"),
                Order::End(_) => format!("Ended {name}"),
                Order::Restart(..) => format!("Restarted {name}"),
                Order::Switch(_) | Order::Minimize(_) | Order::Restore(_) => String::new(),
            },
            Outcome::InBackground => {
                format!("{name} closed its windows and still runs in the background")
            }
            Outcome::StillOpen => {
                format!("{name} is still open. It may be asking about unsaved work")
            }
            Outcome::NotResponding => {
                format!("{name} is not responding. End task closes it by force")
            }
            Outcome::AlreadyGone => format!("{name} had already closed"),
            Outcome::NeedsAdmin => {
                format!("{name} has more rights than Tiddy. Run Tiddy as administrator for this")
            }
            Outcome::Refused(why) => format!("Tiddy does not end {name}: {}", why.text()),
            Outcome::Partly(done, of) => format!("Ended {done} of {of} processes of {name}"),
            Outcome::Each(_) => String::new(),
            Outcome::TestCopy => "A test copy leaves other programs alone".to_owned(),
            Outcome::Failed(error) if ended => format!("Windows did not end {name}: {error}"),
            Outcome::Failed(error) => format!("{name}: {error}"),
        };
        (
            text,
            matches!(
                outcome,
                Outcome::Done | Outcome::InBackground | Outcome::AlreadyGone
            ),
        )
    }
}

/// What came of closing several apps: a line for all of them, and below it
/// one for each that is not simply closed.
fn say_each(each: &[(String, Outcome)]) -> (String, bool) {
    let shut = |outcome: &Outcome| matches!(outcome, Outcome::Done | Outcome::AlreadyGone);
    let closed = each.iter().filter(|(_, outcome)| shut(outcome)).count();
    let first = match (closed, each.len()) {
        (1, 1) => "Closed 1 app".to_owned(),
        (closed, all) if closed == all => format!("Closed {all} apps"),
        (closed, all) => format!("Closed {closed} of {all} apps"),
    };
    let order = Order::Close(Closing::default());
    let rest =
        each.iter()
            .filter(|(_, outcome)| !shut(outcome))
            .map(|(name, outcome)| match outcome {
                // Nothing is ended from here, so that is not offered either.
                Outcome::NotResponding => format!("{name} is not responding and stays open"),
                _ => order.say(name, outcome).0,
            });
    let lines: Vec<String> = std::iter::once(first).chain(rest).collect();
    (lines.join("\n"), closed == each.len())
}

/// The one program a test copy of Tiddy may close or end.
pub const DUMMY: &str = "tasks-dummy.exe";

/// Carries `order` out. This can take many seconds: never call it on the
/// interface thread. With `rehearsal`, only [`DUMMY`] is touched.
pub fn carry_out(order: &mut Order, rehearsal: bool) -> Outcome {
    if rehearsal && !order.is_harmless() {
        return Outcome::TestCopy;
    }
    match order {
        Order::Switch(at) => switch_to(*at),
        Order::Minimize(at) => show(*at, false),
        Order::Restore(at) => show(*at, true),
        Order::Close(closing) => close(closing, CLOSE_WAIT),
        Order::CloseAll(all) => Outcome::Each(close_all(all)),
        Order::End(chosen) => end(chosen),
        Order::Restart(closing, launch) => match close(closing, RESTART_WAIT) {
            Outcome::Done | Outcome::AlreadyGone => {
                match std::mem::replace(launch, Box::new(|| Ok(())))() {
                    Ok(()) => Outcome::Done,
                    Err(error) => Outcome::Failed(error),
                }
            }
            other => other,
        },
    }
}

impl Order {
    /// Whether all it touches is the program made for tests.
    fn is_harmless(&self) -> bool {
        let dummy =
            |at: isize| window::file_name(&window::program_of(window::process_id(at))) == DUMMY;
        match self {
            Order::Switch(at) | Order::Minimize(at) | Order::Restore(at) => dummy(*at),
            Order::Close(closing) | Order::Restart(closing, _) => {
                closing.windows.iter().all(|(at, _)| dummy(*at))
            }
            Order::CloseAll(all) => all
                .iter()
                .all(|(_, closing)| closing.windows.iter().all(|(at, _)| dummy(*at))),
            Order::End(chosen) => chosen.iter().all(|one| one.program == DUMMY),
        }
    }
}

/// Whether Windows says that a window has stopped answering.
pub fn hangs(at: isize) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::IsHungAppWindow;
    // SAFETY: a question about a window, which may already be gone.
    unsafe { IsHungAppWindow(window::handle(at)) }.as_bool()
}

fn show(at: isize, up: bool) -> Outcome {
    use windows::Win32::UI::WindowsAndMessaging::{SW_MINIMIZE, SW_RESTORE, ShowWindowAsync};
    if !window::exists(at) {
        return Outcome::AlreadyGone;
    }
    // SAFETY: the request is left with the window's own thread, so this
    // returns even if that hangs.
    let asked = unsafe {
        ShowWindowAsync(
            window::handle(at),
            if up { SW_RESTORE } else { SW_MINIMIZE },
        )
    };
    match asked.as_bool() {
        true => Outcome::Done,
        false if hangs(at) => Outcome::NotResponding,
        false => Outcome::NeedsAdmin,
    }
}

fn switch_to(at: isize) -> Outcome {
    use windows::Win32::UI::WindowsAndMessaging::{IsIconic, SetForegroundWindow};
    if !window::exists(at) {
        return Outcome::AlreadyGone;
    }
    // SAFETY: plain calls on a window, which may already be gone.
    unsafe {
        if IsIconic(window::handle(at)).as_bool() {
            show(at, true);
        }
        let _ = SetForegroundWindow(window::handle(at));
    }
    let until = Instant::now() + Duration::from_millis(600);
    while Instant::now() < until {
        if window::foreground() == at {
            return Outcome::Done;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    // Joining the input of a window that hangs would hang this as well, so
    // the second way is only for one that answers.
    match hangs(at) || hangs(window::foreground()) {
        false if window::bring_forward(at) => Outcome::Done,
        true => Outcome::NotResponding,
        false => Outcome::Failed("Windows kept another window in front".to_owned()),
    }
}

/// Asks several apps to close, all at once, so that one that asks about
/// unsaved work does not hold up the others. Each is looked at again first.
fn close_all(all: &[(String, Closing)]) -> Vec<(String, Outcome)> {
    let one = |closing: &Closing| {
        let Some(first) = closing.app.first() else {
            return Outcome::Refused(Why::Unknown);
        };
        let process = match the_same(
            first.key,
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
        ) {
            Ok(process) => process,
            Err(outcome) => return outcome,
        };
        let path = window::program_of(first.key.id);
        match read::never(&process, first.key.id, &path, &window::file_name(&path)) {
            Some(why) => Outcome::Refused(why),
            None => close(closing, CLOSE_WAIT),
        }
    };
    std::thread::scope(|scope| {
        let under_way: Vec<_> = all
            .iter()
            .map(|(name, closing)| (name, scope.spawn(move || one(closing))))
            .collect();
        let done = |(name, thread): (&String, std::thread::ScopedJoinHandle<'_, Outcome>)| {
            let gone = |_| Outcome::Failed("it could not be asked to close".to_owned());
            (name.clone(), thread.join().unwrap_or_else(gone))
        };
        under_way.into_iter().map(done).collect()
    })
}

/// Asks the windows to close, and watches what they do for up to `wait`.
fn close(closing: &Closing, wait: Duration) -> Outcome {
    use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};
    // Many an app hides its window when asked to close it, and goes on.
    let there = |(at, id): &(isize, u32)| {
        window::exists(*at) && window::process_id(*at) == *id && window::is_visible(*at)
    };
    let open: Vec<_> = closing.windows.iter().copied().filter(there).collect();
    if open.is_empty() {
        // The app may have made itself another window since it was looked
        // at: it is only gone if its process is.
        let runs = closing.app.first().is_some_and(|first| {
            let rights = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE;
            match the_same(first.key, rights) {
                Ok(process) => !has_ended(&process),
                Err(outcome) => outcome != Outcome::AlreadyGone,
            }
        });
        return match runs && !closing.one_window {
            true => Outcome::InBackground,
            false => Outcome::AlreadyGone,
        };
    }
    // Held open, so that no other process can take their numbers.
    let app: Vec<Handle> = closing
        .app
        .iter()
        .filter_map(|one| {
            the_same(
                one.key,
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            )
            .ok()
        })
        .collect();
    let mut denied = false;
    for (at, _) in &open {
        // SAFETY: the message is left for the window; nothing waits for it.
        let asked =
            unsafe { PostMessageW(Some(window::handle(*at)), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        denied |= asked.is_err_and(|error| error.code() == E_ACCESSDENIED);
    }
    if denied {
        return Outcome::NeedsAdmin;
    }
    // Its first process is the app: the others can outlive it a little.
    let gone = || app.first().is_some_and(has_ended);
    let until = Instant::now() + wait;
    let mut shut = None;
    while Instant::now() < until {
        std::thread::sleep(Duration::from_millis(60));
        if !open.iter().any(there) {
            if closing.one_window || gone() {
                return Outcome::Done;
            }
            // Its windows are gone; it gets a moment to end as well.
            let since = *shut.get_or_insert_with(Instant::now);
            if since.elapsed() > wait / 3 {
                break;
            }
        }
    }
    let left: Vec<_> = open.iter().filter(|one| there(one)).collect();
    if left.is_empty() {
        Outcome::InBackground
    } else if left.iter().any(|(at, _)| hangs(*at)) {
        Outcome::NotResponding
    } else {
        Outcome::StillOpen
    }
}

fn has_ended(process: &Handle) -> bool {
    // SAFETY: the handle is open and may be waited on.
    unsafe { WaitForSingleObject(process.0, 0) == WAIT_OBJECT_0 }
}

/// Opens the process with this number, if it is still the same process.
/// While the handle is open its number cannot go to another one.
fn the_same(key: Key, rights: PROCESS_ACCESS_RIGHTS) -> Result<Handle, Outcome> {
    let process = Handle::open(key.id, rights).map_err(|error| match error.code() {
        E_ACCESSDENIED => Outcome::NeedsAdmin,
        // There is no process with this number.
        _ => Outcome::AlreadyGone,
    })?;
    match process.times() {
        Some((born, _)) if key.born != 0 && born == key.born => Ok(process),
        _ => Err(Outcome::AlreadyGone),
    }
}

/// Ends `chosen`, the first first. All of them are looked at again before
/// any is ended, and if the first may not be ended, none is.
fn end(chosen: &[Chosen]) -> Outcome {
    let rights = PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE;
    let mut held = Vec::new();
    let mut problem = None;
    for (place, one) in chosen.iter().enumerate() {
        let looked = the_same(one.key, rights).and_then(|process| {
            let path = window::program_of(one.key.id);
            let program = window::file_name(&path);
            match read::never(&process, one.key.id, &path, &program) {
                Some(why) => Err(Outcome::Refused(why)),
                None => Ok(process),
            }
        });
        match looked {
            Ok(process) => held.push(process),
            Err(Outcome::AlreadyGone) => {}
            // It could not be opened to be ended: say why, if it is more
            // than a lack of rights.
            Err(outcome) if place == 0 => return explain(one, outcome),
            Err(outcome) => problem = Some(outcome),
        }
    }
    if held.is_empty() {
        return problem.unwrap_or(Outcome::AlreadyGone);
    }
    let mut error = None;
    for process in &held {
        // SAFETY: the handle is open with the right to do this. A process
        // that has ended meanwhile gives an error, and does no harm.
        if let Err(said) = unsafe { TerminateProcess(process.0, 1) }
            && !has_ended(process)
        {
            error = Some(said.message());
        }
    }
    let until = Instant::now() + END_WAIT;
    while Instant::now() < until && !held.iter().all(has_ended) {
        std::thread::sleep(Duration::from_millis(20));
    }
    let done = held.iter().filter(|process| has_ended(process)).count();
    match (done == held.len(), problem, error) {
        (true, None, _) => Outcome::Done,
        (false, _, Some(error)) if done == 0 => Outcome::Failed(error),
        (false, _, None) if done == 0 => {
            Outcome::Failed("it is waiting for a driver or a disk".to_owned())
        }
        _ => Outcome::Partly(done, chosen.len()),
    }
}

fn explain(one: &Chosen, outcome: Outcome) -> Outcome {
    if outcome != Outcome::NeedsAdmin {
        return outcome;
    }
    let Ok(process) = the_same(one.key, PROCESS_QUERY_LIMITED_INFORMATION) else {
        return outcome;
    };
    let path = window::program_of(one.key.id);
    match read::never(&process, one.key.id, &path, &window::file_name(&path)) {
        Some(why) => Outcome::Refused(why),
        None => outcome,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Child, Command, Stdio};

    /// A program of the test's own, which does nothing for a while.
    fn idler() -> Child {
        Command::new("ping")
            .args(["-n", "60", "127.0.0.1"])
            .stdout(Stdio::null())
            .spawn()
            .expect("ping starts")
    }

    fn chosen(child: &Child) -> Chosen {
        let process =
            Handle::open(child.id(), PROCESS_QUERY_LIMITED_INFORMATION).expect("our own child");
        let (born, _) = process.times().expect("its times");
        Chosen {
            key: Key {
                id: child.id(),
                born,
            },
            program: "ping.exe".to_owned(),
        }
    }

    #[test]
    fn closing_several_says_what_did_not_close() {
        let said = |each: &[(&str, Outcome)]| {
            let own = |(name, outcome): &(&str, Outcome)| ((*name).to_owned(), outcome.clone());
            say_each(&each.iter().map(own).collect::<Vec<_>>())
        };
        let all = said(&[("A", Outcome::Done), ("B", Outcome::AlreadyGone)]);
        assert_eq!(all, ("Closed 2 apps".to_owned(), true));
        let (text, well) = said(&[
            ("A", Outcome::Done),
            ("B", Outcome::StillOpen),
            ("C", Outcome::InBackground),
            ("D", Outcome::NotResponding),
        ]);
        assert!(!well);
        assert!(text.starts_with("Closed 1 of 4 apps\nB is still open."));
        assert!(text.contains("C closed its windows and still runs in the background"));
        assert!(text.ends_with("D is not responding and stays open"));
    }

    #[test]
    fn several_are_closed_only_if_they_are_still_the_same() {
        let mut child = idler();
        let mut other = chosen(&child);
        other.key.born += 1;
        let closing = Closing {
            app: vec![other],
            ..Closing::default()
        };
        let each = close_all(&[
            ("Another".to_owned(), closing),
            ("Nobody".to_owned(), Closing::default()),
        ]);
        assert_eq!(each[0].1, Outcome::AlreadyGone);
        assert_eq!(each[1].1, Outcome::Refused(Why::Unknown));
        assert!(child.try_wait().expect("its state").is_none());
        child.kill().expect("it ends");
    }

    #[test]
    fn what_still_runs_without_its_window_is_not_started_again() {
        let mut child = idler();
        let closing = Closing {
            app: vec![chosen(&child)],
            ..Closing::default()
        };
        assert_eq!(close(&closing, CLOSE_WAIT), Outcome::InBackground);
        let started = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let tell = started.clone();
        let launch: Launch = Box::new(move || {
            tell.store(true, std::sync::atomic::Ordering::Relaxed);
            Ok(())
        });
        let mut order = Order::Restart(closing.clone(), launch);
        assert_eq!(carry_out(&mut order, false), Outcome::InBackground);
        assert!(!started.load(std::sync::atomic::Ordering::Relaxed));
        child.kill().expect("our own child");
        let _ = child.wait();
        assert_eq!(close(&closing, CLOSE_WAIT), Outcome::AlreadyGone);
    }

    #[test]
    fn a_process_is_ended_and_seen_to_be_gone() {
        let mut child = idler();
        assert_eq!(end(&[chosen(&child)]), Outcome::Done);
        assert!(child.try_wait().expect("its state").is_some());
        // Asked again, it says so and does nothing.
        let gone = Chosen {
            key: Key {
                id: child.id(),
                born: 1,
            },
            program: String::new(),
        };
        assert_eq!(end(&[gone]), Outcome::AlreadyGone);
    }

    #[test]
    fn a_reused_number_is_left_alone() {
        let mut child = idler();
        let mut other = chosen(&child);
        // The number is right, but it was another process that was chosen.
        other.key.born -= 1;
        assert_eq!(end(&[other.clone()]), Outcome::AlreadyGone);
        // Not knowing when it started is not knowing who it is.
        other.key.born = 0;
        assert_eq!(end(&[other]), Outcome::AlreadyGone);
        assert!(
            child.try_wait().expect("its state").is_none(),
            "it still runs"
        );
        child.kill().expect("our own child");
        let _ = child.wait();
    }

    #[test]
    fn nothing_is_ended_if_the_first_may_not_be() {
        let mut child = idler();
        let own = Handle::open(std::process::id(), PROCESS_QUERY_LIMITED_INFORMATION)
            .expect("this process");
        let (born, _) = own.times().expect("its times");
        let own = Chosen {
            key: Key {
                id: std::process::id(),
                born,
            },
            program: String::new(),
        };
        assert_eq!(end(&[own, chosen(&child)]), Outcome::Refused(Why::Tiddy));
        assert!(
            child.try_wait().expect("its state").is_none(),
            "it still runs"
        );
        child.kill().expect("our own child");
        let _ = child.wait();
    }

    #[test]
    fn a_test_copy_touches_only_the_program_made_for_it() {
        let order = |program: &str| {
            Order::End(vec![Chosen {
                key: Key {
                    id: u32::MAX,
                    born: 1,
                },
                program: program.to_owned(),
            }])
        };
        assert_eq!(
            carry_out(&mut order("notepad.exe"), true),
            Outcome::TestCopy
        );
        assert_eq!(carry_out(&mut order(DUMMY), true), Outcome::AlreadyGone);
    }

    /// With the program made for tests, named by `TASKS_DUMMY`: its window
    /// goes down and up, and it is closed and started again.
    #[test]
    #[ignore = "opens a window of the program made for tests"]
    fn a_program_is_minimized_restored_and_restarted() {
        let program = std::env::var("TASKS_DUMMY").expect("the path of tasks-dummy.exe");
        let mut first = Command::new(&program).spawn().expect("it starts");
        std::thread::sleep(Duration::from_secs(1));
        let window_of = |id: u32| {
            window::top_level()
                .into_iter()
                .find(|at| window::process_id(*at) == id)
        };
        let at = window_of(first.id()).expect("its window");
        let is_down = || {
            std::thread::sleep(Duration::from_millis(400));
            // SAFETY: a question about a window.
            unsafe { windows::Win32::UI::WindowsAndMessaging::IsIconic(window::handle(at)) }
                .as_bool()
        };
        assert_eq!(carry_out(&mut Order::Minimize(at), true), Outcome::Done);
        assert!(is_down());
        assert_eq!(carry_out(&mut Order::Restore(at), true), Outcome::Done);
        assert!(!is_down());

        let (tell, told) = std::sync::mpsc::channel();
        let launch: Launch = Box::new(move || {
            let child = Command::new(&program)
                .spawn()
                .map_err(|error| error.to_string())?;
            tell.send(child).map_err(|error| error.to_string())
        });
        let own = Chosen {
            program: DUMMY.to_owned(),
            ..chosen(&first)
        };
        let closing = Closing {
            windows: vec![(at, first.id())],
            app: vec![own],
            one_window: false,
        };
        assert_eq!(
            carry_out(&mut Order::Restart(closing, launch), true),
            Outcome::Done
        );
        assert!(
            first.try_wait().expect("its state").is_some(),
            "the first one closed"
        );
        let mut second = told.try_recv().expect("it was started again");
        assert!(
            second.try_wait().expect("its state").is_none(),
            "the second one runs"
        );
        second.kill().expect("our own child");
        let _ = second.wait();
    }

    #[test]
    fn what_is_said_is_what_happened() {
        let end = Order::End(Vec::new());
        assert_eq!(
            end.say("Paint", &Outcome::Done),
            ("Ended Paint".to_owned(), true)
        );
        assert!(!end.say("Paint", &Outcome::Partly(1, 3)).1);
        let close = Order::Close(Closing::default());
        assert_eq!(close.say("Paint", &Outcome::Done).0, "Closed Paint");
        for outcome in [
            Outcome::StillOpen,
            Outcome::NotResponding,
            Outcome::NeedsAdmin,
        ] {
            let (text, well) = close.say("Paint", &outcome);
            assert!(!well && !text.starts_with("Closed"), "{text}");
        }
    }
}
