//! Asking for a file with Windows' own window: a program to add, or a
//! picture for a cover.
//!
//! The panel is on top of everything, so that window would open beneath it,
//! and the panel's thread would stand still for as long as it is open. So the
//! panel closes first, the window is opened by a thread of its own, and the
//! panel comes back to where it was once something has been chosen.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use eframe::egui;

use super::PillApp;
use crate::library;
use crate::model::Game;
use crate::ui::screens::Screen;

/// What the file is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Purpose {
    Game,
    App,
    /// The cover of the game with this id and name.
    Cover {
        id: String,
        name: String,
    },
}

impl Purpose {
    fn title(&self) -> String {
        match self {
            Self::Game => "Choose the game's program".to_owned(),
            Self::App => "Choose the app's program or shortcut".to_owned(),
            Self::Cover { name, .. } => format!("Choose a cover picture for {name}"),
        }
    }

    fn filter(&self) -> (&'static str, &'static [&'static str]) {
        match self {
            Self::Game => ("Programs", &["exe"]),
            Self::App => ("Programs and shortcuts", &["exe", "lnk"]),
            Self::Cover { .. } => ("Pictures", &["jpg", "jpeg", "png"]),
        }
    }
}

/// The window that is open, and the screen to come back to.
pub(super) struct Picking {
    purpose: Purpose,
    back_to: Screen,
    chosen: Receiver<Option<PathBuf>>,
}

impl PillApp {
    /// Opens the window for a file. Only one is open at a time.
    pub(super) fn pick(&mut self, purpose: Purpose, ctx: &egui::Context) {
        if self.picking.is_some() {
            return self.say("The window for choosing a file is open already", self.time);
        }
        let (tell, chosen) = channel();
        let (title, (kind, endings)) = (purpose.title(), purpose.filter());
        self.picking = Some(Picking {
            purpose,
            back_to: self.browse.screen,
            chosen,
        });
        // Without handing the keyboard back: Windows puts a new window in
        // front only for the program that has it.
        self.close(false);
        // A test copy opens no window, which nobody would close.
        if self.launch.control.is_some() {
            self.control_choice = Some(tell);
            return;
        }
        let wake = ctx.clone();
        crate::quiet::spawn("tiddy-choose", move || {
            let picked = rfd::FileDialog::new()
                .set_title(title)
                .add_filter(kind, endings)
                .pick_file();
            let _ = tell.send(picked);
            wake.request_repaint();
        });
    }

    /// Takes in what was chosen, and opens the panel where it was.
    pub(super) fn finish_picking(&mut self, ctx: &egui::Context, now: f64) {
        let Some(picking) = &self.picking else {
            return;
        };
        let chosen = match picking.chosen.try_recv() {
            Err(TryRecvError::Empty) => return,
            Ok(chosen) => chosen,
            Err(TryRecvError::Disconnected) => None,
        };
        let Some((picking, path)) = self.picking.take().zip(chosen) else {
            return;
        };
        // A test copy never takes the keyboard.
        self.open_with(ctx, self.launch.control.is_none());
        self.go(picking.back_to, ctx);
        match picking.purpose {
            Purpose::Game => {
                let name = path
                    .file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "Game".to_owned());
                let added = library::add_manual(
                    &self.data_dir,
                    library::NewGame {
                        name,
                        exe: path,
                        args: Vec::new(),
                        cover: None,
                        process_name: None,
                    },
                );
                self.say(format!("Added {}", added.name), now);
                self.added = Some((Screen::Library, added.name));
            }
            Purpose::App => {
                let name = crate::apps::add(&self.data_dir, &path);
                self.say(format!("Added {name}"), now);
                self.added = Some((Screen::Apps, name));
            }
            Purpose::Cover { id, name } => {
                if let Err(error) = crate::artwork::set_own(&self.data_dir, &id, &path) {
                    return self.complain(error, now);
                }
                self.say(format!("Cover set for {name}"), now);
            }
        }
        self.start_loading(ctx);
    }

    /// Puts the focus on what was just added, once the library has been read
    /// with it in.
    pub(super) fn focus_added(&mut self) {
        let Some((screen, name)) = &self.added else {
            return;
        };
        let (list, at) = if *screen == Screen::Library {
            let named = |game: &Game| game.name.eq_ignore_ascii_case(name);
            let at = self.shown_games.iter().position(named);
            (&mut self.browse.library, at)
        } else {
            let named = |app: &crate::model::App| app.name.eq_ignore_ascii_case(name);
            (
                &mut self.browse.apps,
                self.content.all_apps.iter().position(named),
            )
        };
        if let Some(at) = at {
            list.focus = at;
            list.free = false;
        }
        // A read that began before it was added is followed by another.
        if at.is_some() || !self.reload {
            self.added = None;
        }
    }

    pub(super) fn choose_cover(&mut self, game: &Game, ctx: &egui::Context, now: f64) {
        if game.id.starts_with("steam:") {
            return self.say("Steam games keep Steam's own cover", now);
        }
        let (id, name) = (game.id.clone(), game.name.clone());
        self.pick(Purpose::Cover { id, name }, ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_purpose_asks_for_files_it_can_use() {
        assert_eq!(Purpose::Game.filter().1, ["exe"]);
        assert!(Purpose::App.filter().1.contains(&"lnk"));
        let cover = Purpose::Cover {
            id: "manual:1".to_owned(),
            name: "Chess".to_owned(),
        };
        assert_eq!(cover.title(), "Choose a cover picture for Chess");
        assert!(!cover.filter().1.contains(&"exe"));
    }
}
