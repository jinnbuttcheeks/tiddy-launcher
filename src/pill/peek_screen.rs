//! The Peek tab: a slim strip of the web references kept for the game in
//! front and for every game, and under it the chosen reference itself, as
//! the window of Peek's browser placed exactly where Tiddy leaves a hole in
//! its own. The owner uses the page directly; Tiddy draws no web content.

use std::path::Path;
use std::time::Duration;

use eframe::egui::{Align2, Color32, Pos2, Rect, Stroke, StrokeKind, Vec2};

use super::hit::{Hit, Target};
use super::panel::{Frame, ROW_RADIUS, lerp_color, row_edge};
use crate::model::Game;
use crate::pad::Nav;
use crate::peek::dock::{self, Placed, Step, View};
use crate::peek::games::{self, GameMatch};
use crate::peek::keys::Action;
use crate::peek::service::{Command, Service, Status};
use crate::peek::store::{self, Placement, References, Scope};
use crate::peek::{browser, window};
use crate::settings::Settings;
use crate::ui::theme::type_size;
use crate::ui::widgets::{self as w, Springs, Weight};

/// The height of an entry of the strip.
const CHIP: f32 = 30.0;
/// The space between two entries of the strip.
const CHIP_GAP: f32 = 6.0;
/// The widest a reference's name is shown in the strip.
const TAB_WIDEST: f32 = 220.0;
/// The most characters a reference's name field holds.
const NAME_LIMIT: usize = 60;
/// How long the interface waits for the page to be moved into place or put
/// away before going on without it.
const PLACE_WAIT: Duration = Duration::from_millis(150);

/// What a reference's menu in the strip offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuAction {
    Rename,
    Left,
    Right,
    Default,
    Corner,
    Size,
    Opacity,
    Remove,
    Done,
}

impl MenuAction {
    pub const ALL: [MenuAction; 9] = [
        MenuAction::Rename,
        MenuAction::Left,
        MenuAction::Right,
        MenuAction::Default,
        MenuAction::Corner,
        MenuAction::Size,
        MenuAction::Opacity,
        MenuAction::Remove,
        MenuAction::Done,
    ];
}

/// Something on the Peek tab the focus can be on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    /// A reference's tab in the strip.
    Reference(u64),
    /// Adds a reference.
    Add,
    /// Gives the page the keyboard, while the game still has it.
    Type,
    /// Pins the reference over the game, or takes the pin away.
    Pin,
    /// While adding: whether the new reference is for the game in front or
    /// for every game.
    Scope,
    /// An action of the open menu.
    Menu(MenuAction),
    /// The button in the page's place: add the first reference, or open a
    /// page the owner closed again.
    Content,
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

/// What the tab asks the rest of Tiddy to do after an action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum After {
    Nothing,
    /// A line for the owner.
    Say(String),
    /// Close the panel and hand the keyboard back.
    Close,
}

/// The Peek tab's state, and Peek's thread while Peek is on.
#[derive(Default)]
pub struct PeekUi {
    service: Option<Service>,
    pub references: References,
    /// The reference the tab shows.
    pub current: Option<u64>,
    /// The entry with the focus, by position.
    pub focus: usize,
    /// The reference whose menu the strip shows instead of the tabs.
    pub menu: Option<u64>,
    /// One more Remove removes the reference whose menu is open.
    pub removing: bool,
    pub editing: Option<Editing>,
    pub text: String,
    /// The game in front when the panel opened: its Library id and name.
    pub game: Option<(String, String)>,
    /// The game whose own choice of reference was last put first.
    chosen_for: Option<String>,
    /// Whether Windows has the web engine pages need, as last checked.
    pub installed: bool,
    /// The game, not Tiddy or the page, has the keyboard while the page is
    /// shown, so the strip offers Type.
    pub offer_typing: bool,
    /// The owner asked for a page that stopped to be opened again.
    reopen: bool,
    /// What Peek's thread was last asked to show.
    sent: Option<Placed>,
    /// The last of the thread's messages already shown.
    seen: u64,
    /// The last press of the Peek shortcut already acted on.
    seen_opens: u64,
}

/// The chords for the two shortcuts as the settings give them.
pub fn chords(settings: &Settings) -> Vec<(Action, String)> {
    vec![
        (Action::Open, settings.peek_quick_hotkey.clone()),
        (Action::Pin, settings.peek_pin_hotkey.clone()),
    ]
}

