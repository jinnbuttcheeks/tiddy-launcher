//! Telling the owner that a game has stopped responding.
//!
//! The thread that watches the window in front also asks Windows whether
//! that window still answers. Only once it has gone without answering for as
//! long as the owner chose does the pill grow and offer to wait, to close
//! the game or to end it. Nothing is ever closed without a press.

use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use eframe::egui::{self, Align2, Color32, Pos2, Rect, Vec2};

use super::{DesktopRow, PillApp, geometry, tasks_tab};
use crate::peek::window;
use crate::tasks::Key;
use crate::tasks::act::{self, Chosen, Closing, Order, Outcome};
use crate::tasks::read;
use crate::ui::theme::Theme;
use crate::ui::widgets::{self as w, Weight};

/// How long a game may go without answering before the pill says so, in
/// seconds, as Settings steps through it. 0 is off.
const CHOICES: [(u64, &str); 6] = [
    (10, "After 10 seconds"),
    (20, "After 20 seconds"),
    (30, "After 30 seconds"),
    (60, "After a minute"),
    (120, "After 2 minutes"),
    (0, "Off"),
];

/// How often a window that hangs is looked at again. One that answers is
/// looked at only as often as the window in front is anyway.
const LOOK: Duration = Duration::from_secs(1);
/// How often the time doubles, at most, each time the owner chooses to wait.
const MOST_DOUBLINGS: u32 = 4;
/// How long after the first press on End task a second one counts, so that
/// a double click does not end a game.
const SECOND_PRESS: f64 = 0.4;
/// How long the last word stays on the pill.
const LAST_WORD: f64 = 4.0;

static AFTER: AtomicU64 = AtomicU64::new(0);
static WAIT_ON: AtomicBool = AtomicBool::new(false);
/// Test hook: a window to take for the one in front.
static PRETEND: AtomicIsize = AtomicIsize::new(0);

/// Sets after how many seconds the pill speaks up; 0 never looks.
pub(super) fn set_after(seconds: u64) {
    if AFTER.swap(seconds, Relaxed) != seconds {
        crate::quiet::ring();
    }
}

/// The owner chose to wait.
fn wait_on() {
    WAIT_ON.store(true, Relaxed);
    crate::quiet::ring();
}

/// Test hook: takes `at` for the window in front, or 0 for the real one.
pub(super) fn pretend(at: isize) {
    PRETEND.store(at, Relaxed);
    crate::quiet::ring();
}

/// The window in front.
pub(super) fn front() -> isize {
    match PRETEND.load(Relaxed) {
        0 => window::foreground(),
        at => at,
    }
}

/// Whether that is the real one, and not the test hook's.
pub(super) fn front_is_real() -> bool {
    PRETEND.load(Relaxed) == 0
}

/// A window that does not answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Hung {
    window: isize,
    process: u32,
    /// It fills its display, as a game does.
    full: bool,
}

impl Hung {
    /// The window in front, if it hangs.
    fn in_front() -> Option<Self> {
        let front = front();
        if front == 0 {
            return None;
        }
        // Over a window that hangs, Windows lays a picture of its own.
        let at = read::behind(front);
        if !act::hangs(at) {
            return None;
        }
        let process = window::process_id(at);
        let ours = process == 0 || process == std::process::id() || process == read::shell();
        if ours || super::fullscreen::is_shell_class(&window::class_name(at)) {
            return None;
        }
        let full = [front, at]
            .into_iter()
            .any(super::fullscreen::fills_display);
        Some(Self {
            window: at,
            process,
            full,
        })
    }

