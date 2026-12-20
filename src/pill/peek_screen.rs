//! The Peek screen: the web references kept for the game in front and for
//! every game, the one in focus large in the pane, and its panel's place,
//! size and opacity. Tiddy draws no web content; the pane shows a live
//! thumbnail that Windows composes from the reference window, and only
//! while that window is open and this screen is showing.

use std::path::Path;

use eframe::egui::{Align2, Color32, Pos2, Rect, Vec2};

use super::hit::{Hit, Target};
use super::panel::{Frame, ROW_RADIUS, lerp_color, row_edge};
use crate::model::Game;
use crate::pad::Nav;
use crate::peek::games::{self, GameMatch};
use crate::peek::keys::Action;
use crate::peek::overlay::Preview;
use crate::peek::service::{Command, Mode, Service, Status};
use crate::peek::store::{self, Placement, References, Scope};
use crate::peek::{brave, window};
use crate::settings::Settings;
use crate::ui::theme::{size, type_size};
use crate::ui::widgets::{self as w, Springs, Weight};

/// Pane rows are told from list rows by adding this to their index.
pub const PANE_ITEM: usize = 1000;
/// The height of a list row, and the distance between two.
const ROW: f32 = 50.0;
const ROW_STEP: f32 = 56.0;
/// Room for a section's name above its rows.
const SECTION: f32 = 26.0;
/// The height of a row in the pane.
const PANE_ROW: f32 = 34.0;
/// The most characters a reference's name field holds.
const NAME_LIMIT: usize = 60;

/// A row of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    Reference(u64),
    /// Adds a reference to the list for this scope.
    Add(Scope),
    /// Starts Brave, which is not running; or says it is not installed.
    Brave,
}

/// A row of the pane, for the reference in focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneRow {
    Corner,
    Size,
    Opacity,
    Pin,
    Interact,
}

impl PaneRow {
    pub const ALL: [PaneRow; 5] = [
        PaneRow::Corner,
        PaneRow::Size,
        PaneRow::Opacity,
        PaneRow::Pin,
        PaneRow::Interact,
    ];
}

/// Text being typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Editing {
    /// The address of a new reference for this scope.
    Address(Scope),
    /// The name of a new reference, once its address was accepted.
    Name { scope: Scope, address: String },
    /// A new name for a reference.
    Rename(u64),
}

/// What the screen asks the rest of Tiddy to do after an action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum After {
    Nothing,
    /// A line for the footer.
    Say(String),
    /// Close the panel and hand the keyboard back: the reference is about
    /// to show over the game, or the owner pressed Back.
    Close,
}

/// Whether Brave can be used, as last checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BraveState {
    pub installed: bool,
    pub running: bool,
}

/// The Peek screen's state, and Peek's thread while Peek is on.
#[derive(Default)]
pub struct PeekUi {
    service: Option<Service>,
    pub references: References,
    pub focus: usize,
    /// The pane row in focus, while the focus is in the pane.
    pub pane: Option<usize>,
    pub editing: Option<Editing>,
    pub text: String,
    /// A reference that one more press of Remove removes.
    pub removing: Option<u64>,
    /// The focused reference is picked up and moves with Up and Down.
    pub moving: bool,
    preview: Option<Preview>,
    /// The game in front when the panel opened: its Library id and name.
    pub game: Option<(String, String)>,
    pub brave: BraveState,
    /// The last of the thread's messages already shown.
    seen: u64,
}

/// The chords for the three shortcuts as the settings give them.
pub fn chords(settings: &Settings) -> Vec<(Action, String)> {
    vec![
        (Action::Quick, settings.peek_quick_hotkey.clone()),
        (Action::Pin, settings.peek_pin_hotkey.clone()),
        (Action::Interact, settings.peek_interact_hotkey.clone()),
    ]
}

/// The setting that holds `action`'s chord.
pub fn chord_mut(settings: &mut Settings, action: Action) -> &mut String {
    match action {
        Action::Quick => &mut settings.peek_quick_hotkey,
        Action::Pin => &mut settings.peek_pin_hotkey,
        Action::Interact => &mut settings.peek_interact_hotkey,
    }
}

fn keys_command(settings: &Settings) -> Command {
    Command::Keys {
        chords: chords(settings),
        tiddy: vec![
            ("open", settings.home_hotkey.clone()),
            ("exit", settings.exit_hotkey.clone()),
        ],
    }
}

impl PeekUi {
    // ----- the thread --------------------------------------------------------

    pub fn running(&self) -> bool {
        self.service.is_some()
    }

