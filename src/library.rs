//! The game library: Steam games plus games the owner added by hand, minus
//! anything they chose to hide.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::model::{Game, LaunchSpec, Source};
use crate::{steam, store};

const FILE: &str = "library.json";

/// A game added by hand, as stored on disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManualGame {
    pub id: String,
    pub name: String,
    pub exe: PathBuf,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub cover: Option<PathBuf>,
    #[serde(default)]
    pub process_name: Option<String>,
}

/// The contents of `library.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LibraryFile {
    pub manual: Vec<ManualGame>,
    /// Ids of entries the owner hid, from any source.
    pub hidden: Vec<String>,
}

/// What the owner supplies when adding a game by hand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewGame {
    pub name: String,
    pub exe: PathBuf,
    pub args: Vec<String>,
    pub cover: Option<PathBuf>,
    pub process_name: Option<String>,
}

/// Adds a game by hand and returns it.
pub fn add_manual(dir: &Path, new: NewGame) -> Game {
    let mut entry = ManualGame {
        id: String::new(),
        name: new.name,
        exe: new.exe,
        args: new.args,
        cover: new.cover,
        process_name: new.process_name,
    };
    let _ = store::change(dir, FILE, |file: &mut LibraryFile| {
        entry.id = new_id(file);
        file.manual.push(entry.clone());
        true
    });
    game_from_manual(&entry)
}

/// A new id that no existing manual game uses.
fn new_id(file: &LibraryFile) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut salt = 0_u128;
    loop {
        let id = format!("manual:{:016x}", (nanos + salt) as u64);
        if !file.manual.iter().any(|game| game.id == id) {
            return id;
        }
        salt += 1;
    }
}

fn game_from_manual(entry: &ManualGame) -> Game {
    Game {
        id: entry.id.clone(),
        source: Source::Manual,
        name: entry.name.clone(),
        cover: entry.cover.clone(),
        hero: None,
        logo: None,
        launch: LaunchSpec::Exe {
            path: entry.exe.clone(),
            args: entry.args.clone(),
            cwd: None,
        },
        last_played: None,
        install_dir: entry.exe.parent().map(Path::to_path_buf),
        process_name: entry.process_name.clone(),
        missing: !entry.exe.is_file(),
    }
}

/// What Steam has: its own games, and the ones the owner added to it.
#[derive(Debug, Clone, Default)]
pub struct SteamGames {
    pub games: Vec<Game>,
    pub shortcuts: Vec<(steam::Shortcut, Game)>,
}

/// Reads Steam's games. Slow with a large library: every game has a file of
/// its own and a folder of pictures.
pub fn read_steam(steam_root: Option<&Path>) -> SteamGames {
    SteamGames {
        games: steam_root.map(steam::scan).unwrap_or_default(),
        shortcuts: steam_root.map(steam::shortcut_games).unwrap_or_default(),
    }
}

/// The library as the owner sees it. Both lists are sorted by name without
/// regard to case.
#[derive(Debug, Clone, Default)]
pub struct Library {
    pub shown: Vec<Game>,
    pub hidden: Vec<Game>,
    /// Ids of everything the owner hid, from any source.
    pub hidden_ids: Vec<String>,
}

/// Puts Steam's games together with the hand-added ones, and splits off
/// what the owner hid.
pub fn split(dir: &Path, steam: SteamGames) -> Library {
    let (games, hidden_ids) = everything(dir, steam);
    let (hidden, shown) = games
        .into_iter()
        .partition(|game| hidden_ids.contains(&game.id));
    Library {
        shown,
        hidden,
        hidden_ids,
    }
}