/// The setting that holds `action`'s chord.
pub fn chord_mut(settings: &mut Settings, action: Action) -> &mut String {
    match action {
        Action::Open => &mut settings.peek_quick_hotkey,
        Action::Pin => &mut settings.peek_pin_hotkey,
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

/// The longest end of `text` that `fits`, and at least its last character.
/// Asks only a few times, however long the text is.
fn longest_end(text: &str, fits: impl Fn(&str) -> bool) -> &str {
    let starts: Vec<usize> = text.char_indices().map(|(at, _)| at).collect();
    let cut = starts.partition_point(|&at| !fits(&text[at..]));
    let at = starts
        .get(cut)
        .or(starts.last())
        .copied()
        .unwrap_or_default();
    &text[at..]
}

/// Whether the pointer counts as on the panel: on Tiddy's own part of it,
/// or on the page shown in it.
pub fn pointer_on_panel(on_tiddy: bool, page_shown: bool, on_page: bool) -> bool {
    on_tiddy || (page_shown && on_page)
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
        self.installed = browser::available();
        let Some(service) = Service::start(ctx.clone(), own, data_dir.to_path_buf()) else {
            return false;
        };
        service.send(keys_command(settings));
        service.send(Command::References(self.references.clone()));
        service.send(Command::Games(
            all_games.iter().map(GameMatch::of).collect(),
        ));
        // The new thread counts from the start again.
        self.seen = 0;
        self.seen_opens = 0;
        self.service = Some(service);
        true
    }

    /// Ends the browser, lets go of the shortcuts and ends the thread.
    pub fn stop(&mut self) {
        self.editing = None;
        self.menu = None;
        self.sent = None;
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

    /// True once for each press of the Peek shortcut.
    pub fn take_open_request(&mut self) -> bool {
        let opens = self.status().opens;
        if opens > self.seen_opens {
            self.seen_opens = opens;
            return true;
        }
        false
    }

    fn save(&self, data_dir: &Path) -> Option<String> {
        self.send(Command::References(self.references.clone()));
        store::save(data_dir, &self.references)
            .err()
            .map(|error| format!("Peek's references could not be saved: {error}"))
    }

    // ----- the page ------------------------------------------------------------

    /// Brings the page in line with `view`: shows it, moves it or puts it
    /// away. `return_to` gets the keyboard back if the page had it when it
    /// is put away. Waits briefly for the page to be in place, unless its
    /// window still has to be opened.
    pub fn sync(&mut self, mut view: View, return_to: isize) {
        if self.service.is_none() {
            self.sent = None;
            return;
        }
        let status = self.status();
        if status.closed.is_none() || status.closed != view.reference {
            self.reopen = false;
        }
        view.closed = view.closed && !self.reopen;
        let want = dock::wanted(view);
        match dock::step(self.sent, want) {
            Step::Nothing => {}
            Step::Show(placed) => {
                let open = status.window != 0 && status.reference == Some(placed.reference);
                let command = Command::Show {
                    id: placed.reference,
                    page: placed.page,
                };
                if open {
                    if let Some(service) = &self.service {
                        service.send_and_wait(command, PLACE_WAIT);
                    }
                } else {
                    self.send(command);
                }
                self.sent = Some(placed);
            }
            Step::Park => self.park(return_to),
        }
    }

    /// Puts the page away at once, if it was asked for.
    pub fn park(&mut self, return_to: isize) {
        if self.sent.take().is_some()
            && let Some(service) = &self.service
        {
            service.send_and_wait(Command::Park { return_to }, PLACE_WAIT);
        }
    }

    /// The page's rectangle on the desktop where Tiddy should leave a hole
    /// for it: only once Peek's thread has put the page there.
    pub fn hole(&self) -> Option<window::Rect> {
        let sent = self.sent?;
        (self.status().docked == Some(sent.page)).then_some(sent.page)
    }

    /// True when the pointer is on the page shown in the panel.
    pub fn pointer_on_page(&self) -> bool {
        let Some(page) = self.hole() else {
            return false;
        };
        let mut point = windows::Win32::Foundation::POINT::default();
        // SAFETY: a local the call writes to.
        unsafe { windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut point) }.is_ok()
            && dock::over(page, point.x, point.y)
    }

    /// Whether the panel stays open although Tiddy lost the keyboard: the
    /// page in it, or a menu of the page, has it.
    pub fn keeps_panel_open(&self) -> bool {
        let status = self.status();
        status.docked.is_some()
            && status.window != 0
            && window::front_as(status.window) == status.window
    }

    // ----- what the tab lists ----------------------------------------------------

    /// Reads which game is in front and whether pages can be shown, and
    /// chooses the reference to show. Called when the tab is shown, not on
    /// every frame.
    pub fn refresh(&mut self, front: isize, all_games: &[Game], profiles: &crate::profiles::Profiles) {
        let matches: Vec<GameMatch> = all_games.iter().map(GameMatch::of).collect();
        let program = window::program_of(window::process_id(front));
        self.game = games::game_for(&matches, &program).and_then(|found| {
            all_games
                .iter()
                .find(|game| game.id == found.id)
                .map(|game| (game.id.clone(), game.name.clone()))
        });
        self.installed = browser::available();
        self.choose_for_game(profiles);
        self.choose_current();
        self.focus = self
            .entries()
            .iter()
            .position(|entry| Some(entry) == self.current.map(Entry::Reference).as_ref())
            .unwrap_or(0);
    }

    fn game_id(&self) -> Option<&str> {
        self.game.as_ref().map(|(id, _)| id.as_str())
    }

    /// The references in the strip, in order: the game's, then every
    /// game's.
    pub fn shown(&self) -> Vec<u64> {
        self.references
            .shown_for(self.game_id())
            .into_iter()
            .map(|(_, entry)| entry.id)
            .collect()
    }

    /// Shows one reference on the tab, as choosing it in the strip does.
    pub fn show(&mut self, id: u64) {
        if let Some(index) = self.entries().iter().position(|entry| *entry == Entry::Reference(id)) {
            self.click(index, Path::new(""));
        }
    }

    /// Shows the reference the owner chose for the game in front, once each
    /// time another game comes to the front, so that a page chosen by hand
    /// during the game stays.
    fn choose_for_game(&mut self, profiles: &crate::profiles::Profiles) {
        let game = self.game_id().map(str::to_owned);
        if game == self.chosen_for {
            return;
        }
        let chosen = game
            .as_deref()
            .and_then(|game| profiles.get(game))
            .and_then(|profile| profile.reference)
            .filter(|id| self.shown().contains(id));
        if chosen.is_some() {
            self.current = chosen;
        }
        self.chosen_for = game;
    }

    /// Keeps the reference shown if it is still listed; otherwise the one
    /// whose window is open, the default for the game, or the first.
    fn choose_current(&mut self) {
        let shown = self.shown();
        if self.current.is_some_and(|id| shown.contains(&id)) {
            return;
        }
        let open = self.status().reference.filter(|id| shown.contains(id));
        self.current = open
            .or_else(|| {
                self.references
                    .default_for(self.game_id())
                    .map(|entry| entry.id)
            })
            .filter(|id| shown.contains(id))
            .or_else(|| shown.first().copied());
    }

    /// Everything the focus can be on, in order.
    pub fn entries(&self) -> Vec<Entry> {
        if self.editing.is_some() {
            return if self.game.is_some() && !matches!(self.editing, Some(Editing::Rename(_))) {
                vec![Entry::Scope]
            } else {
                Vec::new()
            };
        }
        if self.menu.is_some() {
            return MenuAction::ALL.into_iter().map(Entry::Menu).collect();
        }
        let mut entries: Vec<Entry> = self.shown().into_iter().map(Entry::Reference).collect();
        entries.push(Entry::Add);
        if self.offer_typing {
            entries.push(Entry::Type);
        }
        if self.current.is_some() {
            entries.push(Entry::Pin);
        }
        if self.content_button().is_some() {
            entries.push(Entry::Content);
        }
        entries
    }

    pub fn focused(&self) -> Option<Entry> {
        self.entries().get(self.focus).cloned()
    }

    /// The pointer took the focus to entry `index`.
    pub fn focus_on(&mut self, index: usize) {
        if index < self.entries().len() {
            if index != self.focus
                && !matches!(
                    self.entries().get(index),
                    Some(Entry::Menu(MenuAction::Remove))
                )
            {
                self.removing = false;
            }
            self.focus = index;
        }
    }

    /// What the button in the page's place says, when there is one.
    fn content_button(&self) -> Option<&'static str> {
        if self.shown().is_empty() {
            return self.installed.then_some("Add a reference");
        }
        let status = self.status();
        (self.current.is_some() && status.closed == self.current && !self.reopen)
            .then_some("Open it again")
    }

    // ----- acting --------------------------------------------------------------

    /// One step or action.
    pub fn act(&mut self, nav: Nav, data_dir: &Path) -> After {
        if self.editing.is_some() {
            return match nav {
                Nav::Accept => self.finish_editing(data_dir),
                Nav::Back => {
                    self.editing = None;
                    self.text.clear();
                    self.focus = 0;
                    After::Nothing
                }
                Nav::Hide => {
                    self.switch_scope();
                    After::Nothing
                }
                _ => After::Nothing,
            };
        }
        let entries = self.entries();
        let focused = entries.get(self.focus).cloned();
        match (nav, focused) {
            (Nav::Left | Nav::Up, _) => {
                self.focus = self.focus.saturating_sub(1);
                self.keep_removing_only_on_remove();
            }
            (Nav::Right | Nav::Down, _) => {
                self.focus = (self.focus + 1).min(entries.len().saturating_sub(1));
                self.keep_removing_only_on_remove();
            }
            (Nav::Back, _) if self.menu.is_some() => self.close_menu(),
            (Nav::Back, _) => return After::Close,
            (Nav::Accept, Some(entry)) => return self.activate(entry, data_dir),
            (Nav::Menu, Some(Entry::Reference(id))) => {
                self.open_menu(id);
                self.focus = MenuAction::ALL
                    .iter()
                    .position(|action| *action == MenuAction::Remove)
                    .unwrap_or(0);
                self.removing = true;
            }
            (Nav::Menu, Some(Entry::Menu(MenuAction::Remove))) => {
                return self.activate(Entry::Menu(MenuAction::Remove), data_dir);
            }
            (Nav::Menu, Some(Entry::Menu(_))) => self.close_menu(),
            (Nav::Hide, Some(Entry::Reference(id))) => self.start_rename(id),
            (Nav::Cover, Some(Entry::Reference(id))) => return self.toggle_default(id, data_dir),
            _ => {}
        }
        After::Nothing
    }

    /// A click on entry `index`. While a field is open the only entry is
    /// the scope chip, which a click switches without closing the field.
    pub fn click(&mut self, index: usize, data_dir: &Path) -> After {
        self.focus_on(index);
        if self.editing.is_some() {
            if self.focused() == Some(Entry::Scope) {
                self.switch_scope();
            }
            return After::Nothing;
        }
        self.act(Nav::Accept, data_dir)
    }

    fn keep_removing_only_on_remove(&mut self) {
        if self.focused() != Some(Entry::Menu(MenuAction::Remove)) {
            self.removing = false;
        }
    }

    fn activate(&mut self, entry: Entry, data_dir: &Path) -> After {
        match entry {
            Entry::Reference(id) => {
                if self.current == Some(id) && self.status().closed == Some(id) {
                    self.reopen = true;
                }
                if self.current == Some(id) && self.hole().is_some() {
                    // The tab that is already showing leads back to its
                    // saved page.
                    self.send(Command::Home);
                }
                self.current = Some(id);
            }
            Entry::Add => {
                self.editing = Some(Editing::Address(Scope::Global));
                self.text.clear();
                self.focus = 0;
            }
            Entry::Type => self.send(Command::Keyboard),
            Entry::Pin => self.send(Command::Pin {
                id: self.current,
                game: self.game_id().map(str::to_owned),
            }),
            Entry::Scope => self.switch_scope(),
            Entry::Content => {
                if self.shown().is_empty() {
                    return self.activate(Entry::Add, data_dir);
                }
                self.reopen = true;
            }
            Entry::Menu(action) => return self.menu_action(action, data_dir),
        }
        After::Nothing
    }

    fn open_menu(&mut self, id: u64) {
        self.menu = Some(id);
        self.removing = false;
        self.focus = 0;
    }

    fn close_menu(&mut self) {
        let id = self.menu.take();
        self.removing = false;
        self.focus = id
            .and_then(|id| {
                self.entries()
                    .iter()
                    .position(|entry| *entry == Entry::Reference(id))
            })
            .unwrap_or(0);
    }

    fn menu_action(&mut self, action: MenuAction, data_dir: &Path) -> After {
        let Some(id) = self.menu else {
            return After::Nothing;
        };
        if action != MenuAction::Remove {
            self.removing = false;
        }
        match action {
            MenuAction::Rename => {
                self.menu = None;
                self.start_rename(id);
            }
            MenuAction::Left | MenuAction::Right => {
                let step = if action == MenuAction::Left { -1 } else { 1 };
                if self.references.move_by(id, step).is_some()
                    && let Some(problem) = self.save(data_dir)
                {
                    return After::Say(problem);
                }
            }
            MenuAction::Default => return self.toggle_default(id, data_dir),
            MenuAction::Corner | MenuAction::Size | MenuAction::Opacity => {
                let Some(placement) = self.references.find(id).map(|(_, entry)| entry.placement)
                else {
                    return After::Nothing;
                };
                let changed = match action {
                    MenuAction::Corner => placement.next_corner(),
                    MenuAction::Size => placement.next_size(),
                    _ => placement.next_opacity(),
                };
                return self.set_placement(id, changed, data_dir);
            }
            MenuAction::Remove => {
                if !self.removing {
                    self.removing = true;
                    return After::Nothing;
                }
                self.removing = false;
                self.menu = None;
                self.references.remove(id);
                self.send(Command::Removed { id });
                if self.current == Some(id) {
                    self.current = None;
                    self.choose_current();
                }
                self.focus = 0;
                return self
                    .save(data_dir)
                    .map_or(After::Say("Reference removed".to_owned()), After::Say);
            }
            MenuAction::Done => self.close_menu(),
        }
        After::Nothing
    }

    fn start_rename(&mut self, id: u64) {
        self.text = self
            .references
            .find(id)
            .map(|(_, entry)| entry.name.clone())
            .unwrap_or_default();
        self.editing = Some(Editing::Rename(id));
        self.focus = 0;
    }

    fn toggle_default(&mut self, id: u64, data_dir: &Path) -> After {
        let on = self.references.toggle_default(id);
        if let Some(problem) = self.save(data_dir) {
            return After::Say(problem);
        }
        After::Say(
            if on == Some(true) {
                "Set as the default"
            } else {
                "No longer the default"
            }
            .to_owned(),
        )
    }

    fn switch_scope(&mut self) {
        let game = self.game_id().map(str::to_owned);
        let flip = |scope: &Scope| match (scope, &game) {
            (Scope::Global, Some(id)) => Scope::Game(id.clone()),
            _ => Scope::Global,
        };
        match &mut self.editing {
            Some(Editing::Address(scope)) => *scope = flip(scope),
            Some(Editing::Name { scope, .. }) => *scope = flip(scope),
            _ => {}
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
                        self.current = Some(id);
                        self.focus = self
                            .entries()
                            .iter()
                            .position(|entry| *entry == Entry::Reference(id))
                            .unwrap_or(0);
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
                self.focus = self
                    .entries()
                    .iter()
                    .position(|entry| *entry == Entry::Reference(id))
                    .unwrap_or(0);
                self.save(data_dir).map_or(After::Nothing, After::Say)
            }
            None => After::Nothing,
        }
    }

    // ----- the footer's keys, for the hint line ----------------------------------

    /// What the keys do here, as `(controller, keyboard, does)`.
    pub fn hints(&self) -> Vec<(&'static str, &'static str, &'static str)> {
        if let Some(editing) = &self.editing {
            let accept = match editing {
                Editing::Address(_) => "Next",
                _ => "Save",
            };
            let mut hints = vec![
                ("A", "Enter", accept),
                ("B", "Esc", "Cancel"),
                ("", "Ctrl+V", "Paste"),
            ];
            if self.game.is_some() && !matches!(editing, Editing::Rename(_)) {
                hints.push(("X", "F2", "Which games"));
            }
            return hints;
        }
        if self.menu.is_some() {
            return if self.removing {
                vec![("\u{2261}", "Del", "Remove for good"), ("B", "Esc", "Keep")]
            } else {
                vec![("A", "Enter", "Choose"), ("B", "Esc", "Back")]
            };
        }
        match self.focused() {
            Some(Entry::Reference(_)) => vec![
                ("A", "Enter", "Show"),
                ("\u{2261}", "Del", "Remove"),
                ("X", "F2", "Rename"),
                ("R3", "F4", "Default"),
                ("B", "Esc", "Close"),
            ],
            _ => vec![("A", "Enter", "Choose"), ("B", "Esc", "Close")],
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
        format!(
            "peek_running={}\npeek_pinned={}\npeek_window={}\npeek_reference={:?}\npeek_current={:?}\npeek_title={}\npeek_opening={:?}\npeek_return={:?}\npeek_keys={}\npeek_entries={}\npeek_focus={:?}\npeek_menu={:?}\npeek_editing={:?}\npeek_text={}\npeek_game={:?}\npeek_sent={:?}\npeek_docked={:?}\npeek_hole={:?}\npeek_over_page={}\npeek_page_keyboard={}\npeek_offer_typing={}\npeek_closed={:?}\n",
            self.running(),
            status.pinned,
            status.window,
            status.reference,
            self.current,
            status.title,
            status.opening,
            status.last_return,
            keys.join(", "),
            self.entries().len(),
            self.focused(),
            self.menu,
            self.editing,
            self.text,
            self.game,
            self.sent.map(|sent| sent.page),
            status.docked,
            self.hole(),
            status.over_page,
            status.page_keyboard,
            self.offer_typing,
            status.closed,
        )
    }

    // ----- drawing -------------------------------------------------------------

    /// Draws the tab inside the open `card`, with the page's place at
    /// `page` (both in window points). `message` is a line for the owner,
    /// shown in the strip.
    pub fn draw(
        &mut self,
        frame: &Frame<'_>,
        card: Rect,
        page: Rect,
        message: Option<&str>,
        springs: &mut Springs,
        hits: &mut Vec<Hit>,
    ) {
        let painter = frame.ui.painter().with_clip_rect(card);
        let status = self.status();
        let strip = Rect::from_min_max(
            Pos2::new(
                page.left() + 12.0,
                card.top() + crate::ui::theme::size::HEADER,
            ),
            Pos2::new(page.right(), page.top()),
        );
        self.draw_page_place(frame, &painter, page, &status, hits);
        self.draw_strip(frame, &painter, strip, message, &status, springs, hits);
    }

    /// The page's place: the page itself shows through a hole once Peek's
    /// thread has put it there; until then, and when there is no page, this
    /// says why.
    fn draw_page_place(
        &self,
        frame: &Frame<'_>,
        painter: &eframe::egui::Painter,
        page: Rect,
        status: &Status,
        hits: &mut Vec<Hit>,
    ) {
        let theme = frame.theme;
        painter.rect_filled(page, 10.0, frame.c(theme.tile));
        if self.hole().is_some() {
            return;
        }
        let centre = page.center();
        let name = self
            .current
            .and_then(|id| self.references.find(id))
            .map(|(_, entry)| entry.name.clone())
            .unwrap_or_default();
        let (title, line) = if !self.installed {
            (
                "Pages cannot be shown".to_owned(),
                "Peek needs Microsoft Edge WebView2, which is missing from this PC.".to_owned(),
            )
        } else if self.shown().is_empty() {
            (
                "No references yet".to_owned(),
                "Save a guide, wiki or map and it opens right here in this panel.".to_owned(),
            )
        } else if status.opening.is_some() {
            (
                format!("Opening {name}\u{2026}"),
                "Starting the browser.".to_owned(),
            )
        } else if status.closed == self.current && !self.reopen {
            (
                format!("{name} stopped"),
                "The browser stopped while showing it.".to_owned(),
            )
        } else {
            (String::new(), String::new())
        };
        if !title.is_empty() {
            w::text(
                painter,
                centre - Vec2::new(0.0, 34.0),
                Align2::CENTER_CENTER,
                &title,
                w::font(type_size::TITLE, Weight::Semibold),
                frame.c(theme.ink),
            );
            w::text(
                painter,
                centre - Vec2::new(0.0, 8.0),
                Align2::CENTER_CENTER,
                &line,
                w::font(type_size::BODY, Weight::Regular),
                frame.c(theme.mid),
            );
        }
        if let Some(words) = self.content_button() {
            let index = self
                .entries()
                .iter()
                .position(|entry| *entry == Entry::Content);
            let galley = painter.layout_no_wrap(
                words.to_owned(),
                w::font(type_size::BODY, Weight::Semibold),
                theme.ink,
            );
            let button = Rect::from_center_size(
                centre + Vec2::new(0.0, 34.0),
                Vec2::new(galley.size().x + 40.0, 38.0),
            );
            let focused = index.is_some_and(|index| index == self.focus);
            painter.rect_filled(
                button,
                ROW_RADIUS,
                frame.c(if focused {
                    frame.accent
                } else {
                    theme.selected
                }),
            );
            w::text(
                painter,
                button.center(),
                Align2::CENTER_CENTER,
                words,
                w::font(type_size::BODY, Weight::Semibold),
                frame.c(if focused {
                    contrast_ink(frame.accent)
                } else {
                    theme.ink
                }),
            );
            if let Some(index) = index {
                hits.push(Hit {
                    rect: button,
                    target: Target::Item(index),
                });
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_strip(
        &self,
        frame: &Frame<'_>,
        painter: &eframe::egui::Painter,
        strip: Rect,
        message: Option<&str>,
        status: &Status,
        springs: &mut Springs,
        hits: &mut Vec<Hit>,
    ) {
        let theme = frame.theme;
        let y = strip.center().y;
        let entries = self.entries();
        let mut left = strip.left();
        let mut right = strip.right();

        // A chip: its words, whether it is the one shown, its place in the
        // entries. Drawn from the left, or from the right when `from_right`.
        let mut chip = |words: &str,
                        widest: f32,
                        current: bool,
                        marked: bool,
                        entry: Option<usize>,
                        from_right: bool,
                        left: &mut f32,
                        right: &mut f32| {
            let font = w::font(type_size::SMALL, Weight::Semibold);
            let width = painter
                .layout_no_wrap(words.to_owned(), font.clone(), theme.ink)
                .size()
                .x
                .min(widest)
                + if marked { 34.0 } else { 24.0 };
            let x = if from_right { *right - width } else { *left };
            if !from_right && x + width > *right {
                return;
            }
            let rect = Rect::from_min_size(Pos2::new(x, y - CHIP / 2.0), Vec2::new(width, CHIP));
            let focused = entry.is_some_and(|index| index == self.focus);
            let f = springs.value(
                w::key("peek-chip", entry.unwrap_or(usize::MAX - 1)),
                if focused { 1.0 } else { 0.0 },
                frame.dt,
            );
            let ground = if current {
                theme.selected
            } else {
                theme.raised
            };
            painter.rect_filled(
                rect,
                CHIP / 2.0,
                frame.c(lerp_color(ground, theme.selected, f)),
            );
            row_edge(painter, frame, rect, f);
            if current {
                painter.line_segment(
                    [
                        Pos2::new(rect.left() + 12.0, rect.bottom() - 2.0),
                        Pos2::new(rect.right() - 12.0, rect.bottom() - 2.0),
                    ],
                    Stroke::new(2.0, frame.c(frame.accent)),
                );
            }
            let mut text_left = rect.left() + 12.0;
            if marked {
                painter.circle_filled(Pos2::new(text_left + 3.0, y), 3.0, frame.c(frame.accent));
                text_left += 10.0;
            }
            w::text_elided(
                painter,
                Pos2::new(text_left, y),
                widest,
                words,
                font,
                frame.c(if current || focused {
                    theme.ink
                } else {
                    theme.mid
                }),
            );
            if let Some(index) = entry {
                hits.push(Hit {
                    rect,
                    target: Target::Item(index),
                });
            }
            if from_right {
                *right = rect.left() - CHIP_GAP;
            } else {
                *left = rect.right() + CHIP_GAP;
            }
        };
        let at = |entry: &Entry| entries.iter().position(|other| other == entry);

        if let Some(editing) = &self.editing {
            self.draw_field(frame, painter, strip, editing);
            if let Some(index) = at(&Entry::Scope) {
                let words = match editing {
                    Editing::Address(Scope::Game(_))
                    | Editing::Name {
                        scope: Scope::Game(_),
                        ..
                    } => {
                        format!(
                            "Only for {}",
                            self.game.as_ref().map_or("this game", |(_, name)| name)
                        )
                    }
                    _ => "For every game".to_owned(),
                };
                chip(
                    &words,
                    TAB_WIDEST,
                    false,
                    false,
                    Some(index),
                    true,
                    &mut left,
                    &mut right,
                );
            }
            return;
        }

        if let Some(id) = self.menu {
            let name = self
                .references
                .find(id)
                .map(|(_, entry)| entry.name.clone())
                .unwrap_or_default();
            let font = w::font(type_size::SMALL, Weight::Semibold);
            let width = painter
                .layout_no_wrap(name.clone(), font.clone(), theme.ink)
                .size()
                .x
                .min(160.0);
            w::text_elided(
                painter,
                Pos2::new(left + 4.0, y),
                160.0,
                &name,
                font,
                frame.c(theme.ink),
            );
            left += width + 18.0;
            let placement = self
                .references
                .find(id)
                .map(|(_, entry)| entry.placement)
                .unwrap_or_default();
            let default = self
                .references
                .find(id)
                .is_some_and(|(_, entry)| entry.default);
            for (index, action) in MenuAction::ALL.into_iter().enumerate() {
                let words = match action {
                    MenuAction::Rename => "Rename".to_owned(),
                    MenuAction::Left => "\u{2190} Move".to_owned(),
                    MenuAction::Right => "Move \u{2192}".to_owned(),
                    MenuAction::Default if default => "Default \u{2713}".to_owned(),
                    MenuAction::Default => "Make default".to_owned(),
                    MenuAction::Corner => format!("Pin corner: {}", placement.corner.title()),
                    MenuAction::Size => format!("Pin size: {}", placement.size.title()),
                    MenuAction::Opacity => format!("Pin opacity: {} %", placement.opacity),
                    MenuAction::Remove if self.removing => "Press again to remove".to_owned(),
                    MenuAction::Remove => "Remove".to_owned(),
                    MenuAction::Done => "Done".to_owned(),
                };
                chip(
                    &words,
                    TAB_WIDEST,
                    false,
                    false,
                    Some(index),
                    false,
                    &mut left,
                    &mut right,
                );
            }
            return;
        }

        // The tabs from the left; Pin and Type from the right; a message
        // between them.
        if let Some(index) = at(&Entry::Pin) {
            let words = if status.pinned
                || (status.reference == self.current
                    && status.window != 0
                    && self.pinned_here(status))
            {
                "Pinned \u{2713}"
            } else {
                "Pin over game"
            };
            chip(
                words,
                TAB_WIDEST,
                false,
                false,
                Some(index),
                true,
                &mut left,
                &mut right,
            );
        }
        if let Some(index) = at(&Entry::Type) {
            chip(
                "Type in page",
                TAB_WIDEST,
                false,
                false,
                Some(index),
                true,
                &mut left,
                &mut right,
            );
        } else if status.page_keyboard {
            let drawn = w::text(
                painter,
                Pos2::new(right - 4.0, y),
                Align2::RIGHT_CENTER,
                "Typing in the page",
                w::font(type_size::SMALL, Weight::Regular),
                frame.c(theme.mid),
            );
            right = drawn.left() - 12.0;
        }
        let tabs: Vec<u64> = self.shown();
        let widest = if tabs.is_empty() {
            TAB_WIDEST
        } else {
            ((right - left - 60.0) / tabs.len() as f32 - CHIP_GAP - 34.0).clamp(60.0, TAB_WIDEST)
        };
        for id in tabs {
            let Some((_, entry)) = self.references.find(id) else {
                continue;
            };
            chip(
                &entry.name,
                widest,
                self.current == Some(id),
                entry.default,
                at(&Entry::Reference(id)),
                false,
                &mut left,
                &mut right,
            );
        }
        if let Some(index) = at(&Entry::Add) {
            chip(
                "+",
                20.0,
                false,
                false,
                Some(index),
                false,
                &mut left,
                &mut right,
            );
        }
        if let Some(message) = message
            && right - left > 60.0
        {
            w::text_elided(
                painter,
                Pos2::new(left + 8.0, y),
                right - left - 16.0,
                message,
                w::font(type_size::SMALL, Weight::Regular),
                frame.c(frame.accent),
            );
        }
    }

    /// Whether the pin is on for the reference shown: while the page is in
    /// the panel the pinned picture waits, so the status alone cannot say.
    fn pinned_here(&self, status: &Status) -> bool {
        status.pinned
    }

    fn draw_field(
        &self,
        frame: &Frame<'_>,
        painter: &eframe::egui::Painter,
        strip: Rect,
        editing: &Editing,
    ) {
        let theme = frame.theme;
        let (label, hint) = match editing {
            Editing::Address(_) => (
                "ADDRESS",
                "https://\u{2026} or file:///\u{2026}   Enter for next, Esc to cancel",
            ),
            Editing::Name { .. } => ("NAME", "Leave empty to use the site's name   Enter to save"),
            Editing::Rename(_) => ("NEW NAME", "Enter to save, Esc to cancel"),
        };
        let field = Rect::from_min_max(
            Pos2::new(strip.left(), strip.center().y - CHIP / 2.0),
            Pos2::new(strip.right() - 240.0, strip.center().y + CHIP / 2.0),
        );
        painter.rect_filled(field, CHIP / 2.0, frame.c(theme.raised));
        painter.rect_stroke(
            field,
            CHIP / 2.0,
            Stroke::new(1.5, frame.c(frame.accent)),
            StrokeKind::Inside,
        );
        let label_drawn = w::text(
            painter,
            Pos2::new(field.left() + 14.0, field.center().y),
            Align2::LEFT_CENTER,
            label,
            w::font(type_size::LABEL, Weight::Semibold),
            frame.c(frame.accent),
        );
        let left = label_drawn.right() + 10.0;
        let width = field.right() - 16.0 - left;
        let font = w::font(type_size::BODY, Weight::Regular);
        let baseline = Pos2::new(left, field.center().y);
        if self.text.is_empty() {
            w::text_elided(painter, baseline, width, hint, font, frame.c(theme.low));
            painter.rect_filled(
                Rect::from_min_size(Pos2::new(left, baseline.y - 8.0), Vec2::new(1.5, 16.0)),
                0.0,
                frame.c(theme.ink),
            );
            return;
        }
        // The end of a long address is what was just typed: it is kept in
        // view.
        let shown = longest_end(&self.text, |end| {
            painter
                .layout_no_wrap(end.to_owned(), font.clone(), theme.ink)
                .size()
                .x
                <= width
        });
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
                Pos2::new(drawn.right() + 2.0, baseline.y - 8.0),
                Vec2::new(1.5, 16.0),
            ),
            0.0,
            frame.c(theme.ink),
        );
    }
}

/// Ink that reads on `ground`: dark on a light colour, light on a dark one.
pub(super) fn contrast_ink(ground: Color32) -> Color32 {
    let light = 0.299 * f32::from(ground.r())
        + 0.587 * f32::from(ground.g())
        + 0.114 * f32::from(ground.b());
    if light > 150.0 {
        Color32::from_gray(16)
    } else {
        Color32::from_gray(245)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_end_of_a_long_address_is_found_with_a_few_looks() {
        let looks = std::cell::Cell::new(0);
        let fits = |end: &str| {
            looks.set(looks.get() + 1);
            end.chars().count() <= 40
        };
        let long = format!("https://example.com/{}", "\u{e9}a".repeat(1014));
        assert_eq!(longest_end(&long, fits).chars().count(), 40);
        assert!(long.ends_with(longest_end(&long, fits)));
        assert!(looks.get() < 40, "{}", looks.get());
        assert_eq!(longest_end("short", fits), "short");
        assert_eq!(longest_end("", fits), "");
        // Not even one fits: the last stays.
        assert_eq!(longest_end("ab\u{e9}", |_| false), "\u{e9}");
    }

    fn with_references() -> PeekUi {
        let mut ui = PeekUi {
            installed: true,
            game: Some(("steam:1".to_owned(), "Game".to_owned())),
            ..PeekUi::default()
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
        ui.choose_current();
        ui
    }

    fn temp(tag: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("tiddy-peek-{tag}-{}", std::process::id()))
    }

    #[test]
    fn the_games_references_come_first_then_every_games_then_add_and_pin() {
        let mut ui = with_references();
        let entries = ui.entries();
        let map = ui.shown()[0];
        assert_eq!(ui.references.find(map).unwrap().1.name, "Map");
        assert_eq!(entries[0], Entry::Reference(map));
        assert!(matches!(entries[1], Entry::Reference(_)));
        assert_eq!(&entries[2..], [Entry::Add, Entry::Pin]);
        // The game's default is what shows first.
        assert_eq!(ui.current, Some(map));
        // Type is offered only while the game keeps the keyboard.
        ui.offer_typing = true;
        assert_eq!(&ui.entries()[2..], [Entry::Add, Entry::Type, Entry::Pin]);
    }

    #[test]
    fn a_games_own_choice_is_shown_first_once() {
        let mut ui = with_references();
        let shown = ui.shown();
        let game = ui.game_id().unwrap().to_owned();
        let last = *shown.last().unwrap();
        let mut profiles = crate::profiles::Profiles::default();
        profiles.change(&game, |profile| profile.reference = Some(last));
        ui.current = Some(shown[0]);
        ui.choose_for_game(&profiles);
        assert_eq!(ui.current, Some(last));
        // Another page chosen during the game stays.
        ui.current = Some(shown[0]);
        ui.choose_for_game(&profiles);
        assert_eq!(ui.current, Some(shown[0]));
    }

    #[test]
    fn with_nothing_saved_the_tab_offers_to_add_one() {
        let mut ui = PeekUi {
            installed: true,
            ..PeekUi::default()
        };
        ui.choose_current();
        assert_eq!(ui.current, None);
        assert_eq!(ui.entries(), [Entry::Add, Entry::Content]);
        assert_eq!(ui.content_button(), Some("Add a reference"));
        ui.focus = 1;
        let dir = temp("empty");
        ui.act(Nav::Accept, &dir);
        assert_eq!(ui.editing, Some(Editing::Address(Scope::Global)));
        // Without the web engine there is nothing to add it to.
        let ui = PeekUi::default();
        assert_eq!(ui.content_button(), None);
    }

    #[test]
    fn choosing_a_tab_shows_that_reference() {
        let dir = temp("choose");
        let mut ui = with_references();
        let wiki = ui.shown()[1];
        ui.act(Nav::Right, &dir);
        assert_eq!(ui.focused(), Some(Entry::Reference(wiki)));
        ui.act(Nav::Accept, &dir);
        assert_eq!(ui.current, Some(wiki));
        // Esc closes the panel.
        assert_eq!(ui.act(Nav::Back, &dir), After::Close);
    }

    #[test]
    fn removing_takes_two_presses_and_moving_away_cancels() {
        let dir = temp("remove");
        let mut ui = with_references();
        let map = ui.shown()[0];
        ui.act(Nav::Menu, &dir);
        assert_eq!(ui.menu, Some(map));
        assert!(ui.removing);
        assert_eq!(ui.focused(), Some(Entry::Menu(MenuAction::Remove)));
        // Moving off Remove disarms it; coming back needs two presses again.
        ui.act(Nav::Left, &dir);
        assert!(!ui.removing);
        ui.act(Nav::Right, &dir);
        assert_eq!(ui.act(Nav::Accept, &dir), After::Nothing);
        assert!(ui.removing);
        assert!(matches!(ui.act(Nav::Accept, &dir), After::Say(_)));
        assert_eq!(ui.references.count(), 1);
        assert_eq!(ui.menu, None);
        // The shown reference went, so the next one shows.
        assert_eq!(ui.current, ui.shown().first().copied());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_menu_moves_renames_and_sets_the_default() {
        let dir = temp("menu");
        let mut ui = with_references();
        ui.game = None;
        ui.references
            .add(&Scope::Global, "Notes", "https://example.com/notes")
            .unwrap();
        let first = ui.shown()[0];
        ui.focus = 0;
        ui.act(Nav::Menu, &dir);
        ui.act(Nav::Back, &dir);
        assert_eq!(ui.menu, None);
        assert_eq!(ui.focused(), Some(Entry::Reference(first)));
        ui.menu = Some(first);
        ui.menu_action(MenuAction::Right, &dir);
        assert_eq!(ui.shown()[1], first);
        let before = ui.references.find(first).unwrap().1.placement;
        ui.menu_action(MenuAction::Opacity, &dir);
        assert_eq!(
            ui.references.find(first).unwrap().1.placement,
            before.next_opacity()
        );
        ui.menu_action(MenuAction::Rename, &dir);
        assert_eq!(ui.editing, Some(Editing::Rename(first)));
        ui.text.clear();
        ui.type_text("Atlas", false);
        ui.act(Nav::Accept, &dir);
        assert_eq!(ui.references.find(first).unwrap().1.name, "Atlas");
        assert_eq!(ui.focused(), Some(Entry::Reference(first)));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn adding_asks_for_the_address_then_the_name_and_shows_the_new_page() {
        let dir = temp("add");
        let mut ui = with_references();
        ui.focus = ui
            .entries()
            .iter()
            .position(|entry| *entry == Entry::Add)
            .unwrap();
        ui.act(Nav::Accept, &dir);
        assert_eq!(ui.editing, Some(Editing::Address(Scope::Global)));
        // F2 makes it this game's only.
        ui.act(Nav::Hide, &dir);
        assert_eq!(
            ui.editing,
            Some(Editing::Address(Scope::Game("steam:1".to_owned())))
        );
        ui.type_text("ftp://nope", false);
        assert!(matches!(ui.act(Nav::Accept, &dir), After::Say(_)));
        ui.text.clear();
        ui.type_text("https://example.com/build", false);
        ui.act(Nav::Accept, &dir);
        assert!(matches!(ui.editing, Some(Editing::Name { .. })));
        ui.act(Nav::Accept, &dir);
        assert_eq!(ui.editing, None);
        assert_eq!(ui.references.count(), 3);
        let Some(Entry::Reference(id)) = ui.focused() else {
            panic!("the new reference has the focus");
        };
        assert_eq!(ui.current, Some(id));
        let (scope, entry) = ui.references.find(id).unwrap();
        assert_eq!(entry.name, "example.com");
        assert_eq!(scope, Scope::Game("steam:1".to_owned()));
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

    #[test]
    fn the_page_counts_as_the_panel_only_while_it_is_shown() {
        assert!(pointer_on_panel(true, false, false));
        assert!(pointer_on_panel(false, true, true));
        assert!(!pointer_on_panel(false, false, true));
        assert!(!pointer_on_panel(false, true, false));
    }
}
