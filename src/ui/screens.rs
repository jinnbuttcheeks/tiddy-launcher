//! Which screen is showing, and the state of the screens other than Home.

use crate::model::Game;
use crate::power::PowerAction;

/// A top-level screen. The bumpers (or Tab) move between them in this order,
/// with a stop at the Power menu between the last and the first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Home,
    Library,
    Apps,
    /// The sound output in use, and every volume.
    Sound,
    /// The programs that run, what they use, and closing them. On the rail
    /// unless the owner turned it off.
    Tasks,
    /// Tiddy Peek's web references. On the rail only while Peek is on.
    Peek,
    /// Spotifast's own window. On the rail only while it is on this PC.
    Music,
    /// Desktop tidy-up and the taskbar switch.
    Desktop,
    /// The boot-time trimmer: what starts with Windows, and what is off.
    Optimize,
    /// How Tiddy looks, moves, opens and starts.
    Settings,
}

impl Screen {
    pub const ALL: [Screen; 10] = [
        Screen::Home,
        Screen::Library,
        Screen::Apps,
        Screen::Sound,
        Screen::Tasks,
        Screen::Music,
        Screen::Peek,
        Screen::Desktop,
        Screen::Optimize,
        Screen::Settings,
    ];

    /// The name shown on the screen's tab.
    pub fn title(self) -> &'static str {
        match self {
            Screen::Home => "Home",
            Screen::Library => "Library",
            Screen::Apps => "Apps",
            Screen::Sound => "Sound",
            Screen::Tasks => "Tasks",
            Screen::Peek => "Peek",
            Screen::Music => "Music",
            Screen::Desktop => "Desktop",
            Screen::Optimize => "Optimize",
            Screen::Settings => "Settings",
        }
    }

    fn index(self) -> usize {
        Self::ALL.iter().position(|s| *s == self).unwrap_or(0)
    }

    /// Whether the screen is always there. Whether the others are is for
    /// `Browse` to know.
    fn is_fixed(self) -> bool {
        !matches!(self, Screen::Tasks | Screen::Peek | Screen::Music)
    }

    /// The screen to the right, wrapping round to Home. Those that are not
    /// always there are passed over.
    pub fn next(self) -> Screen {
        let next = Self::ALL[(self.index() + 1) % Self::ALL.len()];
        if next.is_fixed() { next } else { next.next() }
    }

    /// The screen to the left, wrapping round to the last, passing over the
    /// same ones as `next`.
    pub fn previous(self) -> Screen {
        let previous = Self::ALL[(self.index() + Self::ALL.len() - 1) % Self::ALL.len()];
        if previous.is_fixed() { previous } else { previous.previous() }
    }

    /// The first screen.
    pub fn first() -> Screen {
        Self::ALL[0]
    }

    /// The last screen.
    pub fn last() -> Screen {
        Self::ALL[Self::ALL.len() - 1]
    }
}

/// Where a bumper (or Tab) press leads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bumper {
    /// To this screen, closing the Power menu if it is open.
    Go(Screen),
    /// To the Power menu, over the screen that is showing.
    OpenPower,
}

/// Focus and scroll position of one grid screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridState {
    pub focus: usize,
    /// Columns in the grid as last drawn; needed to move up and down.
    pub cols: usize,
    /// Where the grid wants to be scrolled to.
    pub scroll: f32,
    /// True while the mouse wheel has set the scroll. The grid then stays
    /// where the wheel put it instead of following the focused tile, until
    /// the keyboard or a controller moves the focus again.
    pub free: bool,
}

impl Default for GridState {
    fn default() -> Self {
        Self {
            focus: 0,
            cols: 1,
            scroll: 0.0,
            free: false,
        }
    }
}

/// One tile on the Library screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LibraryItem<'a> {
    Game(&'a Game),
    /// The tile that adds a game by hand. Always last.
    Add,
}

/// Which games the Library lists.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LibraryFilter {
    #[default]
    All,
    /// Games Steam installed.
    Steam,
    /// Everything else: non-Steam shortcuts, Xbox and Store games, and
    /// games added by hand.
    Other,
}

impl LibraryFilter {
    /// The filter after this one, going round.
    pub fn next(self) -> Self {
        match self {
            Self::All => Self::Steam,
            Self::Steam => Self::Other,
            Self::Other => Self::All,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Steam => "Steam",
            Self::Other => "Not Steam",
        }
    }

    /// Whether `game` is listed under this filter.
    pub fn keeps(self, game: &Game) -> bool {
        let from_steam = game.id.starts_with("steam:");
        match self {
            Self::All => true,
            Self::Steam => from_steam,
            Self::Other => !from_steam,
        }
    }
}

/// Number of tiles on the Library screen.
pub fn library_len(games: &[Game]) -> usize {
    games.len() + 1
}

