//! Which group a desktop icon belongs to.

use std::path::{Path, PathBuf};

use crate::model::Game;

/// The groups a tidy-up sorts icons into, in layout order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Group {
    Games,
    Apps,
    Links,
    Folders,
    Other,
}

impl Group {
    pub const ALL: [Group; 5] = [
        Group::Games,
        Group::Apps,
        Group::Links,
        Group::Folders,
        Group::Other,
    ];

    /// A lowercase plural for summaries, such as "games".
    pub fn noun(self) -> &'static str {
        match self {
            Group::Games => "games",
            Group::Apps => "apps",
            Group::Links => "links",
            Group::Folders => "folders",
            Group::Other => "other",
        }
    }
}

/// What is known about one desktop icon.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IconInfo {
    /// The name shown under the icon.
    pub name: String,
    pub is_folder: bool,
    /// The file extension in lowercase without the dot; empty for none.
    pub extension: String,
    /// Where a shortcut points, when it could be read.
    pub target: Option<PathBuf>,
    /// The address inside a `.url` file, when it could be read.
    pub url: Option<String>,
}

/// What Tiddy knows about games, for recognising their shortcuts.
#[derive(Debug, Clone, Default)]
pub struct GameIndex {
    /// Lowercase names of the games in the library.
    names: Vec<String>,
    /// Lowercase folders that hold games, with backslashes and no trailing one.
    folders: Vec<String>,
}

fn normalise(path: &Path) -> String {
    path.to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase()
}

impl GameIndex {
    /// Builds the index from the library (hidden games included) and any
    /// extra folders known to hold games.
    pub fn new<'a>(games: impl IntoIterator<Item = &'a Game>, extra_folders: &[PathBuf]) -> Self {
        let mut names = Vec::new();
        let mut folders: Vec<String> = extra_folders.iter().map(|f| normalise(f)).collect();
        for game in games {
            names.push(game.name.to_lowercase());
            if let Some(dir) = &game.install_dir {
                folders.push(normalise(dir));
            }
        }
        folders.retain(|folder| !folder.is_empty());
        Self { names, folders }
    }

    fn has_name(&self, name: &str) -> bool {
        let name = name.to_lowercase();
        self.names.iter().any(|known| *known == name)
    }

    fn holds(&self, target: &Path) -> bool {
        let target = normalise(target);
        self.folders.iter().any(|folder| {
            target
                .strip_prefix(folder.as_str())
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('\\'))
        })
    }
}

/// Sorts one icon into a group.
pub fn classify(icon: &IconInfo, games: &GameIndex) -> Group {
    if icon.is_folder {
        return Group::Folders;
    }
    let named_like_a_game = games.has_name(&icon.name);
    match icon.extension.as_str() {
        "url" => {
            let starts_a_steam_game = icon.url.as_deref().is_some_and(|url| {
                let url = url.to_lowercase();
                url.starts_with("steam://rungameid/") || url.starts_with("steam://run/")
            });
            if starts_a_steam_game || named_like_a_game {
                Group::Games
            } else {
                Group::Links
            }
        }
        "lnk" | "exe" | "bat" | "cmd" => {
            let in_a_game_folder = icon.target.as_deref().is_some_and(|t| games.holds(t));
            if in_a_game_folder || named_like_a_game {
                Group::Games
            } else {
                Group::Apps
            }
        }
        _ => Group::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{LaunchSpec, Source};

    fn game(name: &str, dir: &str) -> Game {
        Game {
            id: format!("steam:{name}"),
            source: Source::Steam,
            name: name.to_owned(),
            cover: None,
            hero: None,
            logo: None,
            launch: LaunchSpec::SteamApp { appid: 1 },
            last_played: None,
            install_dir: Some(PathBuf::from(dir)),
            process_name: None,
            missing: false,
        }
    }

    fn index() -> GameIndex {
        GameIndex::new(
            &[
                game("Raft", r"D:\SteamLibrary\steamapps\common\Raft"),
                game(
                    "Dead by Daylight",
                    r"D:\SteamLibrary\steamapps\common\Dead by Daylight",
                ),
            ],
            &[PathBuf::from(r"C:\XboxGames"), PathBuf::from("D:/GAMES/")],
        )
    }

    fn shortcut(name: &str, target: &str) -> IconInfo {
        IconInfo {
            name: name.to_owned(),
            extension: "lnk".to_owned(),
            target: Some(PathBuf::from(target)),
            ..Default::default()
        }
    }

    fn link(name: &str, url: &str) -> IconInfo {
        IconInfo {
            name: name.to_owned(),
            extension: "url".to_owned(),
            url: Some(url.to_owned()),
            ..Default::default()
        }
    }

    #[test]
    fn a_steam_link_is_a_game() {
        let icon = link("Soundpad", "steam://rungameid/629520");
        assert_eq!(classify(&icon, &index()), Group::Games);
    }

    #[test]
    fn any_other_link_is_a_link() {
        let icon = link("Docs", "https://example.com/docs");
        assert_eq!(classify(&icon, &index()), Group::Links);
        let unreadable = IconInfo {
            name: "Mystery".into(),
            extension: "url".into(),
            ..Default::default()
        };
        assert_eq!(classify(&unreadable, &index()), Group::Links);
    }

    #[test]
    fn a_shortcut_into_a_game_folder_is_a_game() {
        let in_library = shortcut(
            "Play Raft",
            r"d:\steamlibrary\steamapps\common\raft\Raft.exe",
        );
        assert_eq!(classify(&in_library, &index()), Group::Games);
        let in_extra = shortcut("P.T.", r"D:\GAMES\PT\pt.exe");
        assert_eq!(classify(&in_extra, &index()), Group::Games);
        let xbox = shortcut(
            "Minecraft",
            r"C:\XboxGames\Minecraft Launcher\Content\Minecraft.exe",
        );
        assert_eq!(classify(&xbox, &index()), Group::Games);
    }

    #[test]
    fn a_folder_that_only_shares_a_prefix_does_not_count() {
        // "D:\GAMES2" is not inside "D:\GAMES".
        let icon = shortcut("Tool", r"D:\GAMES2\tool.exe");
        assert_eq!(classify(&icon, &index()), Group::Apps);
    }

    #[test]
    fn a_shortcut_named_like_a_library_game_is_a_game() {
        let icon = shortcut("dead by daylight", r"C:\Somewhere\launcher.exe");
        assert_eq!(classify(&icon, &index()), Group::Games);
    }

    #[test]
    fn any_other_shortcut_is_an_app() {
        let icon = shortcut("Discord", r"C:\Users\w\AppData\Local\Discord\Update.exe");
        assert_eq!(classify(&icon, &index()), Group::Apps);
        let no_target = IconInfo {
            name: "Brave".into(),
            extension: "lnk".into(),
            ..Default::default()
        };
        assert_eq!(classify(&no_target, &index()), Group::Apps);
    }

    #[test]
    fn folders_and_everything_else() {
        let folder = IconInfo {
            name: "Raft".into(),
            is_folder: true,
            ..Default::default()
        };
        assert_eq!(classify(&folder, &index()), Group::Folders);
        let document = IconInfo {
            name: "notes".into(),
            extension: "txt".into(),
            ..Default::default()
        };
        assert_eq!(classify(&document, &index()), Group::Other);
        let system = IconInfo {
            name: "Recycle Bin".into(),
            ..Default::default()
        };
        assert_eq!(classify(&system, &index()), Group::Other);
    }
}
