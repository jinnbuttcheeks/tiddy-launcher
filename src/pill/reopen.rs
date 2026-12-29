//! Offering to open the apps again that Tiddy closed, once a game is over.
//!
//! The thread that watches the window in front remembers which program
//! filled the screen last, and tells when that has ended. It looks no more
//! often for this, and not at all while there is nothing to open again. The
//! pill then asks; without a press nothing is opened.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use eframe::egui::{self, Pos2, Rect};

use super::hung::{self, Card};
use super::{DesktopRow, PillApp, geometry};
use crate::peek::window;
use crate::tasks::read::Handle;
use crate::tasks::reopen::{self, Came, Closed};
use crate::ui::theme::Theme;

/// How long a program has to be gone before it counts as over: some start
/// another one in their place.
const SETTLE: Duration = Duration::from_secs(2);
/// How long the offer stays without a press.
const OFFER: f64 = 20.0;
/// How long it stays at least after the pointer has left it.
const LINGER: f64 = 5.0;
/// How long it stays at most, for a pointer that was left there.
const LONGEST: f64 = 60.0;
/// How long the last word stays on the pill.
const LAST_WORD: f64 = 5.0;
/// The most apps the offer names.
const NAMED: usize = 3;

/// Whether there is anything to offer.
static WANTED: AtomicBool = AtomicBool::new(false);

/// A program that filled its display.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Played {
    process: u32,
    /// When it started, or 0 if Windows would not say.
    born: u64,
}

impl Played {
    /// The one in front, if it fills its display as a game does.
    fn in_front() -> Option<Self> {
        let at = hung::front();
        let process = window::process_id(at);
        let ours = process == 0 || process == std::process::id();
        if ours || !super::fullscreen::is_like_a_game(at) {
            return None;
        }
        Some(Self {
            process,
            born: born(process).unwrap_or(0),
        })
    }

    fn runs(&self) -> bool {
        born(self.process) == Some(self.born)
    }
}

/// When the process with this number started: 0 if Windows would not say,
/// and `None` if there is none or it has ended.
fn born(process: u32) -> Option<u64> {
    use windows::Win32::Foundation::{E_ACCESSDENIED, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };
    let rights = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE;
    match Handle::open(process, rights) {
        // SAFETY: the handle is open and may be waited on. A process that
        // has ended keeps its number while anything holds it open.
        Ok(open) if unsafe { WaitForSingleObject(open.0, 0) } == WAIT_OBJECT_0 => None,
        Ok(open) => Some(open.times().map_or(0, |(born, _)| born)),
        Err(error) if error.code() == E_ACCESSDENIED => Some(0),
        Err(_) => None,
    }
}

/// Follows the program that filled the screen last until it has ended.
#[derive(Default)]
pub(super) struct Finish {
    last: Option<Played>,
    gone: Option<Instant>,
}

impl Finish {
    /// Looks now, and returns whether it has just ended.
    pub(super) fn look(&mut self) -> bool {
        if !WANTED.load(Relaxed) {
            *self = Self::default();
            return false;
        }
        self.step(Played::in_front(), Played::runs, Instant::now())
    }

    fn step(
        &mut self,
        front: Option<Played>,
        runs: impl FnOnce(&Played) -> bool,
        now: Instant,
    ) -> bool {
        if front.is_some() {
            self.last = front;
            self.gone = None;
            return false;
        }
        let Some(last) = &self.last else {
            return false;
        };
        if runs(last) {
            self.gone = None;
            return false;
        }
        let since = *self.gone.get_or_insert(now);
        let over = now.duration_since(since) >= SETTLE;
        if over {
            *self = Self::default();
        }
        over
    }

    /// When to look next, if sooner than otherwise.
    pub(super) fn next_look(&self) -> Option<Duration> {
        self.gone.map(|_| SETTLE + Duration::from_millis(50))
    }
}

/// What the pill offers.
struct Offer {
    apps: Vec<Closed>,
    opening: bool,
    /// What came of it; from then on it has no buttons.
    said: Option<String>,
    /// When it goes away, once it has been seen.
    until: Option<f64>,
    shown: Option<f64>,
}

impl Offer {
    fn title(&self) -> String {
        match &self.apps[..] {
            [one] => format!("Reopen {}?", one.name),
            more => format!("Reopen {} apps?", more.len()),
        }
    }