/// The Library tile at `index`: the games, then Add.
pub fn library_item(games: &[Game], index: usize) -> Option<LibraryItem<'_>> {
    match games.get(index) {
        Some(game) => Some(LibraryItem::Game(game)),
        None if index == games.len() => Some(LibraryItem::Add),
        None => None,
    }
}

/// A row in the Power menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerEntry {
    Pc(PowerAction),
    /// Close Tiddy, leaving the desktop without the pill.
    CloseTiddy,
}

impl PowerEntry {
    pub const ALL: [PowerEntry; 5] = [
        PowerEntry::Pc(PowerAction::Sleep),
        PowerEntry::Pc(PowerAction::Restart),
        PowerEntry::Pc(PowerAction::ShutDown),
        PowerEntry::Pc(PowerAction::SignOut),
        PowerEntry::CloseTiddy,
    ];

    pub fn title(self) -> &'static str {
        match self {
            PowerEntry::Pc(PowerAction::Sleep) => "Sleep",
            PowerEntry::Pc(PowerAction::Restart) => "Restart",
            PowerEntry::Pc(PowerAction::ShutDown) => "Shut down",
            PowerEntry::Pc(PowerAction::SignOut) => "Sign out",
            PowerEntry::CloseTiddy => "Close Tiddy",
        }
    }

    /// What the row says while it waits for a second press.
    pub fn confirm_text(self) -> &'static str {
        match self {
            PowerEntry::Pc(PowerAction::Restart) => "Press again to restart the PC",
            PowerEntry::Pc(PowerAction::ShutDown) => "Press again to shut down the PC",
            PowerEntry::Pc(PowerAction::SignOut) => "Press again to sign out of Windows",
            _ => "",
        }
    }

    /// True for actions that end the session and so ask before running.
    pub fn needs_confirmation(self) -> bool {
        matches!(
            self,
            PowerEntry::Pc(PowerAction::Restart | PowerAction::ShutDown | PowerAction::SignOut)
        )
    }
}

/// Focus and pending confirmation in the Power menu.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PowerState {
    pub focus: usize,
    /// The row waiting for a second press, if any.
    pub confirming: Option<usize>,
}

impl PowerState {
    /// Moves the focus by `delta` rows. Moving away cancels a confirmation.
    pub fn move_by(&mut self, delta: i32) {
        let last = PowerEntry::ALL.len() as i32 - 1;
        let focus = (self.focus as i32 + delta).clamp(0, last) as usize;
        if focus != self.focus {
            self.confirming = None;
        }
        self.focus = focus;
    }

    /// Puts the focus on `row`, as the pointer does.
    pub fn focus_on(&mut self, row: usize) {
        self.move_by(row as i32 - self.focus as i32);
    }

    /// Accept was pressed. Returns the entry to carry out now, if any: some
    /// entries run at once, the rest only on a second press.
    pub fn accept(&mut self) -> Option<PowerEntry> {
        let entry = *PowerEntry::ALL.get(self.focus)?;
        if entry.needs_confirmation() && self.confirming != Some(self.focus) {
            self.confirming = Some(self.focus);
            return None;
        }
        self.confirming = None;
        Some(entry)
    }

    /// Back was pressed. Returns true if it cancelled a confirmation, in
    /// which case the screen stays put.
    pub fn back(&mut self) -> bool {
        self.confirming.take().is_some()
    }
}

/// State of everything except the Home screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Browse {
    pub screen: Screen,
    pub library: GridState,
    pub apps: GridState,
    /// The Power menu over the screen, while it is open.
    pub power: Option<PowerState>,
    /// True while Tiddy Peek is on, which puts its screen on the rail and
    /// among the screens the bumpers go through.
    pub peek: bool,
    /// The same for Spotifast's screen, true while Spotifast is on this PC.
    pub music: bool,
    /// Whether the owner has Tasks on.
    pub tasks: bool,
}

impl Default for Browse {
    fn default() -> Self {
        Self {
            screen: Screen::Home,
            library: GridState::default(),
            apps: GridState::default(),
            power: None,
            peek: false,
            music: false,
            tasks: false,
        }
    }
}

impl Browse {
    /// Switches screen, closing the Power menu.
    pub fn go(&mut self, screen: Screen) {
        self.power = None;
        self.screen = screen;
    }

    /// True while the Power menu is open.
    pub fn power_open(&self) -> bool {
        self.power.is_some()
    }

    /// Opens the Power menu over the screen that is showing. It always
    /// starts on Sleep with nothing pending, so a remembered focus on
    /// Restart or Shut down cannot be confirmed by two quick presses.
    pub fn open_power(&mut self) {
        self.power = Some(PowerState::default());
    }

    /// Closes the Power menu, dropping any pending confirmation.
    pub fn close_power(&mut self) {
        self.power = None;
    }

