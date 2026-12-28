//! Ranking games and apps against what the owner has typed.

/// The names that can be found, made ready once so that a keystroke only
/// has to look through them.
#[derive(Debug, Clone, Default)]
pub struct Index {
    /// Every name in lower case with its place among all the entries, in
    /// the order that ties are settled: games before apps, then shorter
    /// names, then alphabetically.
    names: Vec<(String, usize)>,
}

impl Index {
    /// Makes an index of games and apps. A result is a place in `games`, or
    /// the number of games plus a place in `apps`.
    pub fn new<'a>(
        games: impl IntoIterator<Item = &'a str>,
        apps: impl IntoIterator<Item = &'a str>,
    ) -> Self {
        let mut entries: Vec<(bool, usize, String, usize)> = games
            .into_iter()
            .map(|name| (false, name))
            .chain(apps.into_iter().map(|name| (true, name)))
            .enumerate()
            .map(|(place, (is_app, name))| (is_app, name.len(), name.to_lowercase(), place))
            .collect();
        entries.sort_unstable();
        Self {
            names: entries
                .into_iter()
                .map(|(_, _, name, place)| (name, place))
                .collect(),
        }
    }

    /// Up to `most` entries that match `query`, best first: names that begin
    /// with it, then names with a word that does, then names it is short for
    /// ("pz" for Project Zomboid, "mc" for Minecraft), then names that hold
    /// it anywhere. Case makes no difference. An empty query matches nothing.
    pub fn find(&self, query: &str, most: usize) -> Vec<usize> {
        let query = query.trim().to_lowercase();
        if query.is_empty() {
            return Vec::new();
        }
        // The names are in order already, so the first ones found of each
        // kind are the best of that kind.
        let mut found: [Vec<usize>; 5] = Default::default();
        for (name, place) in &self.names {
            let short = || short_for(name, &query).map(|initials| if initials { 2 } else { 3 });
            let Some(kind) = (match kind_of_match(name, &query) {
                Some(4) => short().or(Some(4)),
                None => short(),
                kind => kind,
            }) else {
                continue;
            };
            if found[kind].len() < most {
                found[kind].push(*place);
                if kind == 0 && found[0].len() == most {
                    break;
                }
            }
        }
        // Two letters are a short name; three or four that begin a name are
        // more likely its beginning, and then looser matches only distract.
        if query.len() > 2 && !(found[0].is_empty() && found[1].is_empty()) {
            found[3].clear();
        }
        let mut best = found.concat();
        best.truncate(most);
        best
    }
}

/// How `name` matches `query`: 0 at its start, 1 at the start of a later
/// word, 4 elsewhere. Both are in lower case.
fn kind_of_match(name: &str, query: &str) -> Option<usize> {
    let first = name.find(query)?;
    if first == 0 {
        return Some(0);
    }
    let starts_a_word = name[first..].match_indices(query).any(|(at, _)| {
        name[..first + at]
            .chars()
            .next_back()
            .is_none_or(|before| !before.is_alphanumeric())
    });
    Some(if starts_a_word { 1 } else { 4 })
}