/// Every game from every source, with the list of hidden ids.
fn everything(dir: &Path, steam: SteamGames) -> (Vec<Game>, Vec<String>) {
    let file: LibraryFile = store::load(dir, FILE);
    let SteamGames {
        mut games,
        shortcuts,
    } = steam;
    // Games the owner added to Steam as non-Steam games start through
    // Steam, so its controller support applies. A hand-added game that is
    // the same program (or has the same name) gives way to that entry.
    let same_path = |a: &Path, b: &Path| {
        a.to_string_lossy().replace('/', "\\").to_lowercase()
            == b.to_string_lossy().replace('/', "\\").to_lowercase()
    };
    games.extend(
        file.manual
            .iter()
            .filter(|manual| {
                !shortcuts.iter().any(|(shortcut, _)| {
                    same_path(&shortcut.exe, &manual.exe)
                        || shortcut.name.eq_ignore_ascii_case(&manual.name)
                })
            })
            .map(game_from_manual),
    );
    for (_, game) in shortcuts {
        if !games.iter().any(|have| have.name.eq_ignore_ascii_case(&game.name)) {
            games.push(game);
        }
    }
    games.sort_by_cached_key(|game| game.name.to_lowercase());
    (games, file.hidden)
}

/// The programs of the games added by hand.
pub fn manual_programs(dir: &Path) -> Vec<PathBuf> {
    store::load::<LibraryFile>(dir, FILE)
        .manual
        .into_iter()
        .map(|game| game.exe)
        .collect()
}

/// Removes a hand-added game. Returns false if there was no such game.
pub fn remove_manual(dir: &Path, id: &str) -> bool {
    let mut removed = false;
    let _ = store::change(dir, FILE, |file: &mut LibraryFile| {
        let before = file.manual.len();
        file.manual.retain(|game| game.id != id);
        removed = file.manual.len() != before;
        if removed {
            file.hidden.retain(|hidden| hidden != id);
        }
        removed
    });
    removed
}

/// Hides an entry from the library, or shows it again.
pub fn set_hidden(dir: &Path, id: &str, hidden: bool) {
    let _ = store::change(dir, FILE, |file: &mut LibraryFile| {
        let position = file.hidden.iter().position(|entry| entry == id);
        match (hidden, position) {
            (true, None) => file.hidden.push(id.to_owned()),
            (false, Some(index)) => {
                file.hidden.remove(index);
            }
            _ => return false,
        }
        true
    });
}