    /// Where a bumper press leads: `forward` is the right bumper (or Tab).
    /// The screens go round with the Power menu between the last and the
    /// first, as the Power screen used to be; from the open menu the next
    /// press goes on to the first screen or back to the last.
    pub fn bumper(&self, forward: bool) -> Bumper {
        if self.power_open() {
            return Bumper::Go(if forward {
                Screen::first()
            } else {
                Screen::last()
            });
        }
        let at = self.screen.index();
        let mut there = Screen::ALL.into_iter().filter(|screen| self.has(*screen));
        let next = if forward {
            there.find(|screen| screen.index() > at)
        } else {
            there.rfind(|screen| screen.index() < at)
        };
        next.map_or(Bumper::OpenPower, Bumper::Go)
    }

    /// Whether `screen` is there to go to.
    pub fn has(&self, screen: Screen) -> bool {
        match screen {
            Screen::Peek => self.peek,
            Screen::Music => self.music,
            Screen::Tasks => self.tasks,
            _ => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{LaunchSpec, Source};

    fn game(name: &str) -> Game {
        Game {
            id: format!("steam:{name}"),
            source: Source::Steam,
            name: name.to_owned(),
            cover: None,
            hero: None,
            logo: None,
            launch: LaunchSpec::SteamApp { appid: 1 },
            last_played: None,
            install_dir: None,
            process_name: None,
            missing: false,
        }
    }

    #[test]
    fn bumpers_cycle_through_the_screens_and_wrap() {
        assert_eq!(Screen::Home.next(), Screen::Library);
        assert_eq!(Screen::Library.next(), Screen::Apps);
        assert_eq!(Screen::Apps.next(), Screen::Sound);
        assert_eq!(Screen::Sound.next(), Screen::Desktop);
        assert_eq!(Screen::Desktop.next(), Screen::Optimize);
        assert_eq!(Screen::Optimize.next(), Screen::Settings);
        assert_eq!(Screen::Settings.next(), Screen::Home);
        assert_eq!(Screen::Home.previous(), Screen::Settings);
        assert_eq!(Screen::Library.previous(), Screen::Home);
    }

    #[test]
    fn the_bumpers_stop_at_the_power_menu_between_the_last_screen_and_the_first() {
        let mut browse = Browse::default();
        assert_eq!(browse.bumper(true), Bumper::Go(Screen::Library));
        assert_eq!(browse.bumper(false), Bumper::OpenPower);
        browse.go(Screen::Settings);
        assert_eq!(browse.bumper(true), Bumper::OpenPower);
        assert_eq!(browse.bumper(false), Bumper::Go(Screen::Optimize));
        // From the open menu, on to the first screen or back to the last,
        // whichever screen the menu was opened over.
        browse.go(Screen::Apps);
        browse.open_power();
        assert_eq!(browse.bumper(true), Bumper::Go(Screen::Home));
        assert_eq!(browse.bumper(false), Bumper::Go(Screen::Settings));
    }

    #[test]
    fn the_bumpers_stop_at_peek_only_while_it_is_on() {
        let mut browse = Browse::default();
        browse.go(Screen::Sound);
        assert_eq!(browse.bumper(true), Bumper::Go(Screen::Desktop));
        browse.peek = true;
        assert_eq!(browse.bumper(true), Bumper::Go(Screen::Peek));
        browse.go(Screen::Peek);
        assert_eq!(browse.bumper(true), Bumper::Go(Screen::Desktop));
        assert_eq!(browse.bumper(false), Bumper::Go(Screen::Sound));
        browse.go(Screen::Desktop);
        assert_eq!(browse.bumper(false), Bumper::Go(Screen::Peek));
        // Tasks comes right after Sound.
        browse.tasks = true;
        browse.go(Screen::Sound);
        assert_eq!(browse.bumper(true), Bumper::Go(Screen::Tasks));
        browse.tasks = false;
        // Spotifast's screen comes before it.
        browse.music = true;
        browse.go(Screen::Sound);
        assert_eq!(browse.bumper(true), Bumper::Go(Screen::Music));
        browse.go(Screen::Music);
        assert_eq!(browse.bumper(true), Bumper::Go(Screen::Peek));
        browse.peek = false;
        assert_eq!(browse.bumper(true), Bumper::Go(Screen::Desktop));
    }

    #[test]
    fn the_power_menu_opens_over_the_screen_and_closes_when_the_screen_changes() {
        let mut browse = Browse::default();
        browse.go(Screen::Library);
        browse.open_power();
        assert!(browse.power_open());
        assert_eq!(browse.screen, Screen::Library);
        browse.go(Screen::Apps);
        assert!(!browse.power_open());
        browse.open_power();
        browse.close_power();
        assert_eq!(browse.power, None);
        assert_eq!(browse.screen, Screen::Apps);
    }

    #[test]
    fn the_library_filter_tells_steams_own_games_from_the_rest() {
        let mut steam = game("A");
        steam.id = "steam:440".to_owned();
        let mut shortcut = game("B");
        shortcut.id = "steam-shortcut:123".to_owned();
        let mut added = game("C");
        added.id = "manual:1".to_owned();
        assert!(LibraryFilter::All.keeps(&steam) && LibraryFilter::All.keeps(&added));
        assert!(LibraryFilter::Steam.keeps(&steam));
        assert!(!LibraryFilter::Steam.keeps(&shortcut) && !LibraryFilter::Steam.keeps(&added));
        assert!(LibraryFilter::Other.keeps(&shortcut) && LibraryFilter::Other.keeps(&added));
        assert!(!LibraryFilter::Other.keeps(&steam));
        assert_eq!(LibraryFilter::All.next().next().next(), LibraryFilter::All);
    }

    #[test]
    fn library_lists_games_then_add() {
        let games = [game("A"), game("B")];
        assert_eq!(library_len(&games), 3);
        assert_eq!(library_item(&games, 0), Some(LibraryItem::Game(&games[0])));
        assert_eq!(library_item(&games, 1), Some(LibraryItem::Game(&games[1])));
        assert_eq!(library_item(&games, 2), Some(LibraryItem::Add));
        assert_eq!(library_item(&games, 3), None);
    }

    #[test]
    fn an_empty_library_still_offers_add() {
        assert_eq!(library_len(&[]), 1);
        assert_eq!(library_item(&[], 0), Some(LibraryItem::Add));
    }

    #[test]
    fn sleep_and_exit_run_at_once() {
        let mut power = PowerState::default();
        assert_eq!(power.accept(), Some(PowerEntry::Pc(PowerAction::Sleep)));
        power.focus_on(4);
        assert_eq!(power.accept(), Some(PowerEntry::CloseTiddy));
    }

    #[test]
    fn restart_shut_down_and_sign_out_need_a_second_press() {
        for (row, action) in [
            (1, PowerAction::Restart),
            (2, PowerAction::ShutDown),
            (3, PowerAction::SignOut),
        ] {
            let mut power = PowerState::default();
            power.focus_on(row);
            assert_eq!(power.accept(), None);
            assert_eq!(power.confirming, Some(row));
            assert_eq!(power.accept(), Some(PowerEntry::Pc(action)));
            assert_eq!(power.confirming, None);
        }
    }

    #[test]
    fn moving_away_or_pressing_back_cancels_a_confirmation() {
        let mut power = PowerState::default();
        power.focus_on(2);
        power.accept();
        power.move_by(1);
        assert_eq!(power.confirming, None);
        // The new row needs its own two presses.
        assert_eq!(power.accept(), None);
        assert!(power.back());
        assert_eq!(power.confirming, None);
        assert!(!power.back());
        // After a cancel, one press is again not enough.
        assert_eq!(power.accept(), None);
    }

    #[test]
    fn power_focus_stays_within_the_list() {
        let mut power = PowerState::default();
        power.move_by(-3);
        assert_eq!(power.focus, 0);
        power.move_by(99);
        assert_eq!(power.focus, 4);
    }

    #[test]
    fn closing_the_power_menu_cancels_a_confirmation() {
        let mut browse = Browse::default();
        browse.open_power();
        let power = browse.power.as_mut().unwrap();
        power.focus_on(1);
        assert_eq!(power.accept(), None);
        browse.close_power();
        browse.open_power();
        let power = browse.power.as_mut().unwrap();
        assert_eq!(power.confirming, None);
        // It also comes back on Sleep, not on the row it was left on.
        assert_eq!(power.focus, 0);
        // So one press there is Sleep, never the half-confirmed Restart.
        assert_eq!(power.accept(), Some(PowerEntry::Pc(PowerAction::Sleep)));
    }

    #[test]
    fn switching_screen_cancels_a_confirmation_in_the_power_menu() {
        let mut browse = Browse::default();
        browse.open_power();
        let power = browse.power.as_mut().unwrap();
        power.focus_on(2);
        power.accept();
        browse.go(Screen::Home);
        browse.open_power();
        assert_eq!(browse.power, Some(PowerState::default()));
    }

    #[test]
    fn the_power_menu_lists_exactly_the_actions_the_power_screen_had() {
        let titles: Vec<&str> = PowerEntry::ALL.iter().map(|entry| entry.title()).collect();
        assert_eq!(
            titles,
            ["Sleep", "Restart", "Shut down", "Sign out", "Close Tiddy"]
        );
        let asking: Vec<&str> = PowerEntry::ALL
            .iter()
            .filter(|entry| entry.needs_confirmation())
            .map(|entry| entry.title())
            .collect();
        assert_eq!(asking, ["Restart", "Shut down", "Sign out"]);
    }
}
