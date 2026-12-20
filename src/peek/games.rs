//! Telling which Library game a program belongs to, so the references for
//! the game in front come first.

use crate::model::{Game, LaunchSpec};

/// What identifies one game's program, in lower case, with `\` as the
/// separator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameMatch {
    /// The game's Library identifier, which its references are kept under.
    pub id: String,
    pub name: String,
    /// The folder the game is installed in.
    pub folder: Option<String>,
    /// The game's own program.
    pub program: Option<String>,
    /// The file name of the process the game runs as, where its launcher
    /// hands off to another program.
    pub process: Option<String>,
}

fn tidy(path: &std::path::Path) -> String {
    path.to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

impl GameMatch {
    pub fn of(game: &Game) -> Self {
        let program = match &game.launch {
            LaunchSpec::Exe { path, .. } => Some(tidy(path)),
            LaunchSpec::SteamShortcut { exe, .. } => Some(tidy(exe)),
            _ => None,
        };
        Self {
            id: game.id.clone(),
            name: game.name.clone(),
            folder: game
                .install_dir
                .as_deref()
                .map(tidy)
                .filter(|folder| folder.len() > 3),
            program,
            process: game
                .process_name
                .as_ref()
                .map(|name| name.to_ascii_lowercase()),
        }
    }
}

/// The game whose program is `path` (a full path), if any: its own program
/// or its process name first, then the game installed in the deepest
/// folder that holds the program.
pub fn game_for<'a>(games: &'a [GameMatch], path: &str) -> Option<&'a GameMatch> {
    let path = path.replace('/', "\\").to_ascii_lowercase();
    if path.is_empty() {
        return None;
    }
    let file = path.rsplit('\\').next().unwrap_or_default();
    if let Some(game) = games.iter().find(|game| {
        game.program.as_deref() == Some(path.as_str()) || game.process.as_deref() == Some(file)
    }) {
        return Some(game);
    }
    games
        .iter()
        .filter(|game| {
            game.folder.as_deref().is_some_and(|folder| {
                path.starts_with(folder) && path[folder.len()..].starts_with('\\')
            })
        })
        .max_by_key(|game| game.folder.as_ref().map_or(0, String::len))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Source;
    use std::path::PathBuf;

    fn game(id: &str, launch: LaunchSpec, folder: Option<&str>, process: Option<&str>) -> Game {
        Game {
            id: id.to_owned(),
            source: Source::Steam,
            name: id.to_owned(),
            cover: None,
            hero: None,
            logo: None,
            launch,
            last_played: None,
            install_dir: folder.map(PathBuf::from),
            process_name: process.map(str::to_owned),
            missing: false,
        }
    }

    #[test]
    fn a_program_is_matched_to_its_game() {
        let games: Vec<GameMatch> = [
            game(
                "steam:1",
                LaunchSpec::SteamApp { appid: 1 },
                Some(r"D:\Steam\steamapps\common\Hollow Pines"),
                None,
            ),
            game(
                "steam:2",
                LaunchSpec::SteamApp { appid: 2 },
                Some(r"D:\Steam\steamapps\common"),
                None,
            ),
            game(
                "manual:cod",
                LaunchSpec::Exe {
                    path: PathBuf::from(r"D:\Battlenet\Call of Duty\Launcher.exe"),
                    args: vec![],
                    cwd: None,
                },
                None,
                Some("cod.exe"),
            ),
            game(
                "steam:3",
                LaunchSpec::SteamApp { appid: 3 },
                Some("C:\\"),
                None,
            ),
        ]
        .iter()
        .map(GameMatch::of)
        .collect();
        let id = |path: &str| game_for(&games, path).map(|game| game.id.as_str());
        // The deepest folder wins.
        assert_eq!(
            id(r"D:\Steam\steamapps\common\Hollow Pines\bin\HP.exe"),
            Some("steam:1")
        );
        assert_eq!(
            id(r"d:/steam/steamapps/common/Other/x.exe"),
            Some("steam:2")
        );
        // A folder that only starts the same is not the same folder.
        assert_eq!(
            id(r"D:\Steam\steamapps\common\Hollow Pines 2\x.exe"),
            Some("steam:2")
        );
        // The process name of a game whose launcher hands off.
        assert_eq!(
            id(r"D:\Battlenet\Call of Duty\_retail_\cod.exe"),
            Some("manual:cod")
        );
        assert_eq!(
            id(r"D:\Battlenet\Call of Duty\Launcher.exe"),
            Some("manual:cod")
        );
        // A drive root is never taken as a game's folder.
        assert_eq!(id(r"C:\Windows\explorer.exe"), None);
        assert_eq!(id(""), None);
    }
}
