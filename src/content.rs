//! What the panel shows: games and apps read from disk.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use crate::library::SteamGames;
use crate::model::{App, Game};
use crate::settings::Settings;
use crate::store::Stamp;
use crate::{apps, library, steam, usage};

/// Games shown in "Jump back in".
pub const HOME_GAMES: usize = 6;
/// Apps shown on the Home tab, not counting Files.
pub const HOME_APPS: usize = 15;
/// How many app tiles fit across the Home tab.
pub const HOME_APP_COLUMNS: usize = 10;
/// Id of the fixed Files entry.
pub const FILES_ID: &str = "files";

/// Everything read from disk for the panel.
#[derive(Debug, Clone, Default)]
pub struct Content {
    /// Games for the Home tab's row, most recently played first.
    pub games: Vec<Game>,
    /// Apps for the Home tab, ending with Files.
    pub apps: Vec<App>,
    /// Every game that is not hidden.
    pub all_games: Vec<Game>,
    pub hidden_games: Vec<Game>,
    /// Every app that is not hidden, pinned ones first.
    pub all_apps: Vec<App>,
    pub hidden_apps: Vec<App>,
    /// Ids of the games pinned to Home.
    pub game_pins: Vec<String>,
}

/// `games` with the ones played last first, most recent at the front, and
/// the never-played after them in the order they came in.
pub fn recent_first(
    games: Vec<Game>,
    launches: &HashMap<String, u64>,
) -> Vec<Game> {
    let played = library::recent(&games, launches, games.len());
    let done: HashSet<&str> = played.iter().map(|game| game.id.as_str()).collect();
    let rest: Vec<Game> = games
        .into_iter()
        .filter(|game| !done.contains(game.id.as_str()))
        .collect();
    played.into_iter().chain(rest).collect()
}

/// Reads the library and the apps. Slow enough to run on a background thread.
pub fn load(data_dir: &Path, settings: &Settings) -> Content {
    Reader::default().load(data_dir, settings)
}

/// How long the list of packaged apps is trusted while the folder that says
/// whether one was added or removed has not changed. An app that is only
/// renamed does not change that folder.
const PACKAGED_FOR: Duration = Duration::from_secs(60 * 60);

/// Something read before, with the fingerprint of what it was read from.
type Kept<T> = Option<(u64, T)>;

/// Reads the library and the apps, and remembers what it found, so that a
/// later read goes back only to what has changed since.
#[derive(Default)]
pub struct Reader {
    /// The fingerprint of everything, as of the last whole read.
    whole: Option<u64>,
    steam: Kept<SteamGames>,
    menu: Kept<Vec<App>>,
    packaged: Kept<(Instant, Vec<App>)>,
    /// Where each shortcut pointed, and when it had last been changed.
    targets: HashMap<PathBuf, (Option<SystemTime>, Option<PathBuf>)>,
}

/// The fingerprints of what a read depends on, taken before reading it: a
/// change made meanwhile then shows as a difference the next time.
struct Now {
    steam_root: Option<PathBuf>,
    steam: u64,
    shortcuts: Vec<Vec<apps::Shortcut>>,
    menu: u64,
    /// `None` if Windows does not say.
    packaged: Option<u64>,
    whole: u64,
}

impl Now {
    fn take(data_dir: &Path, settings: &Settings) -> Self {
        let steam_root = steam::steam_root();
        let mut stamp = Stamp::default();
        stamp.add(&steam_root);
        if let Some(root) = &steam_root {
            steam::add_to_stamp(root, &mut stamp);
        }
        let steam = stamp.finish();

        let shortcuts = apps::list_shortcuts(&apps::start_menu_dirs());
        let mut stamp = Stamp::default();
        stamp.add(&shortcuts);
        let menu = stamp.finish();

        let packaged = apps::packages_changed().map(|changed| {
            let mut stamp = Stamp::default();
            stamp.add(changed);
            stamp.finish()
        });

        let mut stamp = Stamp::default();
        stamp.add((steam, menu, packaged));
        for file in ["library.json", "apps.json", "usage.json", "artwork.json"] {
            stamp.file(&data_dir.join(file));
        }
        for program in library::manual_programs(data_dir) {
            stamp.add(program.is_file());
        }
        stamp.add(&settings.game_folders);
        stamp.add(settings.library_recent_first);
        stamp.add(&settings.rustyfiles_path);
        stamp.add(Path::new(&settings.rustyfiles_path).is_file());
        Self {
            steam_root,
            steam,
            shortcuts,
            menu,
            packaged,
            whole: stamp.finish(),
        }
    }
}

