//! The open apps on Home: a row of their icons that switches to one,
//! closes it, or opens the same menu the Tasks tab has.
//!
//! It is the Tasks tab's own list, looked at in a lighter way, so what is
//! closed or ended here goes through the same checks. Nothing looks for
//! open apps unless Home is on screen and the owner wants the row.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use eframe::egui::{self, Align2, Color32, Painter, Pos2, Rect, Stroke, StrokeKind, Vec2};

use super::hit::{Hit, Target};
use super::panel::{DesktopRow, Frame, Zone};
use super::shell::{self, HomeView};
use super::tasks_tab::AMBER;
use super::{DesktopAction, PillApp};
use crate::images::Images;
use crate::pad::Nav;
use crate::settings::{OpenApps, Settings};
use crate::tasks::prepare::{Entry, identity};
use crate::tasks::reopen::{self, Known, Seen};
use crate::tasks::{self, Key, View, Why};
use crate::ui::screens::Screen;
use crate::ui::theme::{radius, size, type_size};
use crate::ui::widgets::{self as w, Weight};
use crate::usage;

/// The most places in the row. With more apps open, the last one says how
/// many more there are.
const PLACES: usize = 10;
/// How tall the row's tiles are.
const TILE: f32 = 40.0;
/// The most windows the pane names.
const TITLES: usize = 4;

/// An app in the row.
#[derive(Debug, Clone, PartialEq)]
pub struct OpenApp {
    key: Key,
    pub name: String,
    /// The program whose icon it has.
    icon: PathBuf,
    game: bool,
    hung: bool,
    /// Its windows, the one last used first: its handle and its title.
    windows: Vec<(isize, String)>,
    memory: Option<u64>,
    age: String,
}

/// What the row shows, and what orders it.
#[derive(Debug, Default)]
pub(super) struct OpenRow {
    pub(super) apps: Vec<OpenApp>,
    /// How many more are open than there is room for.
    pub(super) more: usize,
    /// It has been looked at least once since Home came on screen.
    ready: bool,
    /// How often each app was opened from Tiddy.
    launches: HashMap<String, u32>,
    /// The close button last pressed: whose, where and when.
    pressed: Option<(Key, Pos2, f64)>,
}

/// How long after an app was closed the pointer, if it has not moved, is
/// still taken to be on that app's button, in seconds.
const SAME_PRESS: f64 = 0.6;
/// How far the pointer moves in that time without being moved, in points.
const STILL: f32 = 6.0;

/// Whether a press at `at` on the close button of `key` was meant for the app
/// that was there a moment ago, whose place it has taken.
fn is_stray(pressed: Option<(Key, Pos2, f64)>, key: Key, at: Pos2, now: f64) -> bool {
    pressed.is_some_and(|(before, place, when)| {
        before != key && now - when < SAME_PRESS && place.distance(at) < STILL
    })
}

impl OpenRow {
    /// How many places can have the focus.
    pub(super) fn len(&self) -> usize {
        self.apps.len() + usize::from(self.more > 0)
    }

    /// What Home draws of it, if the owner wants the row.
    pub(super) fn view<'a>(
        &'a self,
        settings: &Settings,
        busy: &'a HashMap<Key, &'static str>,
        pad: bool,
    ) -> Option<OpenView<'a>> {
        wanted(settings).then_some(OpenView {
            apps: &self.apps,
            more: self.more,
            ready: self.ready,
            busy,
            closes: settings.open_apps == OpenApps::WithClose && !pad,
        })
    }

    /// Lets go of what was seen.
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }
}

fn wanted(settings: &Settings) -> bool {
    settings.tasks && settings.open_apps != OpenApps::Off
}

/// What Home needs to draw the row.
pub struct OpenView<'a> {
    apps: &'a [OpenApp],
    more: usize,
    ready: bool,
    busy: &'a HashMap<Key, &'static str>,
    /// The app under the pointer has a close button.
    closes: bool,
}