    /// Starts Peek's thread, which registers the shortcuts. Does nothing if
    /// it is running.
    pub fn start(
        &mut self,
        ctx: &eframe::egui::Context,
        own: isize,
        data_dir: &Path,
        settings: &Settings,
        all_games: &[Game],
    ) -> bool {
        if self.service.is_some() {
            return true;
        }
        self.references = store::load(data_dir);
        let Some(service) = Service::start(ctx.clone(), own, data_dir.to_path_buf()) else {
            return false;
        };
        service.send(keys_command(settings));
        service.send(Command::References(self.references.clone()));
        service.send(Command::Games(
            all_games.iter().map(GameMatch::of).collect(),
        ));
        self.service = Some(service);
        true
    }

    /// Puts every window back, lets go of the shortcuts and ends the
    /// thread.
    pub fn stop(&mut self) {
        self.preview = None;
        self.editing = None;
        self.moving = false;
        if let Some(service) = self.service.take() {
            service.stop();
        }
    }

    pub fn send(&self, command: Command) {
        if let Some(service) = &self.service {
            service.send(command);
        }
    }

    pub fn keys_changed(&self, settings: &Settings) {
        self.send(keys_command(settings));
    }

    pub fn games_changed(&self, all_games: &[Game]) {
        self.send(Command::Games(
            all_games.iter().map(GameMatch::of).collect(),
        ));
    }

    pub fn status(&self) -> Status {
        self.service
            .as_ref()
            .map(Service::status)
            .unwrap_or_default()
    }

    /// A message from the thread not shown yet.
    pub fn take_message(&mut self) -> Option<String> {
        let (serial, text) = self.status().message?;
        (serial > self.seen).then(|| {
            self.seen = serial;
            text
        })
    }

    fn save(&self, data_dir: &Path) -> Option<String> {
        self.send(Command::References(self.references.clone()));
        store::save(data_dir, &self.references)
            .err()
            .map(|error| format!("Peek's references could not be saved: {error}"))
    }

    // ----- what the screen lists ---------------------------------------------

    /// Reads which game is in front and whether Brave is there. Called when
    /// the screen is shown, not on every frame.
    pub fn refresh(&mut self, front: isize, all_games: &[Game]) {
        let matches: Vec<GameMatch> = all_games.iter().map(GameMatch::of).collect();
        let program = window::program_of(window::process_id(front));
        self.game = games::game_for(&matches, &program).and_then(|found| {
            all_games
                .iter()
                .find(|game| game.id == found.id)
                .map(|game| (game.id.clone(), game.name.clone()))
        });
        self.brave = BraveState {
            installed: brave::program().is_some(),
            running: brave::is_running(),
        };
        self.focus = self.focus.min(self.items().len().saturating_sub(1));
    }

    fn game_id(&self) -> Option<&str> {
        self.game.as_ref().map(|(id, _)| id.as_str())
    }

    /// The rows in order: the game's references, then every game's, then
    /// the rows that add one, then Brave's row if it is not running.
    pub fn items(&self) -> Vec<Item> {
        let mut items: Vec<Item> = self
            .references
            .shown_for(self.game_id())
            .into_iter()
            .map(|(_, entry)| Item::Reference(entry.id))
            .collect();
        if let Some(id) = self.game_id() {
            items.push(Item::Add(Scope::Game(id.to_owned())));
        }
        items.push(Item::Add(Scope::Global));
        if !self.brave.running {
            items.push(Item::Brave);
        }
        items
    }

    pub fn focused(&self) -> Option<Item> {
        self.items().get(self.focus).cloned()
    }

    fn focused_reference(&self) -> Option<u64> {
        match self.focused() {
            Some(Item::Reference(id)) => Some(id),
            _ => None,
        }
    }

    /// The pointer took the focus to row `index` (or pane row
    /// `PANE_ITEM + n`).
    pub fn focus_on(&mut self, index: usize) {
        if self.editing.is_some() || self.moving {
            return;
        }
        if index >= PANE_ITEM {
            self.pane = Some((index - PANE_ITEM).min(PaneRow::ALL.len() - 1));
        } else if index < self.items().len() {
            if index != self.focus {
                self.removing = None;
            }
            self.focus = index;
            self.pane = None;
        }
    }

    // ----- acting --------------------------------------------------------------

