//! The menu a right click opens on a game or an app: everything that can
//! be done with it, by name.

use std::path::{Path, PathBuf};

use eframe::egui::{self, Painter, Pos2, Rect, Stroke, Vec2};

use super::{PillApp, Zone};
use super::hit::{Hit, Target};
use super::panel;
use super::{FocusedProgram, ItemRef};
use crate::content::FILES_ID;
use crate::model::{App, Game, LaunchSpec};
use crate::pad::Nav;
use crate::ui::screens::{self, LibraryItem, Screen};
use crate::ui::theme::{Theme, size};
use crate::{launch, library, trimmer, usage};

/// The height of a row, and of the line set between two groups of rows.
const ROW: f32 = 34.0;
const LINE: f32 = 11.0;
/// How close to the panel's edges the menu may come.
const EDGE: f32 = 10.0;

/// Something the menu offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Choice {
    Open,
    /// Pin to Home, or take off it.
    Pin,
    /// Pick the pin up, to put it elsewhere on Home.
    Arrange,
    Setup,
    AdminOnce,
    AdminAlways,
    NextCover,
    OwnCover,
    /// From Apps to the Library, or back.
    Move,
    Location,
    /// Leave it out of Tiddy, or show it again.
    Hide,
}

/// What the menu is about. There is one at a time, so its size is no matter.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Eq)]
enum Subject {
    Game(Game),
    App(App),
}

/// What decides the rows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Facts {
    game: bool,
    /// The Files tile, which only opens.
    files: bool,
    /// It was left out of Tiddy and is shown dimmed.
    hidden: bool,
    pinned: bool,
    /// It is a pin on Home that has a place of its own.
    movable: bool,
    /// It is a game whose setup and notes can be opened from here.
    setup: bool,
    /// It can be started with administrator rights.
    admin: bool,
    /// Whether it always is; `None` if that cannot be changed now.
    always_admin: Option<bool>,
    /// Its cover is Tiddy's to change.
    cover: bool,
    /// It can go from Apps to the Library or back.
    moves: bool,
    location: bool,
}

/// The open menu.
pub(super) struct ItemMenu {
    subject: Subject,
    hidden: bool,
    location: Option<PathBuf>,
    rows: Vec<(Choice, &'static str)>,
    focus: usize,
    /// The row that waits for its second press.
    asked: Option<usize>,
    /// Where it was opened.
    at: Pos2,
}

impl ItemMenu {
    /// Whether a row waits for its second press.
    pub(super) fn asks(&self) -> bool {
        self.asked.is_some()
    }