    fn text(&self) -> String {
        let names: Vec<&str> = self.apps.iter().map(|one| one.name.as_str()).collect();
        let who = match names.len() {
            1 => return "Unsaved work cannot come back.".to_owned(),
            all if all > NAMED => {
                format!("{} and {} more.", names[..NAMED].join(", "), all - NAMED)
            }
            _ => format!("{}.", names.join(", ")),
        };
        format!("{who} Unsaved work cannot come back.")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    NotNow,
    Choose,
    Reopen,
}

const WAYS: [(Way, &str, f32); 3] = [
    (Way::NotNow, "Not now", 78.0),
    (Way::Choose, "Choose\u{2026}", 80.0),
    (Way::Reopen, "Reopen", 80.0),
];

pub(super) struct ReopenOffer {
    /// The program that filled the screen has ended.
    over: (Sender<()>, Receiver<()>),
    /// The apps to offer: those that are not open.
    ready: (Sender<Vec<Closed>>, Receiver<Vec<Closed>>),
    now: Option<Offer>,
}

impl Default for ReopenOffer {
    fn default() -> Self {
        Self {
            over: channel(),
            ready: channel(),
            now: None,
        }
    }
}

impl ReopenOffer {
    /// Where the watching thread leaves its news.
    pub(super) fn teller(&self) -> Sender<()> {
        self.over.0.clone()
    }

    pub(super) fn is_up(&self) -> bool {
        self.now.is_some()
    }

    /// Says what came of opening the apps, if that was asked for here.
    pub(super) fn has_come(&mut self, text: &str, now: f64) -> bool {
        match &mut self.now {
            Some(offer) if offer.opening => {
                offer.opening = false;
                offer.said = Some(text.replace('\n', ". "));
                offer.until = Some(now + LAST_WORD);
                true
            }
            _ => false,
        }
    }

    /// For the test hook.
    pub(super) fn in_words(&self) -> String {
        let Some(offer) = &self.now else {
            return String::new();
        };
        format!(
            "{} | {} | opening={} | said={}",
            offer.title(),
            offer.text(),
            offer.opening,
            offer.said.as_deref().unwrap_or_default(),
        )
    }
}

impl PillApp {
    pub(super) fn offer_row(&self) -> DesktopRow {
        DesktopRow {
            title: "   Offer to reopen apps after a game".into(),
            on: Some(self.settings.offer_reopen),
            value: None,
            disabled: false,
        }
    }

    /// Whether the pill has something to say, whichever notice that is.
    pub(super) fn notice_is_up(&self) -> bool {
        self.hang.is_up() || self.offer.is_up()
    }

    /// Whether the closed pill is taken up by the offer. A game that hangs
    /// comes first.
    pub(super) fn offer_shows(&self) -> bool {
        self.offer.is_up() && !self.hang.is_up() && self.shell.phase() == super::Phase::Closed
    }

    /// Takes the news that a game is over, and the presses on the offer.
    pub(super) fn follow_offer(&mut self, ctx: &egui::Context, window: Rect, now: f64) {
        let wanted = self.settings.tasks
            && self.settings.offer_reopen
            && !self.tasks.opening
            && self.tasks.can_reopen().next().is_some();
        if WANTED.swap(wanted, Relaxed) != wanted {
            crate::quiet::ring();
        }
        if self.offer.over.1.try_iter().last().is_some() && wanted && !self.offer.is_up() {
            // Some of them may be open again by now.
            let apps = self.tasks.can_reopen().map(|(one, _)| one.clone());
            let apps = apps.collect();
            let tell = self.offer.ready.0.clone();
            let wake = ctx.clone();
            crate::quiet::spawn("tiddy-reopen-look", move || {
                let _ = tell.send(reopen::not_open(apps));
                wake.request_repaint();
            });
        }
        if let Some(apps) = self.offer.ready.1.try_iter().last()
            && wanted
            && !apps.is_empty()
            && !self.offer.is_up()
        {
            self.offer.now = Some(Offer {
                apps,
                opening: false,
                said: None,
                until: None,
                shown: None,
            });
        }
        if !self.offer_shows() {
            return;
        }
        let card = geometry::notice_rect(window, self.settings.look.theme().form);
        let (pointer, clicked) =
            ctx.input(|i| (i.pointer.interact_pos(), i.pointer.primary_clicked()));
        let over = ctx.input(|i| i.pointer.hover_pos());
        let held = over.is_some_and(|at| card.contains(at));
        let another_game = hung::front_is_real() && super::fullscreen::full_screen_in_front();
        let Some(offer) = &mut self.offer.now else {
            return;
        };
        if !offer.opening {
            let until = offer.until.get_or_insert(now + OFFER);
            let shown = *offer.shown.get_or_insert(now);
            if held && offer.said.is_none() {
                *until = until.max(now + LINGER).min(shown + LONGEST);
            }
            if now >= *until || (another_game && offer.said.is_none()) {
                self.offer.now = None;
                return;
            }
            let left = (*until - now).min(1.0);
            ctx.request_repaint_after(Duration::from_secs_f64(left));
        }
        if offer.opening || offer.said.is_some() || self.hang.grown < 0.9 || !clicked {
            return;
        }
        let choices = hung::lay(card, &WAYS);
        let way = pointer.and_then(|at| choices.iter().find(|(.., rect)| rect.contains(at)));
        match way.map(|(way, ..)| *way) {
            Some(Way::NotNow) => {
                self.offer.now = None;
                self.hand_back();
            }
            Some(Way::Choose) => {
                self.offer.now = None;
                self.open_on_tasks(ctx, None);
                self.tasks.show_closed();
            }
            Some(Way::Reopen) => {
                let programs: Vec<String> = offer.apps.iter().map(Closed::program).collect();
                offer.opening = true;
                self.hand_back();
                self.reopen(ctx, &programs);
            }
            None => {}
        }
    }