/// The apps with a window, in the order the row has them: games, then
/// those opened from Tiddy most often, then the one that has been open the
/// longest. Tiddy itself and what the owner left out are not among them.
fn arrange(
    view: &View,
    games: &HashSet<Key>,
    left_out: &[Entry],
    launches: impl Fn(&str) -> u32,
) -> Vec<OpenApp> {
    let mut apps: Vec<_> = view
        .apps
        .iter()
        .filter(|app| app.main().facts.never != Some(Why::Tiddy) && !app.windows.is_empty())
        .filter(|app| {
            let program = identity(&app.main().facts.path);
            program.is_empty() || !left_out.iter().any(|one| one.program == program)
        })
        .map(|app| {
            let main = app.main();
            let game = games.contains(&main.key);
            let order = (
                !game,
                std::cmp::Reverse(launches(&main.facts.path)),
                main.key.born,
                main.key.id,
            );
            let windows = app.windows.iter();
            let open = OpenApp {
                key: main.key,
                name: app.name().to_owned(),
                icon: PathBuf::from(&main.facts.path),
                game,
                hung: app.hung(),
                windows: windows.map(|one| (one.handle, one.title.clone())).collect(),
                memory: app.load().memory,
                age: tasks::age(main.key.born, view.at),
            };
            (order, open)
        })
        .collect();
    apps.sort_by_key(|(order, _)| *order);
    apps.into_iter().map(|(_, app)| app).collect()
}

/// Keeps as many as there is room for, and says how many are left.
fn fit(mut apps: Vec<OpenApp>) -> (Vec<OpenApp>, usize) {
    if apps.len() <= PLACES {
        return (apps, 0);
    }
    let more = apps.len() - (PLACES - 1);
    apps.truncate(PLACES - 1);
    (apps, more)
}

/// How often the program at `path` was opened from Tiddy.
fn launches_of(known: &Known, launches: &HashMap<String, u32>, path: &str) -> u32 {
    let seen = Seen {
        path: path.to_owned(),
        package: None,
    };
    reopen::way_to_start(known, &seen)
        .and_then(|app| launches.get(&app.id))
        .copied()
        .unwrap_or(0)
}

impl PillApp {
    /// Whether the row is to be on Home.
    pub(super) fn has_open_row(&self) -> bool {
        wanted(&self.settings)
    }

    /// Whether the focus is in the row, and nothing is being searched.
    pub(super) fn in_open_row(&self) -> bool {
        self.browse.screen == Screen::Home
            && self.setup.is_none()
            && self.query.is_empty()
            && self.home.zone == Zone::Open
    }

    /// Reads what the row's order needs, when Home comes on screen.
    pub(super) fn start_open_row(&mut self) {
        self.open_row.launches = usage::load(&self.data_dir).app_launches;
    }

    /// Lets the row go, and the focus with it.
    pub(super) fn drop_open_row(&mut self) {
        self.open_row.clear();
        self.leave_empty_row();
    }

    /// Takes over what the Tasks list has seen. The focus stays on its app
    /// while others come and go.
    pub(super) fn fill_open_row(&mut self) {
        let Some(view) = self.tasks.view.as_ref().filter(|_| self.tasks.home) else {
            return;
        };
        let focused = self.open_row.apps.get(self.home.open);
        let focused = focused
            .filter(|_| self.home.zone == Zone::Open)
            .map(|app| app.key);
        let launches = |path: &str| launches_of(&self.tasks.known, &self.open_row.launches, path);
        let left_out = &self.settings.open_left_out;
        let (apps, more) = fit(arrange(view, &self.tasks.games, left_out, launches));
        (self.open_row.apps, self.open_row.more) = (apps, more);
        self.open_row.ready = true;
        let same = focused.and_then(|key| self.open_row.apps.iter().position(|a| a.key == key));
        let last = self.open_row.len().saturating_sub(1);
        self.home.open = same.unwrap_or(self.home.open.min(last));
        self.leave_empty_row();
    }

    fn leave_empty_row(&mut self) {
        if self.home.zone == Zone::Open && self.open_row.len() == 0 {
            self.home.open = 0;
            self.home.zone = match self.content.games.is_empty() {
                true => Zone::Apps,
                false => Zone::Games,
            };
        }
    }