    fn id(&self) -> &str {
        match &self.subject {
            Subject::Game(game) => &game.id,
            Subject::App(app) => &app.id,
        }
    }
}

/// The rows of the menu, in order.
fn rows(facts: Facts) -> Vec<(Choice, &'static str)> {
    let mut rows = Vec::new();
    if facts.files {
        return vec![(Choice::Open, "Open")];
    }
    if facts.hidden {
        rows.push((Choice::Hide, "Show again"));
    } else {
        rows.push((Choice::Open, if facts.game { "Play" } else { "Open" }));
        // A game played lately stays on Home without its pin.
        let pin = match (facts.pinned, facts.game) {
            (false, _) => "Pin to Home",
            (true, true) => "Unpin from Home",
            (true, false) => "Remove from Home",
        };
        rows.push((Choice::Pin, pin));
        if facts.movable {
            rows.push((Choice::Arrange, "Move on Home"));
        }
        if facts.setup {
            rows.push((Choice::Setup, "Setup and notes"));
        }
        if facts.admin {
            rows.push((Choice::AdminOnce, "Run as administrator"));
        }
        match facts.always_admin {
            Some(true) => rows.push((Choice::AdminAlways, "Stop always running as administrator")),
            Some(false) => rows.push((Choice::AdminAlways, "Always run as administrator")),
            None => {}
        }
    }
    if facts.cover {
        rows.push((Choice::NextCover, "Try another cover"));
        rows.push((Choice::OwnCover, "Use my own picture"));
    }
    if facts.moves {
        rows.push((
            Choice::Move,
            if facts.game { "Move to Apps" } else { "Move to Library" },
        ));
    }
    if facts.location {
        rows.push((Choice::Location, "Open file location"));
    }
    if !facts.hidden {
        rows.push((Choice::Hide, "Remove from Tiddy"));
    }
    rows
}

/// Whether a line sets the row apart from the ones before it.
fn apart(choice: Choice, index: usize) -> bool {
    choice == Choice::Hide && index > 0
}

/// Where the menu and its rows go when opened at `at` in `panel`: beside
/// the pointer, and moved in as far as it must to be whole and to leave the
/// footer, where messages appear, in view.
fn place(at: Pos2, panel: Rect, rows: &[(Choice, &'static str)]) -> (Rect, Vec<Rect>) {
    let lines = rows
        .iter()
        .enumerate()
        .filter(|(index, (choice, _))| apart(*choice, *index))
        .count();
    let extent = Vec2::new(
        size::MENU_WIDTH,
        size::MENU_PAD * 2.0 + ROW * rows.len() as f32 + LINE * lines as f32,
    );
    let mut room = panel.shrink(EDGE);
    room.max.y = panel.bottom() - size::FOOTER - 4.0;
    let min = Pos2::new(
        (at.x + 2.0).min(room.right() - extent.x).max(room.left()),
        (at.y + 2.0).min(room.bottom() - extent.y).max(room.top()),
    );
    let menu = Rect::from_min_size(min, extent);
    let mut y = menu.top() + size::MENU_PAD;
    let placed = rows.iter().enumerate().map(|(index, (choice, _))| {
        if apart(*choice, index) {
            y += LINE;
        }
        let row = Rect::from_min_size(
            Pos2::new(menu.left() + size::MENU_PAD, y),
            Vec2::new(menu.width() - size::MENU_PAD * 2.0, ROW),
        );
        y += ROW;
        row
    });
    (menu, placed.collect())
}

/// The file or folder an item is kept in, if there is one on this PC.
/// `exe` is its program, if that is known.
fn location(subject: &Subject, exe: Option<&Path>) -> Option<PathBuf> {
    let folder_of = |file: &Path| {
        (file.is_absolute() && file.is_file())
            .then(|| file.parent().map(Path::to_path_buf))
            .flatten()
    };
    let known = exe.and_then(folder_of);
    match subject {
        Subject::App(app) => known.or_else(|| folder_of(&app.shortcut)),
        Subject::Game(game) => {
            let installed = game.install_dir.clone().filter(|dir| dir.is_dir());
            installed.or(known).or_else(|| match &game.launch {
                LaunchSpec::SteamShortcut { exe, .. } => folder_of(exe),
                LaunchSpec::Exe { path, .. } => folder_of(path),
                LaunchSpec::Open { target } => folder_of(target),
                LaunchSpec::SteamApp { .. } => None,
            })
        }
    }
}

impl PillApp {
    /// The focused item, hidden ones included, and whether it is hidden.
    fn menu_subject(&self) -> Option<(Subject, bool)> {
        if self.setup.is_some() {
            return None;
        }
        if let Some((_, item)) = self.focused_item() {
            return Some(match item {
                ItemRef::Game(game) => (Subject::Game(game.clone()), false),
                ItemRef::App(app) => (Subject::App(app.clone()), false),
            });
        }
        match self.browse.screen {
            Screen::Library => match screens::library_item(
                &self.shown_games,
                &self.shown_hidden,
                self.browse.library.focus,
            )? {
                LibraryItem::Hidden(game) => Some((Subject::Game(game.clone()), true)),
                _ => None,
            },
            Screen::Apps => {
                let at = self.browse.apps.focus.checked_sub(self.content.all_apps.len())?;
                let app = self.content.hidden_apps.get(at)?;
                Some((Subject::App(app.clone()), true))
            }
            _ => None,
        }
    }

    /// Opens the focused item's menu at `at`.
    pub(super) fn open_item_menu(&mut self, at: Pos2) {
        self.close_item_menu();
        let Some((subject, hidden)) = self.menu_subject() else {
            return;
        };
        let plan = match self.focused_program() {
            Some(FocusedProgram { plan: Ok(program), .. }) => Some(program),
            _ => None,
        };
        let on_home_pins = self.browse.screen == Screen::Home
            && self.query.is_empty()
            && self.home.zone == Zone::Apps;
        let location = location(&subject, plan.as_ref().map(|program| program.exe.as_path()));
        let facts = Facts {
            game: matches!(subject, Subject::Game(_)),
            files: matches!(&subject, Subject::App(app) if app.id == FILES_ID),
            hidden,
            pinned: match &subject {
                Subject::Game(game) => self.content.game_pins.contains(&game.id),
                Subject::App(app) => app.pinned,
            },
            movable: on_home_pins && self.home.app < self.movable_pins(),
            setup: self.setup_offered(),
            admin: plan.is_some(),
            // Only Tiddy running as administrator can change the list.
            always_admin: plan
                .as_ref()
                .filter(|_| trimmer::windows::is_elevated())
                .map(|program| launch::is_always_admin(&program.exe)),
            cover: matches!(&subject, Subject::Game(game) if !game.id.starts_with("steam:")),
            moves: match &subject {
                Subject::Game(game) => game.id.starts_with("app:"),
                Subject::App(_) => true,
            },
            location: location.is_some(),
        };
        self.moving_pin = false;
        self.item_menu = Some(ItemMenu {
            subject,
            hidden,
            location,
            rows: rows(facts),
            focus: 0,
            asked: None,
            at,
        });
    }

    /// Closes the menu, and lets a waiting first press go.
    pub(super) fn close_item_menu(&mut self) {
        if self.item_menu.take().is_some_and(|menu| menu.asked.is_some()) {
            self.admin_confirm.cancel();
            self.drop_admin_prompt();
        }
    }

    /// Whether a menu, of an item or the Power button, has the input.
    pub(super) fn menu_open(&self) -> bool {
        self.browse.power_open() || self.item_menu.is_some()
    }

    fn focus_menu_row(&mut self, index: usize) {
        let Some(menu) = &mut self.item_menu else {
            return;
        };
        if index == menu.focus || index >= menu.rows.len() {
            return;
        }
        menu.focus = index;
        if menu.asked.take().is_some() {
            self.admin_confirm.cancel();
            self.drop_admin_prompt();
        }
    }

    /// A step or a press while the menu is open.
    pub(super) fn act_in_item_menu(&mut self, nav: Nav, ctx: &egui::Context, now: f64) {
        let Some(menu) = &self.item_menu else {
            return;
        };
        match nav {
            Nav::Up => self.focus_menu_row(menu.focus.wrapping_sub(1)),
            Nav::Down => self.focus_menu_row(menu.focus + 1),
            Nav::Accept if !self.enter_repeats => {
                if let Some((choice, _)) = menu.rows.get(menu.focus).copied() {
                    self.choose(choice, ctx, now);
                }
            }
            Nav::Back | Nav::Menu | Nav::Next | Nav::Prev => self.close_item_menu(),
            _ => {}
        }
    }

    /// What the pointer does while the menu is open: it has the pointer to
    /// itself. True if a right click outside it is to open another one.
    pub(super) fn item_menu_pointer(
        &mut self,
        ctx: &egui::Context,
        target: Option<Target>,
        moved: bool,
        clicked: bool,
        other_click: bool,
        now: f64,
    ) -> bool {
        match target {
            Some(Target::MenuItem(index)) => {
                if moved || clicked {
                    self.focus_menu_row(index);
                }
                if clicked {
                    self.enter_repeats = false;
                    self.act_in_item_menu(Nav::Accept, ctx, now);
                }
                false
            }
            Some(Target::PowerMenu) => false,
            _ => {
                if clicked || other_click {
                    self.close_item_menu();
                }
                other_click
            }
        }
    }

    fn choose(&mut self, choice: Choice, ctx: &egui::Context, now: f64) {
        if matches!(choice, Choice::AdminOnce | Choice::AdminAlways) {
            return self.choose_admin(choice, now);
        }
        let same = self.menu_is_on_focus();
        let Some(menu) = self.item_menu.take() else {
            return;
        };
        if matches!(choice, Choice::Arrange | Choice::Setup) && !same {
            return;
        }
        let changes = matches!(choice, Choice::Pin | Choice::Move | Choice::Hide);
        match (choice, &menu.subject) {
            (Choice::Open, Subject::Game(game)) => self.start_game(game, now),
            (Choice::Open, Subject::App(app)) => self.open_app(app, now),
            (Choice::Pin, Subject::Game(game)) => self.set_game_pin(game, now),
            (Choice::Pin, Subject::App(app)) => {
                usage::set_pin(&self.data_dir, &app.id, !app.pinned);
                self.say(
                    if app.pinned {
                        format!("Removed {} from Home", app.name)
                    } else {
                        format!("Pinned {} to Home", app.name)
                    },
                    now,
                );
            }
            (Choice::Arrange, _) => self.toggle_moving_pin(now),
            (Choice::Setup, _) => self.open_setup(ctx, now),
            (Choice::NextCover, Subject::Game(game)) => self.change_cover(game, ctx, now),
            (Choice::OwnCover, Subject::Game(game)) => {
                // The file window takes the keyboard, not the panel's place.
                self.opened_by_hover = false;
                self.choose_cover(game, ctx, now);
            }
            (Choice::Move, Subject::Game(game)) => self.move_to_apps(game, now),
            (Choice::Move, Subject::App(app)) => self.move_to_library(app, now),
            (Choice::Location, _) => self.open_location(menu.location.as_deref(), now),
            (Choice::Hide, Subject::Game(game)) => {
                library::set_hidden(&self.data_dir, &game.id, !menu.hidden);
                self.say(hidden_line(&game.name, !menu.hidden, "Library"), now);
            }
            (Choice::Hide, Subject::App(app)) => {
                crate::apps::set_hidden(&self.data_dir, &app.id, !menu.hidden);
                if app.pinned {
                    usage::set_pin(&self.data_dir, &app.id, false);
                }
                self.say(hidden_line(&app.name, !menu.hidden, "Apps"), now);
            }
            _ => {}
        }
        if changes {
            self.start_loading(ctx);
        }
    }

    /// Whether what has the focus is still the item the menu was opened on:
    /// some choices act on the focus, and the lists can be read anew.
    fn menu_is_on_focus(&self) -> bool {
        let Some(menu) = &self.item_menu else {
            return false;
        };
        self.menu_subject().is_some_and(|(subject, _)| match &subject {
            Subject::Game(game) => game.id == menu.id(),
            Subject::App(app) => app.id == menu.id(),
        })
    }

    /// The two choices that ask for a second press, which the menu stays
    /// open for.
    fn choose_admin(&mut self, choice: Choice, now: f64) {
        if !self.menu_is_on_focus() {
            return self.close_item_menu();
        }
        if choice == Choice::AdminOnce {
            self.admin_once(now);
        } else {
            self.admin_always(now);
        }
        let waits = self.admin_confirm.is_armed();
        if let Some(menu) = &mut self.item_menu {
            if waits {
                menu.asked = Some(menu.focus);
            } else {
                self.item_menu = None;
            }
        }
    }

    /// Opens the folder, with the owner's ordinary rights.
    fn open_location(&mut self, folder: Option<&Path>, now: f64) {
        let Some(folder) = folder else {
            return;
        };
        if self.launch.control.is_some() {
            return self.say("A test copy does not open folders", now);
        }
        match launch::open_as_user(folder.as_os_str()) {
            Ok(()) => self.close(false),
            Err(error) => self.complain(error, now),
        }
    }

    /// Once a frame: a second press that did not come in time is no longer
    /// waited for.
    pub(super) fn follow_item_menu(&mut self) {
        if !self.admin_confirm.is_armed()
            && let Some(menu) = &mut self.item_menu
        {
            menu.asked = None;
        }
    }

    /// The row that has the focus, for the test hook's report.
    pub(super) fn item_menu_focused(&self) -> Option<String> {
        let menu = self.item_menu.as_ref()?;
        let (_, title) = menu.rows.get(menu.focus)?;
        let asked = if menu.asked.is_some() { " (confirming)" } else { "" };
        Some(format!("Menu: {title}{asked}"))
    }

    pub(super) fn draw_item_menu(
        &mut self,
        painter: &Painter,
        theme: &Theme,
        accent: egui::Color32,
        card: Rect,
        alpha: f32,
    ) {
        let Some(menu) = &self.item_menu else {
            return;
        };
        let (sheet, places) = place(menu.at, card, &menu.rows);
        panel::popup(painter, sheet, theme, alpha);
        self.hits.push(Hit { rect: sheet, target: Target::PowerMenu });
        for (index, ((choice, title), row)) in menu.rows.iter().zip(places).enumerate() {
            if apart(*choice, index) {
                let y = row.top() - LINE / 2.0;
                painter.hline(
                    row.x_range().shrink(8.0),
                    y,
                    Stroke::new(1.0, theme.line.gamma_multiply(alpha)),
                );
            }
            let asked = menu.asked == Some(index);
            panel::popup_row(
                painter,
                row,
                if asked { "Press again to confirm" } else { title },
                index == menu.focus,
                asked,
                theme,
                accent,
                alpha,
            );
            self.hits.push(Hit { rect: row, target: Target::MenuItem(index) });
        }
    }
}

fn hidden_line(name: &str, hidden: bool, list: &str) -> String {
    if hidden {
        format!("Removed {name}. It is at the end of {list} if you want it back.")
    } else {
        format!("Showing {name} again")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn titles(facts: Facts) -> Vec<&'static str> {
        rows(facts).into_iter().map(|(_, title)| title).collect()
    }

    const ALL: Facts = Facts {
        game: true,
        files: false,
        hidden: false,
        pinned: true,
        movable: true,
        setup: true,
        admin: true,
        always_admin: Some(false),
        cover: true,
        moves: true,
        location: true,
    };

    #[test]
    fn the_first_row_opens_and_the_last_removes() {
        let game = titles(ALL);
        assert_eq!((game[0], game[1]), ("Play", "Unpin from Home"));
        assert_eq!(game.last(), Some(&"Remove from Tiddy"));
        let app = titles(Facts { game: false, setup: false, pinned: false, cover: false, ..ALL });
        assert_eq!((app[0], app[1]), ("Open", "Pin to Home"));
        assert!(!app.contains(&"Setup and notes") && app.contains(&"Move to Library"));
    }

    #[test]
    fn what_cannot_be_done_is_not_offered() {
        let least = titles(Facts::default());
        assert_eq!(least, ["Open", "Pin to Home", "Remove from Tiddy"]);
        assert_eq!(titles(Facts { files: true, ..ALL }), ["Open"]);
        let hidden = titles(Facts { hidden: true, ..ALL });
        assert_eq!(hidden[0], "Show again");
        assert!(!hidden.contains(&"Play") && !hidden.contains(&"Remove from Tiddy"));
    }

    #[test]
    fn the_longest_menu_is_whole_wherever_it_is_opened() {
        let panel = Rect::from_min_size(Pos2::new(24.0, 8.0), super::super::geometry::PANEL);
        let rows = rows(ALL);
        for at in [
            panel.min,
            panel.center(),
            panel.max,
            panel.right_top(),
            panel.left_bottom(),
        ] {
            let (menu, places) = place(at, panel, &rows);
            assert!(panel.contains_rect(menu), "{at:?}: {menu:?}");
            assert_eq!(places.len(), rows.len());
            assert!(places.iter().all(|row| menu.contains_rect(*row)));
            assert!(places.windows(2).all(|two| two[0].bottom() <= two[1].top() + 0.01));
        }
    }
}
