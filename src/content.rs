//! What the panel shows: games and apps read from disk.

use std::path::{Path, PathBuf};

use crate::model::{App, Game};
use crate::settings::Settings;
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
    launches: &std::collections::HashMap<String, u64>,
) -> Vec<Game> {
    let played = library::recent(&games, launches, games.len());
    let rest: Vec<Game> = games
        .into_iter()
        .filter(|game| !played.iter().any(|done| done.id == game.id))
        .collect();
    played.into_iter().chain(rest).collect()
}

/// Reads the library and the apps. Slow enough to run on a background thread.
pub fn load(data_dir: &Path, settings: &Settings) -> Content {
    let steam_root = steam::steam_root();
    let mut all_games = library::all_games(data_dir, steam_root.as_deref());
    let mut hidden_games = library::hidden_games(data_dir, steam_root.as_deref());

    // The Files entry stands in for the file manager, so its own Start menu
    // shortcut is left out of the apps.
    let files_name = Path::new(&settings.rustyfiles_path)
        .file_stem()
        .map(|stem| stem.to_string_lossy().to_lowercase());
    let mut installed = apps::scan(&apps::start_menu_dirs());
    let choices = apps::choices(data_dir);
    apps::merge(&mut installed, apps::packaged());
    apps::merge(&mut installed, choices.added_apps());
    installed.retain(|app| Some(app.name.to_lowercase()) != files_name);

    // Apps that are really games go to the Library instead, unless the
    // library already has a game of that name.
    let game_folders: Vec<PathBuf> = settings.game_folders.iter().map(PathBuf::from).collect();
    let (game_apps, installed): (Vec<App>, Vec<App>) = installed
        .into_iter()
        .partition(|app| apps::is_game(app, &choices, &game_folders));
    let library_hidden = library::hidden_ids(data_dir);
    for app in &game_apps {
        let key = app.name.to_lowercase();
        if all_games
            .iter()
            .chain(&hidden_games)
            .any(|game| game.name.to_lowercase() == key)
        {
            continue;
        }
        let game = apps::as_game(app);
        if library_hidden.contains(&game.id) {
            hidden_games.push(game);
        } else {
            all_games.push(game);
        }
    }
    all_games.sort_by_key(|game| game.name.to_lowercase());
    hidden_games.sort_by_key(|game| game.name.to_lowercase());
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
    all_apps.sort_by(|a, b| {
        pin_rank(a)
            .cmp(&pin_rank(b))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });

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
