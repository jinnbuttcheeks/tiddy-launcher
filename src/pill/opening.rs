//! Opens games, apps and folders away from the thread that draws. Opening
//! one asks Windows' desktop or another program to do it, and one that is
//! busy may take seconds to answer, during which the panel would stand still.

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::time::Duration;

use super::PillApp;
use crate::diagnostics::{self, Kind};

type Outcome = Result<(), String>;
type Job = Box<dyn FnOnce() + Send>;

/// How long the panel waits for the answer before it goes on drawing. Nearly
/// always it is there by then, and the panel closes at once.
const AT_ONCE: Duration = Duration::from_millis(120);

/// What is being opened, and the thread that does it.
#[derive(Default)]
pub(super) struct Opening {
    /// Lives on after a job, since Windows may still be at work for the
    /// thread that asked it.
    worker: Option<Sender<Job>>,
    waiting: Option<(String, Receiver<Outcome>)>,
    /// The panel was closed meanwhile, so nobody waits for the answer.
    left: bool,
}

impl Opening {
    /// Has `job` done, and returns how it went if that is known in no time.
    /// `wake` is called once it is done.
    fn start(
        &mut self,
        name: &str,
        job: impl FnOnce() -> Outcome + Send + 'static,
        wake: impl Fn() + Send + 'static,
    ) -> Option<Outcome> {
        if let Some((name, _)) = self.waiting.take() {
            // Whoever does not answer holds up its own thread only.
            diagnostics::unexpected(Kind::Worker, || {
                format!("opening {name} takes long, and something else is opened")
            });
            self.worker = None;
        }
        let (tell, news) = channel();
        let job: Job = Box::new(move || {
            let _ = tell.send(job());
            wake();
        });
        let sent = match &self.worker {
            Some(worker) => worker.send(job).map_err(|back| back.0),
            None => Err(job),
        };
        if let Err(first) = sent {
            let worker = worker();
            // It has just been started and takes this.
            let _ = worker.send(first);
            self.worker = Some(worker);
        }
        match news.recv_timeout(AT_ONCE) {
            Ok(outcome) => Some(outcome),
            Err(RecvTimeoutError::Timeout) => {
                self.waiting = Some((name.to_owned(), news));
                self.left = false;
                None
            }
            Err(RecvTimeoutError::Disconnected) => Some(Err(gone(name))),
        }
    }

    /// The panel closes: the answer closes no other one later.
    pub(super) fn leave(&mut self) {
        self.left = true;
    }

    /// How it went, once that is known, if anybody still waits for it.
    fn news(&mut self) -> Option<Outcome> {
        let (name, news) = self.waiting.as_ref()?;
        let outcome = match news.try_recv() {
            Ok(outcome) => outcome,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err(gone(name)),
        };
        if self.left
            && let Err(error) = &outcome
        {
            diagnostics::note(Kind::Error, || error.clone());
        }
        self.waiting = None;
        (!self.left).then_some(outcome)
    }
}

fn gone(name: &str) -> String {
    format!("{name} could not be opened")
}

fn worker() -> Sender<Job> {
    let (sender, jobs) = channel::<Job>();
    crate::quiet::spawn("tiddy-open", move || {
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        // What Windows opens some files with needs it. The thread lives as
        // long as Tiddy does.
        // SAFETY: the first call on a thread that is new.
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        for job in jobs {
            job();
        }
    });
    sender
}

impl PillApp {
    /// Has `job` open `name`, and closes the panel once it is open.
    pub(super) fn open_away(
        &mut self,
        name: &str,
        job: impl FnOnce() -> Outcome + Send + 'static,
        now: f64,
    ) {
        let ctx = self.win.as_ref().map(|win| win.context().clone());
        let wake = move || {
            if let Some(ctx) = &ctx {
                ctx.request_repaint();
            }
        };
        match self.opening.start(name, job, wake) {
            Some(outcome) => self.opened(outcome, now),
            None => self.say(format!("Opening {name}\u{2026}"), now),
        }
    }

    /// Once a frame: closes the panel, or says why nothing opened.
    pub(super) fn follow_opening(&mut self, now: f64) {
        if let Some(outcome) = self.opening.news() {
            self.opened(outcome, now);
        }
    }

    fn opened(&mut self, outcome: Outcome, now: f64) {
        match outcome {
            Ok(()) => self.close(false),
            Err(error) => self.complain(error, now),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn what_opens_quickly_is_known_at_once() {
        let mut opening = Opening::default();
        for _ in 0..100 {
            assert_eq!(opening.start("a", || Ok(()), || {}), Some(Ok(())));
        }
        let failed = opening.start("a", || Err("no".to_owned()), || {});
        assert_eq!(failed, Some(Err("no".to_owned())));
        assert!(opening.news().is_none());
    }

    #[test]
    fn what_hangs_holds_up_neither_the_panel_nor_the_next_one() {
        let mut opening = Opening::default();
        let (release, held) = channel::<()>();
        let (woken, wakes) = channel();
        let started = Instant::now();
        let slow = move || {
            let _ = held.recv();
            Err("late".to_owned())
        };
        assert_eq!(opening.start("slow", slow, || {}), None);
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(opening.news().is_none());
        // Another one meanwhile, whose own news is told.
        assert_eq!(opening.start("next", || Ok(()), || {}), Some(Ok(())));
        drop(release);

        let (release, held) = channel::<()>();
        let slow = move || {
            let _ = held.recv();
            Ok(())
        };
        let wake = move || {
            let _ = woken.send(());
        };
        assert_eq!(opening.start("slow", slow, wake), None);
        drop(release);
        wakes.recv_timeout(Duration::from_secs(5)).unwrap();
        let end = Instant::now() + Duration::from_secs(5);
        let news = loop {
            match opening.news() {
                None if Instant::now() < end => std::thread::yield_now(),
                news => break news,
            }
        };
        assert_eq!(news, Some(Ok(())));
        assert!(opening.news().is_none());
    }

    #[test]
    fn an_answer_after_the_panel_closed_is_nobodys() {
        let mut opening = Opening::default();
        let (release, held) = channel::<()>();
        let (woken, wakes) = channel();
        let slow = move || {
            let _ = held.recv();
            Ok(())
        };
        let wake = move || {
            let _ = woken.send(());
        };
        assert_eq!(opening.start("slow", slow, wake), None);
        opening.leave();
        drop(release);
        wakes.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(opening.news().is_none() && opening.waiting.is_none());
        // The next one is waited for again.
        assert_eq!(opening.start("next", || Ok(()), || {}), Some(Ok(())));
    }
}