    /// A press gives Tiddy the keyboard, which belongs to another program.
    fn hand_back(&self) {
        if let Some(win) = &self.win {
            win.give_focus_back();
        }
    }

    /// Opens those of the closed apps that are named, on another thread.
    pub(super) fn reopen(&mut self, ctx: &egui::Context, programs: &[String]) {
        let apps: Vec<_> = self
            .tasks
            .can_reopen()
            .filter(|(one, _)| programs.contains(&one.program()))
            .map(|(one, tile)| (one.clone(), tile.clone()))
            .collect();
        if self.tasks.opening {
            return;
        }
        self.tasks.opening = true;
        let tell = self.tasks.came.0.clone();
        let wake = ctx.clone();
        let data = self.data_dir.clone();
        let rehearsal = self.launch.control.is_some();
        crate::quiet::spawn("tiddy-reopen", move || {
            let came = reopen::reopen(&apps, &data, rehearsal);
            let each: Vec<(Closed, Came)> =
                apps.into_iter().map(|(one, _)| one).zip(came).collect();
            let _ = tell.send(each);
            wake.request_repaint();
        });
    }

    /// Draws the offer on the grown pill's `card`.
    pub(super) fn draw_offer(
        &self,
        painter: &egui::Painter,
        theme: &Theme,
        card: Rect,
        alpha: f32,
        pointer: Option<Pos2>,
    ) {
        let Some(offer) = &self.offer.now else {
            return;
        };
        let buttons = match offer.opening || offer.said.is_some() {
            true => Vec::new(),
            false => hung::lay(card, &WAYS)
                .map(|(_, label, rect)| (label, rect, false))
                .to_vec(),
        };
        let text = match (&offer.said, offer.opening) {
            (Some(said), _) => said.clone(),
            (None, true) => "Opening\u{2026}".to_owned(),
            (None, false) => offer.text(),
        };
        let title = match &offer.said {
            Some(_) => "Reopen apps".to_owned(),
            None => offer.title(),
        };
        let card = Card {
            rect: card,
            title: &title,
            text: &text,
            colour: theme.mid,
            buttons: &buttons,
        };
        card.draw(painter, theme, alpha, pointer);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GAME: Played = Played {
        process: 7,
        born: 1,
    };

    #[test]
    fn a_game_is_over_once_its_process_stays_gone() {
        let start = Instant::now();
        let at = |seconds: u64| start + Duration::from_secs(seconds);
        let mut finish = Finish::default();
        assert!(!finish.step(None, |_| false, at(0)), "nothing was played");
        assert!(!finish.step(Some(GAME), |_| true, at(1)));
        // Behind another window it is not over.
        assert!(!finish.step(None, |_| true, at(60)));
        assert_eq!(finish.next_look(), None);
        assert!(!finish.step(None, |_| false, at(61)));
        assert!(finish.next_look().is_some());
        assert!(finish.step(None, |_| false, at(64)));
        // It is told once.
        assert!(!finish.step(None, |_| false, at(65)));
    }

    #[test]
    fn a_launcher_that_makes_way_for_its_game_is_not_the_end() {
        let start = Instant::now();
        let at = |seconds: u64| start + Duration::from_secs(seconds);
        let mut finish = Finish::default();
        finish.step(
            Some(Played {
                process: 3,
                born: 1,
            }),
            |_| true,
            at(0),
        );
        assert!(!finish.step(None, |_| false, at(1)));
        assert!(!finish.step(Some(GAME), |_| true, at(2)));
        assert!(!finish.step(None, |played| *played == GAME, at(9)));
    }

    #[test]
    fn a_process_that_ended_is_not_taken_for_one_that_runs() {
        assert!(born(std::process::id()).is_some_and(|born| born != 0));
        // No process has this number: they are multiples of four.
        assert_eq!(born(3_999_999_999), None);
    }

    #[test]
    fn the_offer_names_a_few_apps_and_promises_no_work_back() {
        let app = |name: &str| Closed {
            seen: Default::default(),
            name: name.to_owned(),
            at: String::new(),
            ticked: true,
        };
        let offer = |names: &[&str]| Offer {
            apps: names.iter().map(|name| app(name)).collect(),
            opening: false,
            said: None,
            until: None,
            shown: None,
        };
        let four = offer(&["Chat", "Paint", "Music", "Notes"]);
        assert_eq!(four.title(), "Reopen 4 apps?");
        assert!(four.text().starts_with("Chat, Paint, Music and 1 more."));
        assert_eq!(offer(&["Chat"]).title(), "Reopen Chat?");
        assert!(offer(&["Chat"]).text().contains("Unsaved work"));
    }
}