    /// One step or action. `front` is the window that had the keyboard
    /// before the panel opened.
    pub fn act(&mut self, nav: Nav, data_dir: &Path, front: isize) -> After {
        if self.editing.is_some() {
            return match nav {
                Nav::Accept => self.finish_editing(data_dir),
                Nav::Back => {
                    self.editing = None;
                    self.text.clear();
                    After::Nothing
                }
                _ => After::Nothing,
            };
        }
        if self.moving {
            let Some(id) = self.focused_reference() else {
                self.moving = false;
                return After::Nothing;
            };
            match nav {
                Nav::Up | Nav::Down => {
                    let step = if nav == Nav::Up { -1 } else { 1 };
                    if self.references.move_by(id, step).is_some() {
                        self.focus = self
                            .items()
                            .iter()
                            .position(|item| *item == Item::Reference(id))
                            .unwrap_or(self.focus);
                        if let Some(problem) = self.save(data_dir) {
                            return After::Say(problem);
                        }
                    }
                }
                _ => self.moving = false,
            }
            return After::Nothing;
        }
        if let Some(row) = self.pane {
            return match nav {
                Nav::Up => {
                    self.pane = Some(row.saturating_sub(1));
                    After::Nothing
                }
                Nav::Down => {
                    self.pane = Some((row + 1).min(PaneRow::ALL.len() - 1));
                    After::Nothing
                }
                Nav::Left | Nav::Back => {
                    self.pane = None;
                    After::Nothing
                }
                Nav::Accept => self.pane_action(PaneRow::ALL[row], data_dir, front),
                _ => After::Nothing,
            };
        }
        let len = self.items().len();
        let focused = self.focused();
        if nav != Nav::Menu {
            self.removing = None;
        }
        match (nav, focused) {
            (Nav::Up, _) => self.focus = self.focus.saturating_sub(1),
            (Nav::Down, _) => self.focus = (self.focus + 1).min(len.saturating_sub(1)),
            (Nav::Right, Some(Item::Reference(_))) => self.pane = Some(0),
            (Nav::Back, _) => return After::Close,
            (Nav::Accept, Some(Item::Reference(id))) => {
                self.send(Command::Open {
                    id,
                    return_to: front,
                });
                return After::Close;
            }
            (Nav::Accept, Some(Item::Add(scope))) => {
                self.editing = Some(Editing::Address(scope));
                self.text.clear();
            }
            (Nav::Accept, Some(Item::Brave)) => {
                if !self.brave.installed {
                    return After::Say("Brave is not installed on this PC".to_owned());
                }
                self.send(Command::StartBrave);
                self.brave.running = true;
                self.focus = self.focus.min(self.items().len().saturating_sub(1));
                return After::Say("Starting Brave".to_owned());
            }
            (Nav::Menu, Some(Item::Reference(id))) => {
                if self.removing == Some(id) {
                    self.removing = None;
                    self.references.remove(id);
                    self.send(Command::Removed { id });
                    self.focus = self.focus.min(self.items().len().saturating_sub(1));
                    return self
                        .save(data_dir)
                        .map_or(After::Say("Reference removed".to_owned()), After::Say);
                }
                self.removing = Some(id);
            }
            (Nav::Hide, Some(Item::Reference(id))) => {
                self.text = self
                    .references
                    .find(id)
                    .map(|(_, entry)| entry.name.clone())
                    .unwrap_or_default();
                self.editing = Some(Editing::Rename(id));
            }
            (Nav::Move, Some(Item::Reference(_))) => self.moving = true,
            (Nav::Cover, Some(Item::Reference(id))) => {
                let on = self.references.toggle_default(id);
                if let Some(problem) = self.save(data_dir) {
                    return After::Say(problem);
                }
                return After::Say(
                    if on == Some(true) {
                        "Set as the default"
                    } else {
                        "No longer the default"
                    }
                    .to_owned(),
                );
            }
            _ => {}
        }
        After::Nothing
    }

    fn pane_action(&mut self, row: PaneRow, data_dir: &Path, front: isize) -> After {
        let Some(id) = self.focused_reference() else {
            return After::Nothing;
        };
        let Some(placement) = self.references.find(id).map(|(_, entry)| entry.placement) else {
            return After::Nothing;
        };
        let changed = match row {
            PaneRow::Corner => Some(placement.next_corner()),
            PaneRow::Size => Some(placement.next_size()),
            PaneRow::Opacity => Some(placement.next_opacity()),
            PaneRow::Pin => {
                let status = self.status();
                let pinned = status.mode == Mode::Pinned && status.reference == Some(id);
                self.send(Command::Toggle {
                    mode: Mode::Pinned,
                    id: Some(id),
                    game: self.game_id().map(str::to_owned),
                    return_to: front,
                });
                return if pinned { After::Nothing } else { After::Close };
            }
            PaneRow::Interact => {
                self.send(Command::Interact {
                    id: Some(id),
                    return_to: front,
                });
                return After::Close;
            }
        };
        if let Some(placement) = changed {
            self.set_placement(id, placement, data_dir)
        } else {
            After::Nothing
        }
    }