    fn still_hangs(&self) -> bool {
        window::exists(self.window)
            && window::process_id(self.window) == self.process
            && act::hangs(self.window)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum News {
    Hangs(Hung),
    /// It answers again, or it is gone.
    Over,
}

/// Follows one window from when it stops answering until it answers again.
#[derive(Default)]
pub(super) struct Vigil {
    on: Option<(Hung, Instant)>,
    told: bool,
    waited: u32,
}

impl Vigil {
    /// Looks now, and returns what there is to tell the owner.
    pub(super) fn look(&mut self) -> Option<News> {
        let waits = WAIT_ON.swap(false, Relaxed);
        let after = Duration::from_secs(AFTER.load(Relaxed));
        let seen = match self.on {
            _ if after.is_zero() => None,
            Some((on, _)) => Some(on).filter(Hung::still_hangs),
            None => Hung::in_front(),
        };
        self.step(seen, waits, after, Instant::now())
    }

    /// `seen` is the window being followed if it still hangs, or, while
    /// none is, the one in front if that hangs.
    fn step(
        &mut self,
        seen: Option<Hung>,
        waits: bool,
        after: Duration,
        now: Instant,
    ) -> Option<News> {
        let Some(seen) = seen else {
            let told = self.told;
            *self = Self::default();
            return told.then_some(News::Over);
        };
        let (_, since) = self.on.get_or_insert((seen, now));
        if waits && self.told {
            // Asked again only after twice as long as the last time.
            *since = now;
            self.told = false;
            self.waited = (self.waited + 1).min(MOST_DOUBLINGS);
        }
        if self.told || now.duration_since(*since) < after * 2_u32.pow(self.waited) {
            return None;
        }
        self.told = true;
        Some(News::Hangs(seen))
    }

    /// Whether the owner is being asked about a window now.
    pub(super) fn told(&self) -> bool {
        self.told
    }

    /// When to look next, if sooner than otherwise.
    pub(super) fn next_look(&self) -> Option<Duration> {
        self.on.map(|_| LOOK)
    }
}

/// What the pill says about a game that hangs.
struct Notice {
    hung: Hung,
    /// When its process started, so that no other is taken for it.
    born: u64,
    name: String,
    /// What is being done about it.
    busy: Option<&'static str>,
    /// What came of that.
    said: Option<String>,
    /// When End task was pressed the first time.
    asked: Option<f64>,
    /// When the notice goes away; from then on it has no buttons.
    until: Option<f64>,
    over: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    Wait,
    Close,
    End,
}

const WAYS: [(Way, &str, f32); 3] = [
    (Way::Wait, "Wait", 66.0),
    (Way::Close, "Close", 70.0),
    (Way::End, "End task", 94.0),
];

/// The buttons on the pill's `card`, from left to right.
fn buttons(card: Rect) -> [(Way, &'static str, Rect); 3] {
    lay(card, &WAYS)
}

/// Lays buttons of these widths out at the end of a notice's `card`.
pub(super) fn lay<W: Copy, const N: usize>(
    card: Rect,
    ways: &[(W, &'static str, f32); N],
) -> [(W, &'static str, Rect); N] {
    let gap = 8.0;
    let all = ways.iter().map(|(.., width)| width + gap).sum::<f32>() - gap;
    let mut left = card.right() - 16.0 - all;
    ways.map(|(way, label, width)| {
        let min = Pos2::new(left, card.center().y - 17.0);
        left += width + gap;
        (way, label, Rect::from_min_size(min, Vec2::new(width, 34.0)))
    })
}

/// Both ends of a channel.
type Both<T> = (Sender<T>, Receiver<T>);

pub(super) struct HangNotice {
    news: Both<News>,
    /// The process an order was about, what came of it, and whether that is
    /// what was asked for.
    done: Both<(u32, String, bool)>,
    now: Option<Notice>,
    /// How far the pill has grown to hold it, 0 to 1.
    pub(super) grown: f32,
}

impl Default for HangNotice {
    fn default() -> Self {
        Self {
            news: channel(),
            done: channel(),
            now: None,
            grown: 0.0,
        }
    }
}

impl HangNotice {
    /// Where the watching thread leaves its news.
    pub(super) fn teller(&self) -> Sender<News> {
        self.news.0.clone()
    }

    pub(super) fn is_up(&self) -> bool {
        self.now.is_some()
    }

    /// For the test hook.
    pub(super) fn in_words(&self) -> String {
        let Some(notice) = &self.now else {
            return String::new();
        };
        format!(
            "{} | busy={} | said={} | asked={} | leaving={}",
            notice.name,
            notice.busy.unwrap_or_default(),
            notice.said.as_deref().unwrap_or_default(),
            notice.asked.is_some(),
            notice.until.is_some(),
        )
    }
}

/// Closes or ends the app of `hung`, if it is still the same one.
fn carry_out(hung: Hung, born: u64, name: &str, end: bool, rehearsal: bool) -> (String, bool) {
    let view = read::Reader::default().look();
    let same = |app: &&crate::tasks::App| {
        app.processes
            .iter()
            .any(|one| one.key.id == hung.process && one.key.born == born)
    };
    let mut order = match end {
        true => Order::End(Vec::new()),
        false => Order::Close(Closing::default()),
    };
    if born == 0 {
        return order.say(name, &Outcome::NeedsAdmin);
    }
    let Some(app) = view.app_of(hung.process).filter(same) else {
        return order.say(name, &Outcome::AlreadyGone);
    };
    let key = Key {
        id: hung.process,
        born,
    };
    match &mut order {
        Order::End(chosen) => {
            let ends = tasks_tab::concerned(app, key);
            if let Some(why) = ends.first().and_then(|first| first.facts.never) {
                return order.say(name, &Outcome::Refused(why));
            }
            *chosen = ends
                .into_iter()
                .filter(|one| one.facts.never.is_none())
                .map(Chosen::from)
                .collect();
        }
        Order::Close(closing) => {
            *closing = tasks_tab::closing_with(app, key, (hung.window, hung.process));
        }
        _ => {}
    }
    let outcome = act::carry_out(&mut order, rehearsal);
    order.say(name, &outcome)
}

impl PillApp {
    /// After how long the pill speaks up, given the owner's settings.
    pub(super) fn apply_hang_notice(&self) {
        set_after(match self.settings.tasks {
            true => self.settings.hang_notice_seconds,
            false => 0,
        });
    }

    pub(super) fn hang_row(&self) -> DesktopRow {
        let seconds = self.settings.hang_notice_seconds;
        let value = match CHOICES.iter().find(|(choice, _)| *choice == seconds) {
            Some((_, text)) => (*text).to_owned(),
            None => format!("After {seconds} seconds"),
        };
        DesktopRow {
            title: "   Say when a game hangs".into(),
            on: None,
            value: Some(value.into()),
            disabled: false,
        }
    }

    pub(super) fn step_hang_notice(&mut self) {
        let seconds = self.settings.hang_notice_seconds;
        let at = CHOICES.iter().position(|(choice, _)| *choice == seconds);
        let next = at.map_or(2, |at| (at + 1) % CHOICES.len());
        self.settings.hang_notice_seconds = CHOICES[next].0;
        self.apply_hang_notice();
    }

    /// Whether the closed pill is taken up by the notice.
    pub(super) fn hang_shows(&self) -> bool {
        self.hang.is_up() && self.shell.phase() == super::Phase::Closed
    }

    /// Takes what the watching thread and the orders have to say, and the
    /// presses on the notice.
    pub(super) fn follow_hang(&mut self, ctx: &egui::Context, window: Rect, now: f64) {
        while let Ok(news) = self.hang.news.1.try_recv() {
            match news {
                News::Hangs(hung) => self.say_it_hangs(hung),
                News::Over => {
                    if let Some(notice) = &mut self.hang.now {
                        notice.over = true;
                        // While something is being done, that has the last
                        // word; so has what was already said.
                        if notice.busy.is_none() && notice.until.is_none() {
                            self.hang.now = None;
                        }
                    }
                }
            }
        }
        while let Ok((process, text, well)) = self.hang.done.1.try_recv() {
            if let Some(notice) = &mut self.hang.now
                && notice.hung.process == process
            {
                notice.busy = None;
                notice.said = Some(text);
                if well || notice.over {
                    notice.until = Some(now + LAST_WORD);
                }
            }
        }
        if let Some(until) = self.hang.now.as_ref().and_then(|notice| notice.until) {
            if now >= until {
                self.hang.now = None;
            } else {
                ctx.request_repaint_after(Duration::from_secs_f64(until - now));
            }
        }
        if !self.hang_shows() || self.hang.grown < 0.9 {
            return;
        }
        let pressed = ctx.input(|i| {
            let clicked = i.pointer.primary_clicked();
            i.pointer.interact_pos().filter(|_| clicked)
        });
        let form = self.settings.look.theme().form;
        let card = geometry::notice_rect(window, form);
        if let Some(at) = pressed
            && let Some((way, ..)) = buttons(card)
                .into_iter()
                .find(|(.., rect)| rect.contains(at))
        {
            self.press_in_notice(way, ctx, now);
        }
    }

    /// Puts the notice up, if `hung` is a game or fills its display.
    fn say_it_hangs(&mut self, hung: Hung) {
        use windows::Win32::System::Threading::PROCESS_QUERY_LIMITED_INFORMATION;
        let path = window::program_of(hung.process);
        let game = tasks_tab::game_of(&self.content.all_games, &path);
        if game.is_none() && !hung.full {
            return;
        }
        let title = window::title(hung.window);
        let name = match game {
            Some(game) => game.name.clone(),
            None if title.is_empty() => crate::profiles::program_title(&window::file_name(&path)),
            None => title,
        };
        let process = read::Handle::open(hung.process, PROCESS_QUERY_LIMITED_INFORMATION).ok();
        let born = process.and_then(|process| process.times());
        self.hang.now = Some(Notice {
            hung,
            born: born.map_or(0, |(born, _)| born),
            name,
            busy: None,
            said: None,
            asked: None,
            until: None,
            over: false,
        });
    }

    fn press_in_notice(&mut self, way: Way, ctx: &egui::Context, now: f64) {
        let Some(notice) = &mut self.hang.now else {
            return;
        };
        if notice.busy.is_some() || notice.until.is_some() {
            return;
        }
        match way {
            Way::Wait => {
                self.hang.now = None;
                wait_on();
                // A press gives Tiddy the keyboard, which is the game's.
                if let Some(win) = &self.win {
                    win.give_focus_back();
                }
                return;
            }
            Way::Close => notice.busy = Some("Closing\u{2026}"),
            Way::End => match notice.asked {
                None => {
                    notice.asked = Some(now);
                    return;
                }
                Some(asked) if now - asked < SECOND_PRESS => return,
                Some(_) => notice.busy = Some("Ending\u{2026}"),
            },
        }
        notice.asked = None;
        notice.said = None;
        let (hung, born, name) = (notice.hung, notice.born, notice.name.clone());
        let tell = self.hang.done.0.clone();
        let wake = ctx.clone();
        let rehearsal = self.launch.control.is_some();
        crate::quiet::spawn("tiddy-hang-act", move || {
            let (text, well) = carry_out(hung, born, &name, way == Way::End, rehearsal);
            let _ = tell.send((hung.process, text, well));
            wake.request_repaint();
        });
    }

    /// Draws the notice on the grown pill's `card`.
    pub(super) fn draw_hang(
        &self,
        painter: &egui::Painter,
        theme: &Theme,
        card: Rect,
        alpha: f32,
        pointer: Option<Pos2>,
    ) {
        let Some(notice) = &self.hang.now else {
            return;
        };
        let buttons = match notice.busy.is_none() && notice.until.is_none() {
            true => buttons(card)
                .map(|(way, label, rect)| (label, rect, way == Way::End && notice.asked.is_some()))
                .to_vec(),
            false => Vec::new(),
        };
        let (text, colour) = match (notice.busy, &notice.said) {
            (Some(busy), _) => (busy, theme.ink),
            (None, _) if notice.asked.is_some() => (
                "What is not saved is lost. Press End task again to end it.",
                tasks_tab::AMBER,
            ),
            (None, Some(said)) => (said.as_str(), theme.mid),
            (None, None) => ("Not responding. It may still be loading.", tasks_tab::AMBER),
        };
        let card = Card {
            rect: card,
            title: &notice.name,
            text,
            colour,
            buttons: &buttons,
        };
        card.draw(painter, theme, alpha, pointer);
    }
}

/// What a notice shows on the grown pill.
pub(super) struct Card<'a> {
    pub(super) rect: Rect,
    pub(super) title: &'a str,
    pub(super) text: &'a str,
    pub(super) colour: Color32,
    /// Each with its label, and whether it waits for a second press.
    pub(super) buttons: &'a [(&'static str, Rect, bool)],
}

impl Card<'_> {
    pub(super) fn draw(
        &self,
        painter: &egui::Painter,
        theme: &Theme,
        alpha: f32,
        pointer: Option<Pos2>,
    ) {
        let c = |colour: Color32| colour.gamma_multiply(alpha);
        let (card, text, colour) = (self.rect, self.text, self.colour);
        let left = card.left() + 22.0;
        let right = match self.buttons.first() {
            Some((_, first, _)) => first.left() - 14.0,
            None => card.right() - 22.0,
        };
        let mut job = egui::text::LayoutJob::simple(
            text.to_owned(),
            w::font(12.0, Weight::Regular),
            c(colour),
            right - left,
        );
        job.wrap.max_rows = 2;
        let galley = painter.layout_job(job);
        // The name and the text under it, together in the middle.
        let top = card.center().y - (galley.size().y + 21.0) / 2.0;
        w::text_elided(
            painter,
            Pos2::new(left, top + 9.0),
            right - left,
            self.title,
            w::font(14.0, Weight::Semibold),
            c(theme.ink),
        );
        painter.galley(Pos2::new(left, top + 21.0), galley, c(colour));
        for &(label, rect, sure) in self.buttons {
            let under = pointer.is_some_and(|at| rect.contains(at));
            let (fill, ink) = match (sure, under) {
                (true, _) => (tasks_tab::AMBER, Color32::from_rgb(20, 16, 8)),
                (false, true) => (theme.selected.lerp_to_gamma(theme.ink, 0.16), theme.ink),
                (false, false) => (theme.selected.lerp_to_gamma(theme.ink, 0.05), theme.ink),
            };
            painter.rect_filled(rect, 8.0, c(fill));
            w::text(
                painter,
                rect.center(),
                Align2::CENTER_CENTER,
                label,
                w::font(13.0, Weight::Semibold),
                c(ink),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GAME: Hung = Hung {
        window: 7,
        process: 70,
        full: true,
    };
    const AFTER: Duration = Duration::from_secs(30);

    /// What is told at each of `at` seconds, while the game hangs.
    fn told(vigil: &mut Vigil, start: Instant, at: &[u64]) -> Vec<bool> {
        at.iter()
            .map(|at| {
                let now = start + Duration::from_secs(*at);
                vigil.step(Some(GAME), false, AFTER, now) == Some(News::Hangs(GAME))
            })
            .collect()
    }

    #[test]
    fn it_speaks_up_once_and_only_after_the_whole_time() {
        let (mut vigil, start) = (Vigil::default(), Instant::now());
        let said = told(&mut vigil, start, &[0, 1, 15, 29, 30, 31, 300]);
        assert_eq!(said, [false, false, false, false, true, false, false]);
        assert!(vigil.told());
    }

    #[test]
    fn a_loading_screen_that_ends_in_time_is_never_mentioned() {
        let (mut vigil, start) = (Vigil::default(), Instant::now());
        told(&mut vigil, start, &[0, 29]);
        let now = start + Duration::from_secs(29);
        assert_eq!(vigil.step(None, false, AFTER, now), None);
        assert_eq!(vigil.next_look(), None);
        // The time starts anew with the next one.
        assert_eq!(told(&mut vigil, start, &[31, 59, 61]), [false, false, true]);
    }

    #[test]
    fn the_notice_goes_when_the_game_answers() {
        let (mut vigil, start) = (Vigil::default(), Instant::now());
        told(&mut vigil, start, &[0, 30]);
        assert_eq!(vigil.step(None, false, AFTER, start), Some(News::Over));
        assert_eq!(vigil.step(None, false, AFTER, start), None);
    }

    #[test]
    fn waiting_asks_again_after_twice_as_long_each_time() {
        let (mut vigil, start) = (Vigil::default(), Instant::now());
        told(&mut vigil, start, &[0, 30]);
        let at = |seconds| start + Duration::from_secs(seconds);
        assert_eq!(vigil.step(Some(GAME), true, AFTER, at(40)), None);
        assert!(!vigil.told());
        assert_eq!(told(&mut vigil, start, &[99, 100]), [false, true]);
        vigil.step(Some(GAME), true, AFTER, at(100));
        assert_eq!(told(&mut vigil, start, &[219, 220]), [false, true]);
    }

    #[test]
    fn it_looks_often_only_while_something_hangs() {
        let (mut vigil, start) = (Vigil::default(), Instant::now());
        vigil.step(None, false, AFTER, start);
        assert_eq!(vigil.next_look(), None);
        vigil.step(Some(GAME), false, AFTER, start);
        assert_eq!(vigil.next_look(), Some(LOOK));
    }

    #[test]
    fn the_buttons_are_on_the_notice_and_apart() {
        let card = Rect::from_min_size(Pos2::new(24.0, 8.0), geometry::NOTICE);
        let all = buttons(card);
        assert!(all.iter().all(|(.., rect)| card.contains_rect(*rect)));
        assert!(all.windows(2).all(|two| two[0].2.right() < two[1].2.left()));
        // Room is left for the name.
        assert!(all[0].2.left() - card.left() > 250.0);
    }

    #[test]
    fn the_settings_go_round_and_the_default_is_one_of_them() {
        let default = crate::settings::Settings::default().hang_notice_seconds;
        assert!(CHOICES.iter().any(|(choice, _)| *choice == default));
    }
}