/// Whether `query`, two to four letters, is short for `name`: the first
/// letters of its words (`Some(true)`), or its first letter and others that
/// follow in its first word (`Some(false)`). Both are in lower case.
fn short_for(name: &str, query: &str) -> Option<bool> {
    let letters = query.as_bytes();
    if !(2..=4).contains(&letters.len())
        || name.as_bytes().first() != letters.first()
        || !letters.iter().all(u8::is_ascii_alphanumeric)
    {
        return None;
    }
    let words = || name.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty());
    let mut initials = words().filter_map(|word| word.bytes().next());
    if letters.iter().all(|letter| initials.next() == Some(*letter)) {
        return Some(true);
    }
    let mut first = words().next()?.bytes();
    letters
        .iter()
        .all(|letter| first.any(|have| have == *letter))
        .then_some(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    enum Entry<'a> {
        Game(&'a str),
        App(&'a str),
    }
    use Entry::{App as app, Game as game};

    fn index(entries: &[Entry<'_>]) -> Index {
        Index::new(
            entries.iter().filter_map(|entry| match entry {
                game(name) => Some(*name),
                app(_) => None,
            }),
            entries.iter().filter_map(|entry| match entry {
                app(name) => Some(*name),
                game(_) => None,
            }),
        )
    }

    fn names<'a>(query: &str, entries: &[Entry<'a>]) -> Vec<&'a str> {
        let of_kind = |games: bool| {
            entries.iter().filter_map(move |entry| match entry {
                game(name) if games => Some(*name),
                app(name) if !games => Some(*name),
                _ => None,
            })
        };
        let all: Vec<&str> = of_kind(true).chain(of_kind(false)).collect();
        index(entries)
            .find(query, 100)
            .into_iter()
            .map(|place| all[place])
            .collect()
    }

    #[test]
    fn a_name_that_starts_with_the_query_comes_first() {
        let entries = [app("Notepad dot"), game("Dota 2"), app("Anecdote")];
        assert_eq!(
            names("dot", &entries),
            ["Dota 2", "Notepad dot", "Anecdote"]
        );
    }

    #[test]
    fn the_start_of_a_later_word_beats_the_middle_of_a_word() {
        let entries = [app("Screwdriver"), app("Google Drive")];
        assert_eq!(names("dri", &entries), ["Google Drive", "Screwdriver"]);
    }

    #[test]
    fn matching_ignores_case_and_surrounding_spaces() {
        let entries = [game("Raft"), app("Brave")];
        assert_eq!(names("  RAF ", &entries), ["Raft"]);
        assert_eq!(names("bRaVe", &entries), ["Brave"]);
    }

    #[test]
    fn short_names_find_what_they_stand_for() {
        let entries = [
            game("Minecraft"),
            game("Project Zomboid"),
            app("Discord"),
            app("Podcasts"),
            app("Brave"),
        ];
        assert_eq!(names("mc", &entries), ["Minecraft"]);
        assert_eq!(names("pz", &entries), ["Project Zomboid"]);
        assert_eq!(names("dc", &entries), ["Discord", "Podcasts"]);
        assert_eq!(names("br", &entries), ["Brave"]);
        // Not from the middle of a name, nor out of order.
        assert!(names("cm", &entries).is_empty());
        // The beginning of a name leaves looser matches out.
        let entries = [game("Raft"), app("Radio Fun")];
        assert_eq!(names("raf", &entries), ["Raft"]);
        assert_eq!(names("rf", &entries), ["Radio Fun", "Raft"]);
    }

    #[test]
    fn an_empty_query_finds_nothing() {
        let entries = [game("Raft")];
        assert!(names("", &entries).is_empty());
        assert!(names("   ", &entries).is_empty());
    }

    #[test]
    fn games_come_before_apps_on_an_equal_match() {
        let entries = [app("Steam"), game("Steamworld")];
        assert_eq!(names("steam", &entries), ["Steamworld", "Steam"]);
    }

    #[test]
    fn shorter_names_win_among_equals_then_alphabetical() {
        let entries = [app("Discord Canary"), app("Discord"), app("Disco")];
        assert_eq!(
            names("dis", &entries),
            ["Disco", "Discord", "Discord Canary"]
        );
    }

    #[test]
    fn something_that_does_not_match_is_left_out() {
        let entries = [game("Raft"), app("Brave")];
        assert!(names("zzz", &entries).is_empty());
    }

    #[test]
    fn only_as_many_as_asked_for_and_the_best_ones() {
        let entries = [app("Red Star"), app("Starfield"), app("Restart"), game("Starbound")];
        assert_eq!(index(&entries).find("star", 2), [0, 2]);
        assert_eq!(names("star", &entries), ["Starbound", "Starfield", "Red Star", "Restart"]);
    }
}