    fn set_placement(&mut self, id: u64, placement: Placement, data_dir: &Path) -> After {
        self.references.set_placement(id, placement);
        self.send(Command::Placement { id, placement });
        self.save(data_dir).map_or(After::Nothing, After::Say)
    }

    /// The most characters the field being edited holds, or `None` when no
    /// field is open.
    pub fn field_limit(&self) -> Option<usize> {
        match self.editing {
            Some(Editing::Address(_)) => Some(store::MAX_ADDRESS),
            Some(_) => Some(NAME_LIMIT),
            None => None,
        }
    }

    /// Takes typed text, a paste or Backspace while a field is open.
    pub fn type_text(&mut self, typed: &str, erase: bool) {
        let Some(limit) = self.field_limit() else {
            return;
        };
        if erase {
            self.text.pop();
        }
        for c in typed.chars().filter(|c| !c.is_control()) {
            if self.text.chars().count() < limit {
                self.text.push(c);
            }
        }
    }

    fn finish_editing(&mut self, data_dir: &Path) -> After {
        match self.editing.take() {
            Some(Editing::Address(scope)) => match store::validate_address(&self.text) {
                Ok(address) => {
                    self.text.clear();
                    self.editing = Some(Editing::Name { scope, address });
                    After::Nothing
                }
                Err(error) => {
                    self.editing = Some(Editing::Address(scope));
                    After::Say(error.message().to_owned())
                }
            },
            Some(Editing::Name { scope, address }) => {
                let name = store::tidy_name(&self.text, &address);
                self.text.clear();
                match self.references.add(&scope, &name, &address) {
                    Ok(id) => {
                        if let Some(at) = self
                            .items()
                            .iter()
                            .position(|item| *item == Item::Reference(id))
                        {
                            self.focus = at;
                        }
                        self.save(data_dir)
                            .map_or(After::Say(format!("Added {name}")), After::Say)
                    }
                    Err(error) => After::Say(error.message().to_owned()),
                }
            }
            Some(Editing::Rename(id)) => {
                let address = self
                    .references
                    .find(id)
                    .map(|(_, entry)| entry.address.clone())
                    .unwrap_or_default();
                let name = store::tidy_name(&self.text, &address);
                self.text.clear();
                self.references.rename(id, &name);
                self.save(data_dir).map_or(After::Nothing, After::Say)
            }
            None => After::Nothing,
        }
    }

    // ----- the footer ----------------------------------------------------------

    /// What the buttons do here, as `(controller, keyboard, does)`.
    pub fn hints(&self) -> Vec<(&'static str, &'static str, &'static str)> {
        if let Some(editing) = &self.editing {
            let accept = match editing {
                Editing::Address(_) => "Next",
                _ => "Save",
            };
            return vec![
                ("A", "Enter", accept),
                ("B", "Esc", "Cancel"),
                ("", "Ctrl+V", "Paste"),
            ];
        }
        if self.moving {
            return vec![
                ("D-pad", "\u{2191}\u{2193}", "Move"),
                ("A", "Enter", "Done"),
            ];
        }
        if self.pane.is_some() {
            return vec![
                ("A", "Enter", "Change"),
                ("\u{2190}", "\u{2190}", "List"),
                ("B", "Esc", "Back"),
            ];
        }
        match self.focused() {
            Some(Item::Reference(id)) if self.removing == Some(id) => {
                vec![("\u{2261}", "Del", "Remove for good"), ("B", "Esc", "Keep")]
            }
            Some(Item::Reference(_)) => vec![
                ("A", "Enter", "Open"),
                ("\u{2192}", "\u{2192}", "Panel"),
                ("\u{2261}", "Del", "Remove"),
                ("X", "F2", "Rename"),
                ("L3", "F3", "Move"),
                ("R3", "F4", "Default"),
            ],
            Some(Item::Add(_)) => vec![("A", "Enter", "Add"), ("B", "Esc", "Close")],
            Some(Item::Brave) => vec![("A", "Enter", "Start Brave"), ("B", "Esc", "Close")],
            None => vec![("B", "Esc", "Close")],
        }
    }

