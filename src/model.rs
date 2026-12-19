//! The things the launcher shows and opens.

use std::path::PathBuf;

/// Where a game entry came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Steam,
    Manual,
    /// An app from the Apps list that is really a game.
    App,
}

/// How to start a game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchSpec {
    /// Ask Steam to run an app by id.
    SteamApp { appid: u32 },
    /// Ask Steam to run a game the owner added to it as a "non-Steam game",
    /// so that Steam's controller support (Steam Input) applies to it.
    SteamShortcut {
        appid: u32,
        /// The game's program, to tell whether it needs administrator rights.
        exe: PathBuf,
    },
    /// Start a program directly.
    Exe {
        path: PathBuf,
        args: Vec<String>,
        /// Working folder. The program's own folder is used when this is `None`.
        cwd: Option<PathBuf>,
    },
    /// Open a shortcut or an app the way Windows would.
    Open { target: PathBuf },
}

/// A game in the library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Game {
    /// `steam:<appid>` or `manual:<id>`.
    pub id: String,
    pub source: Source,
    pub name: String,
    /// Portrait cover art.
    pub cover: Option<PathBuf>,
    /// Wide background art.
    pub hero: Option<PathBuf>,
    /// The game's logo on a transparent background.
    pub logo: Option<PathBuf>,
    pub launch: LaunchSpec,
    /// Unix time the game was last played, if known.
    pub last_played: Option<u64>,
    pub install_dir: Option<PathBuf>,
    /// Name of the game's process, for entries whose launcher hands off to another program.
    pub process_name: Option<String>,
    /// True when a manual game's program can no longer be found.
    pub missing: bool,
}

/// An application from the Start menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct App {
    /// The lowercase full path of the shortcut.
    pub id: String,
    pub name: String,
    /// The shortcut (or program) that opens the app, and the source of its icon.
    pub shortcut: PathBuf,
    pub pinned: bool,
    pub launches: u32,
}
