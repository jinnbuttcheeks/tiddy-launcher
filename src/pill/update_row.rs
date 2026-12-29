//! Newer versions in the panel: the notice in its top bar, the rows in
//! Settings, and carrying out what they ask.
//!
//! Tiddy looks for a newer version when the panel opens, at most once a day
//! and not over a game, on a thread that ends with the answer. At rest
//! nothing here runs. An update is installed only when the owner asks.

use std::sync::mpsc::{Receiver, channel};

use eframe::egui::{Align2, Painter, Pos2, Rect, Vec2};

use super::{DesktopAction, DesktopRow, Hit, PillApp, Target, quit};
use crate::store;
use crate::ui::theme::{Theme, size};
use crate::ui::widgets::{self as w, Weight};
use crate::update::{self, Source, State, Version};

/// How long to leave it after GitHub could not be reached, in seconds.
const TRY_AGAIN: f64 = 60.0 * 60.0;
/// How long the question whether to go back stands, in seconds.
const CONFIRM: f64 = 6.0;
const CHIP: f32 = 30.0;

enum News {
    Latest(Result<Version, String>),
    /// The version wanted is in place.
    Ready(Result<(), String>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Work {
    /// Asking for the latest version; `true` if the owner asked for it.
    Looking(bool),
    Installing,
}

/// What the panel knows about newer versions.
pub(super) struct Updates {
    source: Source,
    state: State,
    work: Option<(Work, Receiver<News>)>,
    /// When to look by itself again after a failure, by the panel's clock.
    not_before: f64,
    /// When the owner first asked to go back.
    going_back: Option<f64>,
}

impl Updates {
    pub(super) fn load(data_dir: &std::path::Path, pretend: Option<std::path::PathBuf>) -> Self {
        Self {
            source: pretend.map_or(Source::GitHub, Source::Folder),
            state: store::load(data_dir, update::FILE),
            work: None,
            not_before: 0.0,
            going_back: None,
        }
    }

    fn working_on(&self) -> Option<Work> {
        self.work.as_ref().map(|(work, _)| *work)
    }
}

impl PillApp {
    /// Looks for a newer version if it is time to. Called as the panel
    /// opens.
    pub(super) fn look_for_update_if_due(&mut self) {
        let test_copy = self.launch.control.is_some() && self.updates.source == Source::GitHub;
        if test_copy
            || !self.settings.check_updates
            || self.updates.work.is_some()
            || self.time < self.updates.not_before
            || !self.updates.state.is_due(update::now())
            || super::fullscreen::full_screen_in_front()
            || self.game_running()
        {
            return;
        }
        self.start_looking(false);
    }

    /// Whether a game is drawing, as far as Afterburner can tell, or the
    /// window the panel opened over is a game's.
    fn game_running(&self) -> bool {
        if self.stats.lock().is_ok_and(|line| line.is_some()) {
            return true;
        }
        use crate::peek::{games, window};
        let front = self
            .win
            .as_ref()
            .map_or(0, crate::win::Win::previous_foreground);
        let matches: Vec<_> = self
            .content
            .all_games
            .iter()
            .map(games::GameMatch::of)
            .collect();
        games::game_for(&matches, &window::program_of(window::process_id(front))).is_some()
    }

    fn start_looking(&mut self, asked: bool) {
        let source = self.updates.source.clone();
        self.start_update_work(Work::Looking(asked), move || News::Latest(source.latest()));
    }

    fn start_update_work(&mut self, work: Work, run: impl FnOnce() -> News + Send + 'static) {
        let (tx, rx) = channel();
        let ctx = self.win.as_ref().map(|win| win.context().clone());
        crate::quiet::spawn("tiddy-update", move || {
            let _ = tx.send(run());
            if let Some(ctx) = ctx {
                ctx.request_repaint();
            }
        });
        self.updates.work = Some((work, rx));
    }

    /// What is known, for the test hook.
    pub(super) fn updates_in_words(&self) -> String {
        let shown = |version: Option<Version>| {
            version.map_or("-".to_owned(), |version| version.to_string())
        };
        let (state, running) = (&self.updates.state, Version::running());
        format!(
            "version={running} | newer={} | notice={} | older={} | working={}",
            shown(state.newer(running)),
            shown(state.worth_pointing_out(running)),
            shown(state.older(running).filter(|_| crate::update::has_older())),
            self.updates.work.is_some(),
        )
    }

    /// Takes in what the thread found or did.
    pub(super) fn take_update_news(&mut self, now: f64) {
        let Some((work, news)) = self
            .updates
            .work
            .as_ref()
            .and_then(|(work, news)| Some((*work, news.try_recv().ok()?)))
        else {
            return;
        };
        self.updates.work = None;
        let asked = work == Work::Looking(true);
        match news {
            News::Latest(Ok(latest)) => {
                self.updates.state.latest = Some(latest);
                self.updates.state.checked = update::now();
                let _ = store::save(&self.data_dir, update::FILE, &self.updates.state);
                if asked {
                    let text = match self.updates.state.newer(Version::running()) {
                        Some(latest) => format!("Tiddy {latest} is out"),
                        None => "This is the latest Tiddy".to_owned(),
                    };
                    self.say(text, now);
                }
            }
            News::Latest(Err(error)) => {
                self.updates.not_before = now + TRY_AGAIN;
                if asked {
                    self.complain(error, now);
                }
            }
            News::Ready(Ok(())) => {
                if update::start_new() {
                    quit();
                }
                self.complain(
                    "Tiddy is updated. Close it and start it again.".to_owned(),
                    now,
                );
            }
            News::Ready(Err(error)) => self.complain(error, now),
        }
    }

    /// Downloads and installs the newer version, as the owner asked.
    pub(super) fn install_update(&mut self, now: f64) {
        let Some(version) = self.updates.state.newer(Version::running()) else {
            return;
        };
        if self.updates.working_on() == Some(Work::Installing) {
            return;
        }
        if self.launch.control.is_some() && self.updates.source == Source::GitHub {
            return self.say("A test copy does not update itself", now);
        }
        let (source, data_dir) = (self.updates.source.clone(), self.data_dir.clone());
        self.start_update_work(Work::Installing, move || {
            News::Ready(update::install(&source, version, &data_dir))
        });
        self.say(
            format!("Downloading Tiddy {version}. It restarts by itself."),
            now,
        );
    }

    /// The notice in the top bar, ending at `right`, while there is a newer
    /// version that has not been gone back from.
    pub(super) fn draw_update_notice(
        &mut self,
        painter: &Painter,
        theme: &Theme,
        panel: Rect,
        right: f32,
        alpha: f32,
    ) {
        let Some(version) = self.updates.state.worth_pointing_out(Version::running()) else {
            return;
        };
        let installing = self.updates.working_on() == Some(Work::Installing);
        let words = if installing {
            "Updating".to_owned()
        } else {
            format!("Update to {version}")
        };
        let font = w::font(13.0, Weight::Semibold);
        let width = painter
            .layout_no_wrap(words.clone(), font.clone(), theme.ink)
            .size()
            .x
            + 26.0;
        let y = panel.top() + size::HEADER / 2.0;
        let rect = Rect::from_min_size(
            Pos2::new(right - width, y - CHIP / 2.0),
            Vec2::new(width, CHIP),
        );
        let under = !installing && self.last_pointer.is_some_and(|pos| rect.contains(pos));
        let ground = theme
            .ink
            .gamma_multiply(if under { 0.22 } else { 0.12 } * alpha);
        painter.rect_filled(rect, CHIP / 2.0, ground);
        w::text(
            painter,
            rect.center(),
            Align2::CENTER_CENTER,
            &words,
            font,
            theme.ink.gamma_multiply(alpha),
        );
        self.hits.push(Hit {
            rect,
            target: Target::Update,
        });
    }

    /// The row at the top of Settings while there is a newer version.
    pub(super) fn newer_version_row(&self) -> Option<(DesktopAction, DesktopRow)> {
        let version = self.updates.state.newer(Version::running())?;
        let value = if self.updates.working_on() == Some(Work::Installing) {
            "Updating"
        } else {
            "Install"
        };
        Some((
            DesktopAction::Update,
            DesktopRow {
                title: format!("Update to Tiddy {version}").into(),
                on: None,
                value: Some(value.into()),
                disabled: false,
            },
        ))
    }

    /// The switch, the button to look now, and the way back after an
    /// update.
    pub(super) fn update_rows(&self) -> Vec<(DesktopAction, DesktopRow)> {
        let button = |title: std::borrow::Cow<'static, str>,
                      value: std::borrow::Cow<'static, str>| DesktopRow {
            title,
            on: None,
            value: Some(value),
            disabled: false,
        };
        let state = &self.updates.state;
        let looked = match self.updates.working_on() {
            Some(Work::Looking(_)) => "Looking".into(),
            _ if state.checked == 0 => "Not yet".into(),
            _ => super::shell::ago(update::now(), state.checked).into(),
        };
        let mut rows = vec![
            (
                DesktopAction::CheckUpdates,
                DesktopRow {
                    title: "Look for updates".into(),
                    on: Some(self.settings.check_updates),
                    value: None,
                    disabled: false,
                },
            ),
            (
                DesktopAction::CheckNow,
                button("   Look now".into(), looked),
            ),
        ];
        if let Some(older) = state
            .older(Version::running())
            .filter(|_| crate::update::has_older())
        {
            rows.push((
                DesktopAction::GoBack,
                button(
                    format!("   Go back to Tiddy {older}").into(),
                    "Restart".into(),
                ),
            ));
        }
        rows
    }

    /// Carries out one of those rows.
    pub(super) fn change_updates(&mut self, action: DesktopAction, now: f64) {
        match action {
            DesktopAction::Update => self.install_update(now),
            DesktopAction::CheckUpdates => {
                self.settings.check_updates = !self.settings.check_updates;
                self.save_settings();
            }
            DesktopAction::CheckNow if self.updates.work.is_none() => self.start_looking(true),
            DesktopAction::GoBack if self.updates.working_on() != Some(Work::Installing) => {
                if self
                    .updates
                    .going_back
                    .take()
                    .is_none_or(|asked| now - asked > CONFIRM)
                {
                    self.updates.going_back = Some(now);
                    return self.say("Press again: Tiddy restarts as the version before.", now);
                }
                match update::go_back(&self.data_dir) {
                    Ok(()) if update::start_new() => quit(),
                    Ok(()) => self.complain("Close Tiddy and start it again.".to_owned(), now),
                    Err(error) => self.complain(error, now),
                }
            }
            _ => {}
        }
    }
}