/// Up to `n` games ordered by when they were last played, most recent first.
/// A game's time is the later of Steam's record and the launcher's own
/// (`launches`, keyed by game id). Games never played are left out.
pub fn recent(games: &[Game], launches: &HashMap<String, u64>, n: usize) -> Vec<Game> {
    let mut played: Vec<(u64, &Game)> = games
        .iter()
        .filter_map(|game| {
            let ours = launches.get(&game.id).copied();
            game.last_played.max(ours).map(|time| (time, game))
        })
        .collect();
    played.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
    played
        .into_iter()
        .take(n)
        .map(|(_, game)| game.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn new_game(dir: &Path, name: &str) -> NewGame {
        let exe = dir.join(format!("{name}.exe"));
        fs::write(&exe, "x").unwrap();
        NewGame {
            name: name.to_owned(),
            exe,
            args: vec![],
            cover: None,
            process_name: None,
        }
    }

    fn steam_with(games: &[(u32, &str, u64)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (appid, name, last_played) in games {
            let path = dir
                .path()
                .join(format!("steamapps/appmanifest_{appid}.acf"));
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(
                path,
                format!(
                    "\"AppState\"\n{{\n\t\"appid\"\t\"{appid}\"\n\t\"name\"\t\"{name}\"\n\t\"StateFlags\"\t\"4\"\n\t\"installdir\"\t\"{name}\"\n\t\"LastPlayed\"\t\"{last_played}\"\n}}\n"
                ),
            )
            .unwrap();
        }
        dir
    }

    fn all_games(dir: &Path, steam_root: Option<&Path>) -> Vec<Game> {
        split(dir, read_steam(steam_root)).shown
    }

    fn hidden_games(dir: &Path, steam_root: Option<&Path>) -> Vec<Game> {
        split(dir, read_steam(steam_root)).hidden
    }

    fn names(games: &[Game]) -> Vec<&str> {
        games.iter().map(|g| g.name.as_str()).collect()
    }

    #[test]
    fn add_manual_assigns_a_manual_id_and_persists() {
        let dir = tempfile::tempdir().unwrap();
        let a = add_manual(dir.path(), new_game(dir.path(), "Alpha"));
        let b = add_manual(dir.path(), new_game(dir.path(), "Beta"));
        assert!(a.id.starts_with("manual:"));
        assert_ne!(a.id, b.id);
        assert_eq!(a.source, Source::Manual);
        assert!(matches!(a.launch, LaunchSpec::Exe { .. }));
        let stored: LibraryFile = store::load(dir.path(), FILE);
        assert_eq!(stored.manual.len(), 2);
        assert_eq!(stored.manual[0].id, a.id);
    }

    #[test]
    fn remove_manual_deletes_only_that_game() {
        let dir = tempfile::tempdir().unwrap();
        let a = add_manual(dir.path(), new_game(dir.path(), "Alpha"));
        add_manual(dir.path(), new_game(dir.path(), "Beta"));
        assert!(remove_manual(dir.path(), &a.id));
        assert!(!remove_manual(dir.path(), &a.id));
        assert_eq!(names(&all_games(dir.path(), None)), ["Beta"]);
    }

    #[test]
    fn all_games_merges_steam_and_manual_sorted() {
        let dir = tempfile::tempdir().unwrap();
        let steam = steam_with(&[(570, "dota 2", 0), (10, "Zork", 0)]);
        add_manual(dir.path(), new_game(dir.path(), "Minecraft"));
        let games = all_games(dir.path(), Some(steam.path()));
        assert_eq!(names(&games), ["dota 2", "Minecraft", "Zork"]);
    }

    #[test]
    fn hidden_game_is_left_out_and_listed_under_hidden() {
        let dir = tempfile::tempdir().unwrap();
        let steam = steam_with(&[(570, "Dota 2", 0), (629520, "Soundpad", 0)]);
        set_hidden(dir.path(), "steam:629520", true);
        set_hidden(dir.path(), "steam:629520", true);
        assert_eq!(
            names(&all_games(dir.path(), Some(steam.path()))),
            ["Dota 2"]
        );
        assert_eq!(
            names(&hidden_games(dir.path(), Some(steam.path()))),
            ["Soundpad"]
        );
        set_hidden(dir.path(), "steam:629520", false);
        assert_eq!(all_games(dir.path(), Some(steam.path())).len(), 2);
        assert!(hidden_games(dir.path(), Some(steam.path())).is_empty());
    }

    #[test]
    fn manual_game_with_missing_exe_is_marked_missing() {
        let dir = tempfile::tempdir().unwrap();
        let new = new_game(dir.path(), "Gone");
        let exe = new.exe.clone();
        let added = add_manual(dir.path(), new);
        assert!(!added.missing);
        fs::remove_file(exe).unwrap();
        let games = all_games(dir.path(), None);
        assert_eq!(games.len(), 1);
        assert!(games[0].missing);
    }

    #[test]
    fn recent_orders_by_latest_of_last_played_and_launch_log() {
        let dir = tempfile::tempdir().unwrap();
        let steam = steam_with(&[(570, "Dota 2", 1765000000), (10, "Older", 1700000000)]);
        let manual = add_manual(dir.path(), new_game(dir.path(), "Minecraft"));
        let games = all_games(dir.path(), Some(steam.path()));
        let launches = HashMap::from([(manual.id.clone(), 1765100000_u64)]);
        assert_eq!(
            names(&recent(&games, &launches, 10)),
            ["Minecraft", "Dota 2", "Older"]
        );
        assert_eq!(
            names(&recent(&games, &launches, 2)),
            ["Minecraft", "Dota 2"]
        );
        // The launcher's own record wins when it is newer than Steam's.
        let launches = HashMap::from([("steam:10".to_owned(), 1790000000_u64)]);
        assert_eq!(names(&recent(&games, &launches, 10)), ["Older", "Dota 2"]);
    }

    #[test]
    fn recent_omits_never_played() {
        let dir = tempfile::tempdir().unwrap();
        let steam = steam_with(&[(570, "Dota 2", 0)]);
        let games = all_games(dir.path(), Some(steam.path()));
        assert!(recent(&games, &HashMap::new(), 10).is_empty());
    }
}