    /// What the control hook reports.
    pub fn report(&self) -> String {
        let status = self.status();
        let keys: Vec<String> = status
            .keys
            .iter()
            .map(|(action, chord, problem)| {
                format!(
                    "{}={}",
                    action.title().trim(),
                    crate::peek::keys::describe(chord, problem.as_ref())
                )
            })
            .collect();
        let focused = match self.focused() {
            Some(Item::Reference(id)) => self
                .references
                .find(id)
                .map(|(_, entry)| format!("{} <{}>", entry.name, entry.address))
                .unwrap_or_default(),
            Some(Item::Add(Scope::Global)) => "Add (every game)".to_owned(),
            Some(Item::Add(Scope::Game(_))) => "Add (this game)".to_owned(),
            Some(Item::Brave) => "Brave".to_owned(),
            None => String::new(),
        };
        format!(
            "peek_running={}\npeek_mode={:?}\npeek_window={}\npeek_reference={:?}\npeek_title={}\npeek_busy={}\npeek_return={:?}\npeek_keys={}\npeek_items={}\npeek_focus={}\npeek_pane={:?}\npeek_editing={:?}\npeek_text={}\npeek_game={:?}\npeek_preview={}\n",
            self.running(),
            status.mode,
            status.window,
            status.reference,
            status.title,
            status.busy,
            status.last_return,
            keys.join(", "),
            self.items().len(),
            focused,
            self.pane,
            self.editing,
            self.text,
            self.game,
            self.preview.is_some(),
        )
    }

    // ----- drawing -------------------------------------------------------------

    /// Lets go of the live picture: the screen is not showing.
    pub fn release_preview(&mut self) {
        self.preview = None;
    }

