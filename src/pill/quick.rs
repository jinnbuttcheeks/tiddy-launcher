//! Home's search: games, apps and quick commands for what has been typed,
//! and carrying out the one that is chosen.

use std::sync::mpsc::channel;

use eframe::egui;

use super::panel::{self, Found};
use super::{DesktopAction, PillApp, quit};
use crate::commands::{self, Command, Folder};
use crate::spotifast::Order;
use crate::ui::screens::{PowerEntry, Screen};
use crate::{launch, spotifast, store};

/// How long a command that ends something waits for its second press, in
/// seconds.
const CONFIRM_SECONDS: f64 = 5.0;
/// The least time between the two presses, so that a double click is not
/// taken for both.
const CONFIRM_GAP: f64 = 0.4;
/// The most commands shown below games and apps that also match.
const COMMANDS_AFTER: usize = 3;

/// The file that holds what each search opened last.
pub(super) const PICKS_FILE: &str = "picks.json";

impl PillApp {
    /// Recomputes the search results for the current query.
    pub(super) fn update_results(&mut self) {
        self.command_confirm = None;
        // What is open is looked up once, when "close" has been typed, and
        // forgotten when it no longer is.
        if commands::app_to_close(&self.query).is_none() {
            self.running = None;
        } else if self.running.is_none() {
            self.running = Some(commands::running());
        }
        let pages: Vec<(u64, String)> = if self.settings.peek && !self.query.is_empty() {
            let shown = self.peek.shown();
            shown
                .into_iter()
                .filter_map(|id| Some((id, self.peek.references.find(id)?.1.name.clone())))
                .collect()
        } else {
            Vec::new()
        };
        let mut found =
            commands::matching(
            &self.query,
            &pages,
            self.running.as_deref().unwrap_or_default(),
            self.spotifast().is_some(),
        );

        let games = self.content.all_games.len();
        let place = |index: usize| {
            if index < games { Found::Game(index) } else { Found::App(index - games) }
        };
        let most = panel::MAX_RESULTS;
        let mut items: Vec<Found> =
            self.search_index.find(&self.query, most).into_iter().map(place).collect();
        // What the same letters opened the last time comes before all else.
        let picked = self.picks.get(&self.query).and_then(|id| {
            let game = self.content.all_games.iter().position(|game| game.id == id);
            let app = || self.content.all_apps.iter().position(|app| app.id == id);
            game.map(Found::Game).or_else(|| app().map(Found::App))
        });
        items.retain(|item| Some(*item) != picked);

        found.first.truncate(most);
        let kept_free = found.after.len().min(COMMANDS_AFTER);
        items.truncate(most.saturating_sub(found.first.len() + kept_free + usize::from(picked.is_some())));
        let named = found.first.len();
        self.commands = found.first;
        self.commands.append(&mut found.after);
        self.results = picked
            .into_iter()
            .chain((0..named).map(Found::Command))
            .chain(items)
            .chain((named..self.commands.len()).map(Found::Command))
            .take(most)
            .collect();
        self.result_focus = self.result_focus.min(self.results.len().saturating_sub(1));
    }

    /// Whether the focused command waits for its second press.
    pub(super) fn command_waits(&self, now: f64) -> bool {
        self.command_confirm.is_some_and(|(index, at)| {
            index == self.result_focus && now - at < CONFIRM_SECONDS
        })
    }

    /// Opens a search result, or carries out its command.
    pub(super) fn open_result(&mut self, index: usize, ctx: &egui::Context, now: f64) {
        match self.results.get(index).copied() {
            Some(Found::Game(i)) => {
                if let Some(game) = self.content.all_games.get(i).cloned() {
                    self.learn_pick(&game.id);
                    self.start_game(&game, now);
                }
            }
            Some(Found::App(i)) => {
                if let Some(app) = self.content.all_apps.get(i).cloned() {
                    self.learn_pick(&app.id);
                    self.open_app(&app, now);
                }
            }
            Some(Found::Command(i)) => {
                let Some(row) = self.commands.get(i).cloned() else {
                    return;
                };
                if row.command.asks() {
                    // A key held down is one press, however often it repeats.
                    if self.enter_repeats {
                        return;
                    }
                    let since = self
                        .command_confirm
                        .filter(|(asked, _)| *asked == index)
                        .map(|(_, at)| now - at);
                    match since {
                        Some(since) if since < CONFIRM_GAP => return,
                        Some(since) if since < CONFIRM_SECONDS => self.command_confirm = None,
                        _ => {
                            self.command_confirm = Some((index, now));
                            let ask = format!("{}? Press again to confirm.", row.title);
                            self.toast = Some((ask, now + CONFIRM_SECONDS));
                            return;
                        }
                    }
                }
                self.run_command(row.command, &row.title, ctx, now);
            }
            None => {}
        }
    }