    /// What the focus in the row is called.
    pub(super) fn open_name(&self) -> Option<String> {
        match self.open_row.apps.get(self.home.open) {
            Some(app) => Some(app.name.clone()),
            None => (self.open_row.more > 0).then(|| format!("{} more open", self.open_row.more)),
        }
    }

    /// An action on the focused app. False if it is not one of the row's.
    pub(super) fn act_in_open_row(&mut self, nav: Nav, ctx: &egui::Context, now: f64) -> bool {
        if matches!(
            nav,
            Nav::Back | Nav::Up | Nav::Down | Nav::Left | Nav::Right
        ) {
            return false;
        }
        let Some(app) = self.open_row.apps.get(self.home.open) else {
            if nav == Nav::Accept && self.open_row.more > 0 {
                self.go(Screen::Tasks, ctx);
            }
            return true;
        };
        let (key, name) = (app.key, app.name.clone());
        let front = app.windows.first().map(|(at, _)| *at);
        self.tasks.focus_on(key);
        match nav {
            Nav::Accept if !self.enter_repeats => {
                if let Some(at) = front {
                    self.switch_to_task(ctx, name, at);
                }
            }
            Nav::Menu => self.open_row_menu(None),
            // An app that is asked already is not asked twice: another one
            // may have taken its place under the pointer by then.
            Nav::Hide if !self.tasks.busy.contains_key(&key) => self.close_task(ctx, now),
            Nav::AlwaysAdmin => self.ask_to_end(false, now),
            _ => {}
        }
        true
    }

    /// Opens the menu of the focused app at `at`, or beside its icon.
    pub(super) fn open_row_menu(&mut self, at: Option<Pos2>) {
        let Some(app) = self.open_row.apps.get(self.home.open) else {
            return;
        };
        self.tasks.focus_on(app.key);
        let at = at.or_else(|| self.focused_hit());
        self.open_task_menu(at);
    }

    /// The pointer on the row. False if it is somewhere else.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn open_row_pointer(
        &mut self,
        ctx: &egui::Context,
        target: Option<Target>,
        pos: Option<Pos2>,
        touched: bool,
        clicked: bool,
        menu_click: bool,
        middle: bool,
        now: f64,
    ) -> bool {
        let (index, on_close) = match target {
            Some(Target::Open(index)) => (index, false),
            Some(Target::OpenClose(index)) => (index, true),
            _ => return false,
        };
        if !touched || index >= self.open_row.len() {
            return true;
        }
        self.moving_pin = false;
        self.home.zone = Zone::Open;
        self.home.open = index;
        self.enter_repeats = false;
        if middle || (clicked && on_close) {
            if let (Some(app), Some(at)) = (self.open_row.apps.get(index), pos) {
                if is_stray(self.open_row.pressed, app.key, at, now) {
                    return true;
                }
                self.open_row.pressed = Some((app.key, at, now));
            }
            self.act_in_open_row(Nav::Hide, ctx, now);
        } else if menu_click {
            self.open_row_menu(pos);
        } else if clicked {
            self.act_in_open_row(Nav::Accept, ctx, now);
        }
        true
    }

    /// Leaves an app out of the row, or has it there again.
    pub(super) fn leave_off_home(&mut self, entry: Entry, now: f64) {
        if entry.program.is_empty() {
            return;
        }
        let list = &mut self.settings.open_left_out;
        let before = list.len();
        list.retain(|one| one.program != entry.program);
        let text = match list.len() == before {
            true => format!("{} is left out. Settings, Hidden items has it", entry.name),
            false => format!("{} shows on Home while it is open", entry.name),
        };
        if list.len() == before {
            list.push(entry);
        }
        self.say(text, now);
        self.save_settings();
        self.fill_open_row();
    }

    pub(super) fn open_apps_row(&self) -> (DesktopAction, DesktopRow) {
        let row = DesktopRow {
            title: "   Open apps on Home".into(),
            on: None,
            value: Some(self.settings.open_apps.title().into()),
            disabled: false,
        };
        (DesktopAction::OpenApps, row)
    }

    /// The row, for the control hook's report.
    pub(super) fn open_row_in_words(&self) -> String {
        let row = &self.open_row;
        let names: Vec<_> = row.apps.iter().map(|app| app.name.as_str()).collect();
        format!(
            "{} | more={} ready={}",
            names.join(", "),
            row.more,
            row.ready
        )
    }
}

