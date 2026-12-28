//! Game profiles: what the owner wants changed while one game runs, and the
//! notes kept for it.
//!
//! Every choice is off until the owner turns it on for a game. While no
//! profile changes anything, nothing here runs: no thread is made and the
//! window in front is not looked at on its behalf.

pub mod keeper;
pub mod undo;

use std::collections::BTreeMap;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::store;

/// The file the profiles are kept in.
const FILE: &str = "profiles.json";

/// The most characters the notes for one game hold.
pub const NOTES_LIMIT: usize = 4000;

/// A sound output of this PC.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Output {
    /// The identifier Windows gives it.
    pub id: String,
    /// Its name, kept so it can be named while it is unplugged.
    pub name: String,
}

/// An app that is quieter while the game runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Quieter {
    /// The program's file name, in lower case.
    pub program: String,
    /// The volume it is turned down to, in percent of its own slider.
    pub percent: u8,
}

/// One game's profile.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    /// The sound output Windows uses while the game runs.
    pub output: Option<Output>,
    /// The app that is turned down while the game runs.
    pub quieter: Option<Quieter>,
    /// The Peek reference shown first while the game is in front.
    pub reference: Option<u64>,
    pub notes: String,
}

impl Profile {
    /// Whether anything has to be done when the game starts.
    pub fn changes_sound(&self) -> bool {
        self.output.is_some() || self.quieter.is_some()
    }
}

/// Every game's profile, by the game's Library identifier.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Profiles {
    games: BTreeMap<String, Profile>,
}

impl Profiles {
    pub fn load(data_dir: &Path) -> Self {
        store::load(data_dir, FILE)
    }

    pub fn save(&self, data_dir: &Path) -> io::Result<()> {
        store::save(data_dir, FILE, self)
    }

    pub fn get(&self, game: &str) -> Option<&Profile> {
        self.games.get(game)
    }

    /// Changes one game's profile. A profile with nothing left in it is
    /// forgotten.
    pub fn change(&mut self, game: &str, change: impl FnOnce(&mut Profile)) {
        let mut profile = self.games.remove(game).unwrap_or_default();
        change(&mut profile);
        if profile != Profile::default() {
            self.games.insert(game.to_owned(), profile);
        }
    }

    /// Whether any game's profile has to be acted on when the game starts.
    pub fn any_changes_sound(&self) -> bool {
        self.games.values().any(Profile::changes_sound)
    }
}

/// A program's name for the owner: its file name without the ending, with
/// a capital.
pub fn program_title(program: &str) -> String {
    let stem = program.strip_suffix(".exe").unwrap_or(program);
    let mut letters = stem.chars();
    letters
        .next()
        .map(|first| first.to_uppercase().chain(letters).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_profile_is_kept_between_runs_and_forgotten_when_empty() {
        let dir = tempfile::tempdir().unwrap();
        let mut profiles = Profiles::load(dir.path());
        assert_eq!(profiles, Profiles::default());
        profiles.change("steam:739630", |profile| profile.notes = "Smudge, then walk.\n".into());
        profiles.change("steam:739630", |profile| {
            profile.quieter = Some(Quieter { program: "discord.exe".into(), percent: 45 });
        });
        profiles.save(dir.path()).unwrap();
        let mut again = Profiles::load(dir.path());
        assert_eq!(again, profiles);
        again.change("steam:739630", |profile| *profile = Profile::default());
        assert_eq!(again, Profiles::default());
    }

    #[test]
    fn notes_and_a_reference_alone_leave_nothing_to_do_when_a_game_starts() {
        let mut profiles = Profiles::default();
        profiles.change("a", |profile| {
            profile.notes = "x".into();
            profile.reference = Some(3);
        });
        assert!(!profiles.any_changes_sound());
        profiles.change("b", |profile| {
            profile.output = Some(Output { id: "1".into(), name: "Headset".into() });
        });
        assert!(profiles.any_changes_sound());
    }

    #[test]
    fn a_program_is_named_without_its_ending() {
        assert_eq!(program_title("discord.exe"), "Discord");
        assert_eq!(program_title(""), "");
    }
}