    fn learn_pick(&mut self, id: &str) {
        if self.picks.learn(&self.query, id) {
            let _ = store::save(&self.data_dir, PICKS_FILE, &self.picks);
        }
    }

    fn run_command(&mut self, command: Command, title: &str, ctx: &egui::Context, now: f64) {
        match command {
            Command::Type(text) => {
                text.clone_into(&mut self.query);
                self.result_focus = 0;
                self.update_results();
                if text == "vol " {
                    self.say("Type a number, or up or down", now);
                } else if text == "play " {
                    self.say("Type a song, or artist, album or playlist and a name", now);
                }
            }
            // Nor does it change how loud the owner's PC is.
            Command::Sound(_) if self.launch.control.is_some() => {
                self.say(format!("Test copy: would do {title}"), now);
            }
            Command::Sound(change) => {
                let (tx, rx) = channel();
                let ctx = ctx.clone();
                std::thread::spawn(move || {
                    let _ = tx.send(crate::sound::change(change).map(|level| level.describe()));
                    ctx.request_repaint();
                });
                self.command_news = Some(rx);
            }
            Command::Spotifast(order) => self.ask_spotifast(order, ctx, now),
            Command::Readings => match crate::afterburner::read().map(|stats| stats.line()) {
                Some(line) if !line.is_empty() => self.toast = Some((line, now + 7.0)),
                _ => self.say("No readings: MSI Afterburner is not running", now),
            },
            Command::Tidy => self.run_desktop(DesktopAction::Tidy, now),
            Command::PutBack => self.run_desktop(DesktopAction::PutBack, now),
            Command::Taskbar => self.run_desktop(DesktopAction::HideTaskbar, now),
            Command::Go(Screen::Tasks) if !self.browse.tasks => {
                self.say("Tasks is off. Settings turns it on", now);
            }
            Command::Go(screen) => {
                self.query.clear();
                self.update_results();
                self.go(screen, ctx);
            }
            Command::Page(id) => {
                self.query.clear();
                self.update_results();
                self.go(Screen::Peek, ctx);
                self.peek.show(id);
            }
            Command::Folder(folder) => {
                let opened = folder_path(folder)
                    .ok_or_else(|| "Windows does not say where that folder is".to_owned())
                    .and_then(|path| launch::open_as_user(path.as_os_str()));
                match opened {
                    Ok(()) => self.close(false),
                    Err(error) => self.complain(error, now),
                }
            }
            // A test copy never closes the owner's apps, as it never
            // restarts the PC.
            Command::Close(_) if self.launch.control.is_some() => {
                self.say(format!("Test copy: would do {title}"), now);
            }
            Command::Close(windows) => {
                let name = title.strip_prefix("Close ").unwrap_or(title);
                let text = if commands::close(&windows) {
                    format!("Asked {name} to close")
                } else {
                    format!("{name} is no longer open")
                };
                self.query.clear();
                self.update_results();
                self.say(text, now);
            }
            Command::Power(action) => self.run_power(PowerEntry::Pc(action), now),
            Command::CloseTiddy => quit(),
        }
    }

    /// Spotifast among the apps on this PC, hidden or not.
    pub(super) fn spotifast(&self) -> Option<&crate::model::App> {
        let content = &self.content;
        content.all_apps.iter().chain(&content.hidden_apps).find(|app| spotifast::is_it(app))
    }

    /// Has Spotifast carry out `order`, on another thread since it answers
    /// through a program of its own.
    pub(super) fn ask_spotifast(&mut self, order: Order, ctx: &egui::Context, now: f64) {
        // A test copy leaves the owner's music alone.
        if self.launch.control.is_some() {
            return self.say(format!("Test copy: would ask Spotifast for {order:?}"), now);
        }
        let Some(shortcut) = self.spotifast().map(|app| app.shortcut.clone()) else {
            return self.say("Spotifast is not among the apps on this PC", now);
        };
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(spotifast::ask(&shortcut, &order));
            ctx.request_repaint();
        });
        self.command_news = Some(rx);
    }

    /// Says what a command that ran on a thread of its own came to.
    pub(super) fn take_command_news(&mut self, now: f64) {
        let Some(news) = self.command_news.as_ref().and_then(|news| news.try_recv().ok()) else {
            return;
        };
        self.command_news = None;
        match news {
            Ok(text) => self.say(text, now),
            Err(error) => self.complain(error, now),
        }
    }
}

fn folder_path(folder: Folder) -> Option<std::path::PathBuf> {
    use windows::Win32::UI::Shell::{
        FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music,
        FOLDERID_Pictures, FOLDERID_Videos,
    };
    crate::apps::known_folder(match folder {
        Folder::Downloads => &FOLDERID_Downloads,
        Folder::Documents => &FOLDERID_Documents,
        Folder::Pictures => &FOLDERID_Pictures,
        Folder::Videos => &FOLDERID_Videos,
        Folder::Music => &FOLDERID_Music,
        Folder::Desktop => &FOLDERID_Desktop,
    })
}