impl Reader {
    /// Reads everything again, or `None` if nothing has changed since the
    /// last read.
    pub fn load_if_changed(&mut self, data_dir: &Path, settings: &Settings) -> Option<Content> {
        let now = Now::take(data_dir, settings);
        let packaged_known = self
            .packaged
            .as_ref()
            .is_some_and(|(_, (read, _))| read.elapsed() < PACKAGED_FOR);
        if self.whole == Some(now.whole) && now.packaged.is_some() && packaged_known {
            return None;
        }
        Some(self.read(now, data_dir, settings))
    }

    /// Reads everything the panel shows.
    pub fn load(&mut self, data_dir: &Path, settings: &Settings) -> Content {
        let now = Now::take(data_dir, settings);
        self.read(now, data_dir, settings)
    }

    fn steam(&mut self, now: &Now) -> SteamGames {
        if let Some((stamp, games)) = &self.steam
            && *stamp == now.steam
        {
            return games.clone();
        }
        let games = library::read_steam(now.steam_root.as_deref());
        self.steam = Some((now.steam, games.clone()));
        games
    }

    fn menu(&mut self, now: &Now) -> Vec<App> {
        if let Some((stamp, found)) = &self.menu
            && *stamp == now.menu
        {
            return found.clone();
        }
        let found = apps::from_shortcuts(&now.shortcuts);
        self.menu = Some((now.menu, found.clone()));
        found
    }

    fn packaged(&mut self, now: &Now) -> Vec<App> {
        if let Some((stamp, (read, found))) = &self.packaged
            && Some(*stamp) == now.packaged
            && read.elapsed() < PACKAGED_FOR
        {
            return found.clone();
        }
        let found = apps::packaged();
        self.packaged = now
            .packaged
            .map(|stamp| (stamp, (Instant::now(), found.clone())));
        found
    }

    fn read(&mut self, now: Now, data_dir: &Path, settings: &Settings) -> Content {
        self.whole = Some(now.whole);
        let library = library::split(data_dir, self.steam(&now));
        let menu = self.menu(&now);
        let packaged = self.packaged(&now);
        // Where the shortcuts point, from last time where they are the same
        // files. Shortcuts that are gone are dropped.
        let changed: HashMap<&Path, Option<SystemTime>> = now
            .shortcuts
            .iter()
            .flatten()
            .map(|(path, changed)| (path.as_path(), *changed))
            .collect();
        let mut before = std::mem::take(&mut self.targets);
        let targets = &mut self.targets;
        let target = |path: &Path| {
            let changed = changed.get(path).copied().unwrap_or_else(|| {
                // A shortcut the owner added from somewhere else.
                std::fs::metadata(path).and_then(|meta| meta.modified()).ok()
            });
            let target = match before.remove(path) {
                Some((then, target)) if changed.is_some() && then == changed => target,
                _ => apps::link_target(path),
            };
            targets.insert(path.to_owned(), (changed, target.clone()));
            target
        };
        assemble(data_dir, settings, library, menu, packaged, target)
    }
}