    /// Draws the screen. `own` is Tiddy's window and `scale` its pixels per
    /// point; `live` is false while the panel or the screen is still moving,
    /// when no live picture is shown.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        frame: &Frame<'_>,
        own: isize,
        scale: f32,
        live: bool,
        springs: &mut Springs,
        hits: &mut Vec<Hit>,
    ) {
        let theme = frame.theme;
        let painter = frame.clipped();
        let area = frame.area;
        let pane = Rect::from_min_max(
            Pos2::new(area.right() - size::PANE + 20.0, area.top()),
            area.max,
        );
        let list = Rect::from_min_max(area.min, Pos2::new(pane.left() - 20.0, area.bottom()));
        let items = self.items();
        let status = self.status();

        // Rows are laid out first, so the list can scroll to the focus.
        let mut y = 0.0;
        let mut placed: Vec<(f32, Option<String>)> = Vec::new();
        let mut section = None::<u8>;
        for item in &items {
            let this = match item {
                Item::Reference(id) => match self.references.find(*id) {
                    Some((Scope::Game(_), _)) => 0,
                    _ => 1,
                },
                _ => 2,
            };
            let heading = (section != Some(this)).then(|| match this {
                0 => format!(
                    "For {}",
                    self.game
                        .as_ref()
                        .map_or("this game", |(_, name)| name.as_str())
                ),
                1 => "Every game".to_owned(),
                _ => String::new(),
            });
            section = Some(this);
            let heading = heading.filter(|text| !text.is_empty());
            if heading.is_some() {
                y += SECTION;
            }
            placed.push((y, heading));
            y += ROW_STEP;
        }
        let focus_bottom = placed.get(self.focus).map_or(0.0, |(top, _)| top + ROW);
        let scroll = (focus_bottom - list.height() + 8.0).max(0.0);

        for (index, item) in items.iter().enumerate() {
            let (top, heading) = &placed[index];
            let top = list.top() + top - scroll;
            if let Some(heading) = heading {
                w::text(
                    &painter,
                    Pos2::new(list.left() + 4.0, top - SECTION / 2.0),
                    Align2::LEFT_CENTER,
                    &heading.to_uppercase(),
                    w::font(type_size::LABEL, Weight::Semibold),
                    frame.c(theme.low),
                );
            }
            let rect =
                Rect::from_min_size(Pos2::new(list.left(), top), Vec2::new(list.width(), ROW));
            let focused = index == self.focus && self.pane.is_none();
            let f = springs.value(
                w::key("peek-row", index),
                if focused { 1.0 } else { 0.0 },
                frame.dt,
            );
            painter.rect_filled(
                rect,
                ROW_RADIUS,
                frame.c(lerp_color(theme.raised, theme.selected, f)),
            );
            row_edge(&painter, frame, rect, f);
            let ink = frame.c(lerp_color(theme.mid, theme.ink, f));
            let editing_here = index == self.focus && self.editing.is_some();
            if editing_here {
                self.draw_field(frame, &painter, rect);
            } else {
                self.draw_item(frame, &painter, rect, item, ink, index == self.focus);
            }
            hits.push(Hit {
                rect,
                target: Target::Item(index),
            });
        }

        self.draw_pane(frame, &painter, pane, &status, springs, hits);

        // The live picture sits in the pane's top box, while the reference
        // in focus is the one open.
        let shot = Self::shot_rect(pane);
        let open_here = match self.focused() {
            Some(Item::Reference(id)) => status.reference == Some(id) && status.window != 0,
            _ => false,
        };
        if live && open_here && frame.alpha >= 0.99 && self.editing.is_none() {
            if self
                .preview
                .as_ref()
                .is_none_or(|preview| preview.source() != status.window)
            {
                self.preview = Preview::new(own, status.window);
                self.send(Command::Raise);
            }
            if let (Some(preview), Some(page)) =
                (&mut self.preview, brave::page_area(status.window))
            {
                let px = |v: f32| (v * scale).round() as i32;
                let destination = window::Rect::new(
                    px(shot.left()),
                    px(shot.top()),
                    px(shot.right()),
                    px(shot.bottom()),
                );
                preview.place(destination, page);
            }
        } else {
            self.preview = None;
        }
    }

    fn shot_rect(pane: Rect) -> Rect {
        Rect::from_min_size(
            pane.min,
            Vec2::new(pane.width(), (pane.width() * 0.62).round()),
        )
    }

    fn draw_item(
        &self,
        frame: &Frame<'_>,
        painter: &eframe::egui::Painter,
        rect: Rect,
        item: &Item,
        ink: Color32,
        focused: bool,
    ) {
        let theme = frame.theme;
        let left = rect.left() + 18.0;
        match item {
            Item::Reference(id) => {
                let Some((_, entry)) = self.references.find(*id) else {
                    return;
                };
                let mut right = rect.right() - 16.0;
                if self.removing == Some(*id) {
                    let drawn = w::text(
                        painter,
                        Pos2::new(right, rect.center().y),
                        Align2::RIGHT_CENTER,
                        "Press again to remove",
                        w::font(type_size::SMALL, Weight::Semibold),
                        frame.c(frame.accent),
                    );
                    right = drawn.left() - 12.0;
                } else if self.moving && focused {
                    let drawn = w::text(
                        painter,
                        Pos2::new(right, rect.center().y),
                        Align2::RIGHT_CENTER,
                        "Moving",
                        w::font(type_size::SMALL, Weight::Semibold),
                        frame.c(frame.accent),
                    );
                    right = drawn.left() - 12.0;
                } else if entry.default {
                    let chip = w::text(
                        painter,
                        Pos2::new(right - 8.0, rect.center().y),
                        Align2::RIGHT_CENTER,
                        "DEFAULT",
                        w::font(type_size::LABEL, Weight::Semibold),
                        frame.c(frame.accent),
                    );
                    painter.rect_stroke(
                        chip.expand2(Vec2::new(8.0, 4.0)),
                        8.0,
                        eframe::egui::Stroke::new(1.0, frame.c(frame.accent.gamma_multiply(0.6))),
                        eframe::egui::StrokeKind::Middle,
                    );
                    right = chip.left() - 20.0;
                }
                let width = (right - left).max(40.0);
                w::text_elided(
                    painter,
                    Pos2::new(left, rect.center().y - 9.0),
                    width,
                    &entry.name,
                    w::font(16.0, Weight::Semibold),
                    ink,
                );
                w::text_elided(
                    painter,
                    Pos2::new(left, rect.center().y + 11.0),
                    width,
                    &entry.address,
                    w::font(type_size::SMALL, Weight::Regular),
                    frame.c(theme.low),
                );
            }
            Item::Add(scope) => {
                let words = match scope {
                    Scope::Global => "+  Add a reference for every game".to_owned(),
                    Scope::Game(_) => format!(
                        "+  Add a reference for {}",
                        self.game
                            .as_ref()
                            .map_or("this game", |(_, name)| name.as_str())
                    ),
                };
                w::text_elided(
                    painter,
                    Pos2::new(left, rect.center().y),
                    rect.width() - 36.0,
                    &words,
                    w::font(15.0, Weight::Semibold),
                    ink,
                );
            }
            Item::Brave => {
                let (title, detail) = if self.brave.installed {
                    (
                        "Start Brave",
                        "Brave is not running. Peek opens references in it.",
                    )
                } else {
                    ("Brave is not installed", "Peek opens references in Brave.")
                };
                w::text(
                    painter,
                    Pos2::new(left, rect.center().y - 9.0),
                    Align2::LEFT_CENTER,
                    title,
                    w::font(15.0, Weight::Semibold),
                    ink,
                );
                w::text(
                    painter,
                    Pos2::new(left, rect.center().y + 11.0),
                    Align2::LEFT_CENTER,
                    detail,
                    w::font(type_size::SMALL, Weight::Regular),
                    frame.c(theme.low),
                );
            }
        }
    }

    fn draw_field(&self, frame: &Frame<'_>, painter: &eframe::egui::Painter, rect: Rect) {
        let theme = frame.theme;
        let (label, hint) = match &self.editing {
            Some(Editing::Address(_)) => ("ADDRESS", "https://\u{2026} or file:///\u{2026}"),
            Some(Editing::Name { .. }) => ("NAME", "Leave empty to use the site's name"),
            Some(Editing::Rename(_)) => ("NEW NAME", ""),
            None => return,
        };
        painter.rect_stroke(
            rect,
            ROW_RADIUS,
            eframe::egui::Stroke::new(1.5, frame.c(frame.accent)),
            eframe::egui::StrokeKind::Inside,
        );
        let left = rect.left() + 18.0;
        w::text(
            painter,
            Pos2::new(left, rect.top() + 13.0),
            Align2::LEFT_CENTER,
            label,
            w::font(type_size::LABEL, Weight::Semibold),
            frame.c(frame.accent),
        );
        let baseline = Pos2::new(left, rect.top() + 33.0);
        let width = rect.width() - 40.0;
        if self.text.is_empty() {
            w::text(
                painter,
                baseline,
                Align2::LEFT_CENTER,
                hint,
                w::font(type_size::BODY, Weight::Regular),
                frame.c(theme.low),
            );
            painter.rect_filled(
                Rect::from_min_size(Pos2::new(left, baseline.y - 9.0), Vec2::new(1.5, 18.0)),
                0.0,
                frame.c(theme.ink),
            );
        } else {
            // The end of a long address is what was just typed: it is kept
            // in view.
            let font = w::font(type_size::BODY, Weight::Regular);
            let mut shown: &str = &self.text;
            while shown.len() > 1
                && painter
                    .layout_no_wrap(shown.to_owned(), font.clone(), theme.ink)
                    .size()
                    .x
                    > width
            {
                let mut next = 1;
                while !shown.is_char_boundary(next) {
                    next += 1;
                }
                shown = &shown[next..];
            }
            let drawn = w::text(
                painter,
                baseline,
                Align2::LEFT_CENTER,
                shown,
                font,
                frame.c(theme.ink),
            );
            painter.rect_filled(
                Rect::from_min_size(
                    Pos2::new(drawn.right() + 2.0, baseline.y - 9.0),
                    Vec2::new(1.5, 18.0),
                ),
                0.0,
                frame.c(theme.ink),
            );
        }
    }

    fn draw_pane(
        &self,
        frame: &Frame<'_>,
        painter: &eframe::egui::Painter,
        pane: Rect,
        status: &Status,
        springs: &mut Springs,
        hits: &mut Vec<Hit>,
    ) {
        let theme = frame.theme;
        let shot = Self::shot_rect(pane);
        painter.rect_filled(shot, ROW_RADIUS, frame.c(theme.tile));
        let Some(Item::Reference(id)) = self.focused() else {
            w::text(
                painter,
                shot.center(),
                Align2::CENTER_CENTER,
                "Choose a reference",
                w::font(type_size::BODY, Weight::Regular),
                frame.c(theme.low),
            );
            return;
        };
        let Some((scope, entry)) = self.references.find(id) else {
            return;
        };
        let open_here = status.reference == Some(id) && status.window != 0;
        if !open_here {
            let words = if status.busy {
                "Opening\u{2026}"
            } else {
                "Enter opens it over the game"
            };
            w::text(
                painter,
                shot.center(),
                Align2::CENTER_CENTER,
                words,
                w::font(type_size::BODY, Weight::Regular),
                frame.c(theme.low),
            );
        }
        let mut y = shot.bottom() + 20.0;
        w::text_elided(
            painter,
            Pos2::new(pane.left(), y),
            pane.width(),
            &entry.name,
            w::font(type_size::TITLE, Weight::Semibold),
            frame.c(theme.ink),
        );
        y += 22.0;
        let state = match (open_here, status.mode) {
            (false, _) => "Not open",
            (true, Mode::Hidden) => "Open, out of sight",
            (true, mode) => mode.title(),
        };
        let whose = match scope {
            Scope::Global => "Every game",
            Scope::Game(_) => "This game",
        };
        w::text(
            painter,
            Pos2::new(pane.left(), y),
            Align2::LEFT_CENTER,
            &format!("{whose} \u{b7} {state}"),
            w::font(type_size::SMALL, Weight::Regular),
            frame.c(theme.mid),
        );
        y += 18.0;
        let placement = entry.placement;
        let pinned = status.mode == Mode::Pinned && status.reference == Some(id);
        for (index, row) in PaneRow::ALL.into_iter().enumerate() {
            let (name, value) = match row {
                PaneRow::Corner => ("Pin corner", placement.corner.title().to_owned()),
                PaneRow::Size => ("Pin size", placement.size.title().to_owned()),
                PaneRow::Opacity => ("Pin opacity", format!("{} %", placement.opacity)),
                PaneRow::Pin => (
                    if pinned {
                        "Take the pin away"
                    } else {
                        "Pin over the game"
                    },
                    String::new(),
                ),
                PaneRow::Interact => ("Interact", String::new()),
            };
            let rect = Rect::from_min_size(
                Pos2::new(pane.left(), y),
                Vec2::new(pane.width(), PANE_ROW - 4.0),
            );
            let focused = self.pane == Some(index);
            let f = springs.value(
                w::key("peek-pane", index),
                if focused { 1.0 } else { 0.0 },
                frame.dt,
            );
            painter.rect_filled(
                rect,
                ROW_RADIUS,
                frame.c(lerp_color(theme.raised, theme.selected, f)),
            );
            row_edge(painter, frame, rect, f);
            w::text(
                painter,
                Pos2::new(rect.left() + 12.0, rect.center().y),
                Align2::LEFT_CENTER,
                name,
                w::font(type_size::BODY, Weight::Semibold),
                frame.c(lerp_color(theme.mid, theme.ink, f)),
            );
            if !value.is_empty() {
                w::text(
                    painter,
                    Pos2::new(rect.right() - 12.0, rect.center().y),
                    Align2::RIGHT_CENTER,
                    &value,
                    w::font(type_size::BODY, Weight::Regular),
                    frame.c(theme.ink),
                );
            }
            hits.push(Hit {
                rect,
                target: Target::Item(PANE_ITEM + index),
            });
            y += PANE_ROW;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_references() -> PeekUi {
        let mut ui = PeekUi::default();
        ui.game = Some(("steam:1".to_owned(), "Game".to_owned()));
        ui.brave = BraveState {
            installed: true,
            running: true,
        };
        ui.references
            .add(
                &Scope::Game("steam:1".to_owned()),
                "Map",
                "https://example.com/map",
            )
            .unwrap();
        ui.references
            .add(&Scope::Global, "Wiki", "https://example.com/wiki")
            .unwrap();
        ui
    }

    #[test]
    fn the_games_references_come_first_then_every_games_then_the_add_rows() {
        let mut ui = with_references();
        let items = ui.items();
        assert!(matches!(items[0], Item::Reference(_)));
        assert!(matches!(items[1], Item::Reference(_)));
        assert_eq!(items[2], Item::Add(Scope::Game("steam:1".to_owned())));
        assert_eq!(items[3], Item::Add(Scope::Global));
        assert_eq!(items.len(), 4);
        ui.brave.running = false;
        assert_eq!(ui.items().last(), Some(&Item::Brave));
    }

    #[test]
    fn removing_takes_two_presses_and_moving_away_cancels() {
        let dir = std::env::temp_dir().join(format!("tiddy-peek-ui-{}", std::process::id()));
        let mut ui = with_references();
        assert_eq!(ui.act(Nav::Menu, &dir, 0), After::Nothing);
        assert!(ui.removing.is_some());
        ui.act(Nav::Down, &dir, 0);
        assert!(ui.removing.is_none());
        ui.act(Nav::Up, &dir, 0);
        ui.act(Nav::Menu, &dir, 0);
        assert!(matches!(ui.act(Nav::Menu, &dir, 0), After::Say(_)));
        assert_eq!(ui.references.count(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn adding_asks_for_the_address_then_the_name() {
        let dir = std::env::temp_dir().join(format!("tiddy-peek-add-{}", std::process::id()));
        let mut ui = with_references();
        ui.focus = 3;
        ui.act(Nav::Accept, &dir, 0);
        assert_eq!(ui.editing, Some(Editing::Address(Scope::Global)));
        ui.type_text("ftp://nope", false);
        assert!(matches!(ui.act(Nav::Accept, &dir, 0), After::Say(_)));
        assert_eq!(ui.editing, Some(Editing::Address(Scope::Global)));
        ui.text.clear();
        ui.type_text("https://example.com/build", false);
        ui.act(Nav::Accept, &dir, 0);
        assert!(matches!(ui.editing, Some(Editing::Name { .. })));
        ui.act(Nav::Accept, &dir, 0);
        assert_eq!(ui.editing, None);
        assert_eq!(ui.references.count(), 3);
        let Some(Item::Reference(id)) = ui.focused() else {
            panic!("the new reference has the focus");
        };
        assert_eq!(ui.references.find(id).unwrap().1.name, "example.com");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn only_an_open_field_takes_a_paste() {
        let mut ui = with_references();
        assert_eq!(ui.field_limit(), None);
        ui.type_text("https://example.com", false);
        assert!(ui.text.is_empty());
        ui.editing = Some(Editing::Address(Scope::Global));
        assert_eq!(ui.field_limit(), Some(store::MAX_ADDRESS));
        ui.editing = Some(Editing::Rename(1));
        assert_eq!(ui.field_limit(), Some(NAME_LIMIT));
    }
}
