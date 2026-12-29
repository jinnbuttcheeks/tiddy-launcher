//! Prepare for Gaming: the owner's lists of apps to close before a game,
//! and which apps are never closed that way.
//!
//! The lists start empty and only the owner fills them. An app is known by
//! its program's whole path, never by its name alone, and one that cannot be
//! told for certain stays open.

use serde::{Deserialize, Serialize};

use super::{App, FRAME_HOST, Why};

/// The file they are kept in.
pub const FILE: &str = "prepare.json";

/// An app as the owner chose it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// See [`identity`].
    pub program: String,
    /// What it was called then, for when it is not running.
    pub name: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum List {
    #[default]
    Competitive,
    Casual,
}

impl List {
    pub const ALL: [List; 2] = [List::Competitive, List::Casual];

    pub fn title(self) -> &'static str {
        match self {
            List::Competitive => "Competitive",
            List::Casual => "Casual",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Lists {
    /// The list in use.
    pub list: List,
    competitive: Vec<Entry>,
    casual: Vec<Entry>,
    /// Apps that are never closed together with others.
    pub protected: Vec<Entry>,
}

impl Lists {
    pub fn chosen(&self) -> &[Entry] {
        match self.list {
            List::Competitive => &self.competitive,
            List::Casual => &self.casual,
        }
    }

    pub fn is_chosen(&self, program: &str) -> bool {
        holds(self.chosen(), program)
    }

    pub fn is_protected(&self, program: &str) -> bool {
        holds(&self.protected, program)
    }

    /// Puts an app on the list in use, or takes it off.
    pub fn choose(&mut self, entry: Entry) {
        turn(
            match self.list {
                List::Competitive => &mut self.competitive,
                List::Casual => &mut self.casual,
            },
            entry,
        );
    }

    /// Protects an app, or stops protecting it. Returns whether it is now.
    pub fn protect(&mut self, entry: Entry) -> bool {
        turn(&mut self.protected, entry)
    }
}

fn holds(entries: &[Entry], program: &str) -> bool {
    !program.is_empty() && entries.iter().any(|one| one.program == program)
}

fn turn(entries: &mut Vec<Entry>, entry: Entry) -> bool {
    if entry.program.is_empty() {
        return false;
    }
    let before = entries.len();
    entries.retain(|one| one.program != entry.program);
    let added = entries.len() == before;
    if added {
        entries.push(entry);
    }
    added
}

/// What a program is remembered by: its whole path in lower case, with the
/// version numbers in its folders left out, since an update changes those.
pub fn identity(path: &str) -> String {
    let path = path.to_lowercase();
    let Some((folders, program)) = path.rsplit_once('\\') else {
        return String::new();
    };
    let mut out = String::with_capacity(path.len());
    let mut rest = folders;
    while let Some(at) = rest.find(|c: char| c.is_ascii_digit()) {
        out.push_str(&rest[..at]);
        let number = &rest[at..];
        let end = number
            .find(|c: char| !c.is_ascii_digit() && c != '.')
            .unwrap_or(number.len());
        let number = &number[..end];
        out.push_str(match number.trim_end_matches('.').contains('.') {
            true => "*",
            false => number,
        });
        rest = &rest[at + end..];
    }
    out.push_str(rest);
    out.push('\\');
    out.push_str(program);
    out
}

/// Why an app stays open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stays {
    /// The owner protects it.
    Protected,
    Game,
    /// It comes with Windows.
    Windows,
    Never(Why),
    /// What it is cannot be told for certain.
    Unknown,
}

impl Stays {
    pub fn text(self) -> &'static str {
        match self {
            Stays::Protected => "You protect it",
            Stays::Game => "It is a game",
            Stays::Windows => "It comes with Windows",
            Stays::Unknown => "Windows does not say what it is",
            Stays::Never(Why::Tiddy) => "This is Tiddy",
            Stays::Never(Why::Security) => "It keeps this PC secure",
            Stays::Never(Why::AntiCheat) => "A game's anti-cheat needs it",
            Stays::Never(Why::Shell) => "It draws your desktop",
            Stays::Never(Why::Unknown | Why::Frames) => "Windows does not say what it is",
            Stays::Never(Why::Critical | Why::System | Why::Protected) => "It belongs to Windows",
        }
    }
}