/// Draws the row under its name, from `at` to `right`.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw(
    frame: &Frame<'_>,
    painter: &Painter,
    view: &HomeView<'_>,
    open: &OpenView<'_>,
    at: Pos2,
    right: f32,
    images: &mut Images,
    hits: &mut Vec<Hit>,
) {
    let theme = view.theme;
    shell::caps(painter, at, Align2::LEFT_CENTER, "Open", frame.c(theme.low));
    let top = at.y + 13.0;
    if open.apps.is_empty() {
        if open.ready {
            w::text(
                painter,
                Pos2::new(at.x, top + TILE / 2.0),
                Align2::LEFT_CENTER,
                "No other app is open",
                w::font(type_size::NOTE, Weight::Regular),
                frame.c(theme.low),
            );
        }
        return;
    }
    let cell = ((right - at.x + 10.0) / PLACES as f32).min(48.0);
    let places = open.apps.len() + usize::from(open.more > 0);
    for index in 0..places {
        let tile = Rect::from_min_size(
            Pos2::new(at.x - 7.0 + index as f32 * cell, top),
            Vec2::new(cell - 2.0, TILE),
        );
        let focused = view.focus.zone == Zone::Open && view.focus.open == index;
        if focused {
            painter.rect_filled(tile, radius::ROW + 1.0, frame.c(theme.selected));
        }
        hits.push(Hit {
            rect: tile,
            target: Target::Open(index),
        });
        let Some(app) = open.apps.get(index) else {
            w::text(
                painter,
                tile.center(),
                Align2::CENTER_CENTER,
                &format!("+{}", open.more),
                w::font(type_size::NOTE, Weight::Semibold),
                frame.c(if focused { theme.ink } else { theme.mid }),
            );
            continue;
        };
        let busy = open.busy.contains_key(&app.key);
        let bounds = Rect::from_center_size(tile.center() - Vec2::new(0.0, 2.0), Vec2::splat(24.0));
        let tint = Color32::WHITE.gamma_multiply(if busy { 0.35 } else { 1.0 });
        picture(painter, frame, app, bounds, tint, images);
        // One mark under each: a game's in the accent, a hanging one's in
        // amber.
        let mark = match app {
            _ if app.hung => AMBER,
            _ if app.game => view.accent,
            _ => theme.low,
        };
        let wide = if app.game || app.hung { 12.0 } else { 4.0 };
        let under = Rect::from_center_size(
            Pos2::new(tile.center().x, tile.bottom() - 5.0),
            Vec2::new(wide, 3.0),
        );
        painter.rect_filled(under, 1.5, frame.c(mark));
        if focused && open.closes && !busy {
            close_button(painter, frame, tile, index, hits);
        }
    }
}

/// The app's icon, or the first letter of its name if it has none.
fn picture(
    painter: &Painter,
    frame: &Frame<'_>,
    app: &OpenApp,
    bounds: Rect,
    tint: Color32,
    images: &mut Images,
) {
    if let Some(icon) = images.icon(frame.ui.ctx(), &app.icon, frame.icon_cache) {
        return w::image_fill(painter, &icon, bounds, 4.0, frame.c(tint));
    }
    painter.rect_stroke(
        bounds,
        6.0,
        Stroke::new(1.0, frame.c(frame.theme.low)),
        StrokeKind::Inside,
    );
    let letter: String = app
        .name
        .chars()
        .take(1)
        .flat_map(char::to_uppercase)
        .collect();
    w::text(
        painter,
        bounds.center(),
        Align2::CENTER_CENTER,
        &letter,
        w::font(bounds.height() * 0.5, Weight::Semibold),
        frame.c(frame.theme.mid),
    );
}