/// Puts together what the panel shows from what was read.
fn assemble(
    data_dir: &Path,
    settings: &Settings,
    library: library::Library,
    mut installed: Vec<App>,
    packaged: Vec<App>,
    mut target: impl FnMut(&Path) -> Option<PathBuf>,
) -> Content {
    let library::Library {
        shown: mut all_games,
        hidden: mut hidden_games,
        hidden_ids: library_hidden,
    } = library;

    // The Files entry stands in for the file manager, so its own Start menu
    // shortcut is left out of the apps.
    let files_name = Path::new(&settings.rustyfiles_path)
        .file_stem()
        .map(|stem| stem.to_string_lossy().to_lowercase());
    let choices = apps::choices(data_dir);
    apps::merge(&mut installed, packaged);
    apps::merge(&mut installed, choices.added_apps());
    installed.retain(|app| Some(app.name.to_lowercase()) != files_name);

    // Apps that are really games go to the Library instead, unless the
    // library already has a game of that name.
    let game_folders: Vec<PathBuf> = settings.game_folders.iter().map(PathBuf::from).collect();
    let (game_apps, installed): (Vec<App>, Vec<App>) = installed
        .into_iter()
        .partition(|app| apps::is_game(app, &choices, &game_folders, &mut target));
    let mut names: HashSet<String> = all_games
        .iter()
        .chain(&hidden_games)
        .map(|game| game.name.to_lowercase())
        .collect();
    for app in &game_apps {
        if !names.insert(app.name.to_lowercase()) {
            continue;
        }
        let game = apps::as_game(app);
        if library_hidden.contains(&game.id) {
            hidden_games.push(game);
        } else {
            all_games.push(game);
        }
    }
    all_games.sort_by_cached_key(|game| game.name.to_lowercase());
    hidden_games.sort_by_cached_key(|game| game.name.to_lowercase());
    // Games without a cover get the one found for them by title, if any.
    crate::artwork::apply(data_dir, &mut all_games);
    crate::artwork::apply(data_dir, &mut hidden_games);

    let (hidden_apps, installed): (Vec<App>, Vec<App>) = installed
        .into_iter()
        .partition(|app| choices.hidden.contains(&app.id));
    if !usage::exists(data_dir) {
        // First run: start with what the owner already keeps on the Windows
        // taskbar and on their Desktop.
        let folders: Vec<PathBuf> = [apps::taskbar_dir(), apps::desktop_dir()]
            .into_iter()
            .flatten()
            .collect();
        usage::save(
            data_dir,
            &usage::Usage {
                pins: apps::seed_pins(&installed, &folders),
                ..Default::default()
            },
        );
    }
    let record = usage::load(data_dir);

    // Home's row: pinned games first, then the most recently played.
    let mut games: Vec<Game> = record
        .game_pins
        .iter()
        .filter_map(|pin| all_games.iter().find(|game| &game.id == pin))
        .cloned()
        .collect();
    for game in library::recent(&all_games, &record.game_launches, HOME_GAMES) {
        if !games.iter().any(|have| have.id == game.id) {
            games.push(game);
        }
    }
    games.truncate(HOME_GAMES);
    if games.is_empty() {
        games = all_games.iter().take(HOME_GAMES).cloned().collect();
    }
    if settings.library_recent_first {
        all_games = recent_first(all_games, &record.game_launches);
    }

    // Every app with its pin and count filled in: pinned first, in pin
    // order, then the rest by name.
    let mut all_apps: Vec<App> = installed
        .iter()
        .map(|app| App {
            pinned: record.pins.contains(&app.id),
            launches: record.app_launches.get(&app.id).copied().unwrap_or(0),
            ..app.clone()
        })
        .collect();
    let pin_rank = |app: &App| {
        record
            .pins
            .iter()
            .position(|pin| *pin == app.id)
            .unwrap_or(usize::MAX)
    };
    all_apps.sort_by_cached_key(|app| (pin_rank(app), app.name.to_lowercase()));

    let mut apps = usage::home_apps(&installed, &record, HOME_APPS);
    apps.push(App {
        id: FILES_ID.to_owned(),
        name: "Files".to_owned(),
        // RustyFiles when it is installed; Windows' own File Explorer
        // otherwise.
        shortcut: Some(PathBuf::from(&settings.rustyfiles_path))
            .filter(|program| program.is_file())
            .unwrap_or_else(|| {
                std::env::var_os("SystemRoot")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
                    .join("explorer.exe")
            }),
        pinned: true,
        launches: 0,
    });
    Content {
        games,
        apps,
        all_games,
        hidden_games,
        all_apps,
        hidden_apps,
        game_pins: record.game_pins.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_read_again_until_something_changes() {
        let dir = tempfile::tempdir().unwrap();
        let settings = Settings::default();
        let mut reader = Reader::default();
        assert!(reader.load_if_changed(dir.path(), &settings).is_some());
        // The first read may write the first pins, which is a change.
        let _ = reader.load_if_changed(dir.path(), &settings);
        if reader.packaged.is_none() {
            // Windows does not say whether apps changed; always read again.
            return;
        }
        assert!(reader.load_if_changed(dir.path(), &settings).is_none());

        usage::set_game_pin(dir.path(), "steam:1", true);
        let content = reader.load_if_changed(dir.path(), &settings).unwrap();
        assert_eq!(content.game_pins, ["steam:1"]);
        assert!(reader.load_if_changed(dir.path(), &settings).is_none());

        let settings = Settings {
            library_recent_first: !settings.library_recent_first,
            ..settings
        };
        assert!(reader.load_if_changed(dir.path(), &settings).is_some());
    }

    #[test]
    fn a_read_from_memory_gives_the_same_as_a_fresh_one() {
        let dir = tempfile::tempdir().unwrap();
        let settings = Settings::default();
        let mut reader = Reader::default();
        reader.load(dir.path(), &settings);
        let again = reader.load(dir.path(), &settings);
        let fresh = load(dir.path(), &settings);
        assert_eq!(again.all_games, fresh.all_games);
        assert_eq!(again.all_apps, fresh.all_apps);
        assert_eq!(again.apps, fresh.apps);
    }
}