/// Why `app` may not be closed together with others, if so. `game` is
/// whether it is one, or fills the screen as one does.
pub fn stays(app: &App, lists: &Lists, game: bool) -> Option<Stays> {
    let facts = &app.main().facts;
    let never = app.own().into_iter().find_map(|one| one.facts.never);
    // Which Store app is in the window is not known.
    if let Some(why) = never.filter(|why| *why != Why::Frames) {
        return Some(Stays::Never(why));
    }
    let program = identity(&facts.path);
    if program.is_empty() || app.main().key.born == 0 || facts.program == FRAME_HOST {
        Some(Stays::Unknown)
    } else if facts.windows {
        Some(Stays::Windows)
    } else if game {
        Some(Stays::Game)
    } else if lists.is_protected(&program) {
        Some(Stays::Protected)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Facts, Key, Process};
    use super::*;
    use std::sync::Arc;

    fn app(facts: Facts) -> App {
        App {
            windows: Vec::new(),
            processes: vec![Process {
                key: Key { id: 40, born: 9 },
                parent: 0,
                facts: Arc::new(facts),
                cpu: None,
                memory: None,
                io: None,
                gpu: None,
            }],
        }
    }

    fn at(path: &str) -> Facts {
        Facts {
            path: path.to_owned(),
            program: path.rsplit('\\').next().unwrap_or_default().to_lowercase(),
            ..Facts::default()
        }
    }

    fn entry(path: &str) -> Entry {
        Entry {
            program: identity(path),
            name: "It".to_owned(),
        }
    }

    #[test]
    fn an_update_does_not_make_it_another_program() {
        let old = identity(r"C:\Users\A\Discord\app-1.0.9013\Discord.exe");
        assert_eq!(
            old,
            identity(r"c:\users\a\discord\app-1.0.9244\discord.exe")
        );
        let store = r"C:\Program Files\WindowsApps\Music_1.2.3.0_x64__abc1\Music.exe";
        assert_eq!(
            identity(store),
            r"c:\program files\windowsapps\music_*_x64__abc1\music.exe"
        );
        // Another folder is another program, whatever its name.
        assert_ne!(old, identity(r"C:\Temp\Discord.exe"));
        // A plain number is part of a name.
        assert_ne!(identity(r"C:\Game 1\a.exe"), identity(r"C:\Game 2\a.exe"));
        assert_eq!(identity(r"C:\v1.\a.exe"), r"c:\v1.\a.exe");
        assert_eq!(identity(""), "");
        assert_eq!(identity("discord.exe"), "");
    }

    #[test]
    fn nothing_is_chosen_until_the_owner_does() {
        let lists = Lists::default();
        assert!(List::ALL.iter().all(|list| {
            let lists = Lists {
                list: *list,
                ..lists.clone()
            };
            lists.chosen().is_empty()
        }));
        assert!(lists.protected.is_empty());
    }

    #[test]
    fn each_list_keeps_its_own_apps() {
        let mut lists = Lists::default();
        lists.choose(entry(r"C:\a\a.exe"));
        assert!(lists.is_chosen(r"c:\a\a.exe"));
        lists.list = List::Casual;
        assert!(!lists.is_chosen(r"c:\a\a.exe"));
        lists.list = List::Competitive;
        lists.choose(entry(r"C:\a\a.exe"));
        assert!(lists.chosen().is_empty());
        // What has no path is never on a list.
        lists.choose(entry("a.exe"));
        assert!(lists.chosen().is_empty() && !lists.is_chosen(""));
        assert!(!lists.protect(entry("a.exe")));
    }

    #[test]
    fn what_matters_stays_open_even_when_it_is_chosen() {
        let mut lists = Lists::default();
        lists.choose(entry(r"C:\a\a.exe"));
        let plain = app(at(r"C:\a\a.exe"));
        assert_eq!(stays(&plain, &lists, false), None);
        assert_eq!(stays(&plain, &lists, true), Some(Stays::Game));
        assert!(lists.protect(entry(r"C:\a\a.exe")));
        assert_eq!(stays(&plain, &lists, false), Some(Stays::Protected));
        let guarded = app(Facts {
            never: Some(Why::Security),
            ..at(r"C:\a\a.exe")
        });
        assert_eq!(
            stays(&guarded, &lists, false),
            Some(Stays::Never(Why::Security))
        );
        let windows = app(Facts {
            windows: true,
            ..at(r"C:\Windows\notepad.exe")
        });
        assert_eq!(stays(&windows, &lists, false), Some(Stays::Windows));
    }

    #[test]
    fn what_cannot_be_told_stays_open() {
        let lists = Lists::default();
        assert_eq!(
            stays(&app(Facts::default()), &lists, false),
            Some(Stays::Unknown)
        );
        let mut ageless = app(at(r"C:\a\a.exe"));
        ageless.processes[0].key.born = 0;
        assert_eq!(stays(&ageless, &lists, false), Some(Stays::Unknown));
        let framed = app(at(r"C:\Apps\ApplicationFrameHost.exe"));
        assert_eq!(stays(&framed, &lists, false), Some(Stays::Unknown));
    }

    #[test]
    fn the_file_is_read_back_as_it_was_written() {
        let mut lists = Lists {
            list: List::Casual,
            ..Lists::default()
        };
        lists.choose(entry(r"C:\a\a.exe"));
        lists.protect(entry(r"C:\b\b.exe"));
        let text = serde_json::to_string(&lists).unwrap();
        assert_eq!(serde_json::from_str::<Lists>(&text).unwrap(), lists);
        assert_eq!(
            serde_json::from_str::<Lists>("{}").unwrap(),
            Lists::default()
        );
    }
}