fn close_button(
    painter: &Painter,
    frame: &Frame<'_>,
    tile: Rect,
    index: usize,
    hits: &mut Vec<Hit>,
) {
    let rect = Rect::from_center_size(tile.right_top() + Vec2::new(-7.0, 7.0), Vec2::splat(16.0));
    painter.circle_filled(rect.center(), 7.5, frame.c(frame.theme.ink));
    let stroke = Stroke::new(1.5, frame.c(Color32::from_rgb(18, 18, 20)));
    for side in [-1.0, 1.0] {
        let arm = Vec2::new(2.7, 2.7 * side);
        painter.line_segment([rect.center() - arm, rect.center() + arm], stroke);
    }
    hits.push(Hit {
        rect,
        target: Target::OpenClose(index),
    });
}

/// The focused app in Home's pane: what it is, its windows, and what can be
/// done with it.
pub(super) fn pane(
    painter: &Painter,
    frame: &Frame<'_>,
    view: &HomeView<'_>,
    open: &OpenView<'_>,
    pane: Rect,
    images: &mut Images,
    hits: &mut Vec<Hit>,
) {
    let theme = view.theme;
    shell::pane_ground(painter, frame, view, pane);
    let left = pane.left() + size::PAD;
    let right = pane.right() - size::PAD;
    let title = |y: f32, text: &str| {
        w::text_elided(
            painter,
            Pos2::new(left, y),
            right - left,
            text,
            w::font(type_size::TITLE, Weight::Semibold),
            frame.c(theme.ink),
        );
    };
    let index = view.focus.open;
    let mut button = |y: f32, text: &str| {
        let rect = Rect::from_min_max(Pos2::new(left, y), Pos2::new(right, y + 38.0));
        shell::action(painter, rect, text, view.accent, frame.alpha);
        hits.push(Hit {
            rect,
            target: Target::Open(index),
        });
        rect.bottom()
    };
    let icon = Rect::from_min_size(Pos2::new(left, pane.top() + 40.0), Vec2::splat(56.0));
    let Some(app) = open.apps.get(index) else {
        title(icon.top() + 10.0, &format!("{} more open", open.more));
        button(icon.top() + 36.0, "Open Tasks");
        return;
    };
    picture(painter, frame, app, icon, Color32::WHITE, images);
    title(icon.bottom() + 26.0, &app.name);
    let (state, colour) = match open.busy.get(&app.key) {
        Some(busy) => (*busy, theme.mid),
        None if app.hung => ("Not responding", AMBER),
        None if app.game => ("Game \u{b7} open", theme.low),
        None => ("App \u{b7} open", theme.low),
    };
    let mut y = icon.bottom() + 52.0;
    shell::caps(
        painter,
        Pos2::new(left, y),
        Align2::LEFT_CENTER,
        state,
        frame.c(colour),
    );
    y = button(y + 18.0, "Switch to") + 22.0;
    for (_, window) in app.windows.iter().take(TITLES) {
        w::text_elided(
            painter,
            Pos2::new(left, y),
            right - left,
            window,
            w::font(type_size::NOTE, Weight::Regular),
            frame.c(theme.mid),
        );
        y += 20.0;
    }
    if app.windows.len() > TITLES {
        let more = format!("and {} more windows", app.windows.len() - TITLES);
        w::text(
            painter,
            Pos2::new(left, y),
            Align2::LEFT_CENTER,
            &more,
            w::font(type_size::NOTE, Weight::Regular),
            frame.c(theme.low),
        );
        y += 20.0;
    }
    y += 16.0;
    let memory = app.memory.map(tasks::size);
    let mut facts = Vec::new();
    facts.extend(memory.as_deref().map(|memory| ("Memory", memory)));
    if !app.age.is_empty() {
        facts.push(("Running for", app.age.as_str()));
    }
    facts.extend(match view.pad {
        true => [("Close", "X"), ("More", "\u{2261}")],
        false => [("Close", "Middle-click or Del"), ("More", "Right-click")],
    });
    for (name, value) in facts {
        shell::fact(painter, left, right, y, name, value, theme, frame.alpha);
        y += 34.0;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::tasks::{App, Facts, Process, Window};

    fn app(id: u32, program: &str, never: Option<Why>) -> App {
        let facts = Facts {
            path: format!(r"C:\Apps\{program}\{program}.exe"),
            program: format!("{program}.exe"),
            name: program.to_owned(),
            never,
            ..Facts::default()
        };
        App {
            windows: vec![Window {
                handle: id as isize,
                title: format!("{program} window"),
                hung: false,
                minimized: false,
                holder: 0,
            }],
            processes: vec![Process {
                key: Key {
                    id,
                    born: id.into(),
                },
                parent: 0,
                facts: Arc::new(facts),
                cpu: None,
                memory: Some(1),
                io: None,
                gpu: None,
            }],
        }
    }

    fn names(apps: &[OpenApp]) -> Vec<&str> {
        apps.iter().map(|app| app.name.as_str()).collect()
    }

    fn view(apps: Vec<App>) -> View {
        View {
            apps,
            ..View::default()
        }
    }

    #[test]
    fn a_second_click_does_not_close_the_app_that_moved_up() {
        let (first, second) = (Key { id: 1, born: 1 }, Key { id: 2, born: 2 });
        let at = Pos2::new(100.0, 50.0);
        let pressed = Some((first, at, 10.0));
        assert!(is_stray(pressed, second, at + Vec2::new(1.0, 1.0), 10.4));
        // The pointer was moved, or it is a good while later.
        assert!(!is_stray(pressed, second, at + Vec2::new(48.0, 0.0), 10.4));
        assert!(!is_stray(pressed, second, at, 10.8));
        // The same app again, and the first press of all.
        assert!(!is_stray(pressed, first, at, 10.4));
        assert!(!is_stray(None, second, at, 10.4));
    }

    #[test]
    fn the_game_comes_first_then_what_is_opened_most_then_the_oldest() {
        let view = view(vec![
            app(4, "new", None),
            app(3, "often", None),
            app(5, "game", None),
            app(2, "old", None),
        ]);
        let games = HashSet::from([Key { id: 5, born: 5 }]);
        let launches = |path: &str| if path.contains("often") { 7 } else { 0 };
        let row = arrange(&view, &games, &[], launches);
        assert_eq!(names(&row), ["game", "often", "old", "new"]);
        assert!(row[0].game && !row[1].game);
    }

    #[test]
    fn tiddy_and_what_the_owner_left_out_are_not_there() {
        let mut windowless = app(4, "tray", None);
        windowless.windows.clear();
        let view = view(vec![
            app(1, "tiddy", Some(Why::Tiddy)),
            app(2, "chat", None),
            app(3, "paint", None),
            windowless,
        ]);
        let left_out = [Entry {
            program: identity(r"C:\Apps\Chat\chat.exe"),
            name: "chat".to_owned(),
        }];
        let row = arrange(&view, &HashSet::new(), &left_out, |_| 0);
        assert_eq!(names(&row), ["paint"]);
    }

    #[test]
    fn an_app_without_a_path_is_shown_and_never_taken_for_one_left_out() {
        let mut unknown = app(2, "x", None);
        let facts = Facts {
            name: "x".to_owned(),
            ..Facts::default()
        };
        unknown.processes[0].facts = Arc::new(facts);
        let left_out = [Entry {
            program: String::new(),
            name: "y".to_owned(),
        }];
        let row = arrange(&view(vec![unknown]), &HashSet::new(), &left_out, |_| 0);
        assert_eq!(names(&row), ["x"]);
    }

    #[test]
    fn the_last_place_counts_what_does_not_fit() {
        let many = |count: u32| {
            let apps = (1..=count).map(|id| app(id, "a", None)).collect();
            fit(arrange(&view(apps), &HashSet::new(), &[], |_| 0))
        };
        let (apps, more) = many(10);
        assert_eq!((apps.len(), more), (10, 0));
        let (apps, more) = many(13);
        assert_eq!((apps.len(), more), (9, 4));
    }
}
