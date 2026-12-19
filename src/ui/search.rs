//! Ranking games and apps against what the owner has typed.

/// Something that can be found by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry<'a> {
    pub name: &'a str,
    pub is_game: bool,
}

/// How well `name` matches `query`; higher is better, `None` is no match.
/// Both are compared without regard to case.
fn score(name: &str, query: &str) -> Option<u8> {
    let name = name.to_lowercase();
    if name.starts_with(query) {
        // The name begins with what was typed.
        return Some(3);
    }
    let starts_a_word = name
        .split(|c: char| !c.is_alphanumeric())
        .any(|word| word.starts_with(query));
    if starts_a_word {
        return Some(2);
    }
    name.contains(query).then_some(1)
}

/// The positions in `entries` that match `query`, best first. Ties go to
/// games before apps, then to shorter names, then alphabetically. An empty
/// query matches nothing.
pub fn rank(query: &str, entries: &[Entry<'_>]) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Vec::new();
    }
    let mut found: Vec<(u8, usize)> = entries
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| score(entry.name, &query).map(|score| (score, index)))
        .collect();
    found.sort_by(|&(score_a, a), &(score_b, b)| {
        let (a, b) = (&entries[a], &entries[b]);
        score_b
            .cmp(&score_a)
            .then_with(|| b.is_game.cmp(&a.is_game))
            .then_with(|| a.name.len().cmp(&b.name.len()))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    found.into_iter().map(|(_, index)| index).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(name: &str) -> Entry<'_> {
        Entry {
            name,
            is_game: true,
        }
    }

    fn app(name: &str) -> Entry<'_> {
        Entry {
            name,
            is_game: false,
        }
    }

    fn names<'a>(query: &str, entries: &[Entry<'a>]) -> Vec<&'a str> {
        rank(query, entries)
            .into_iter()
            .map(|index| entries[index].name)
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
    fn an_empty_query_finds_nothing() {
        let entries = [game("Raft")];
        assert!(rank("", &entries).is_empty());
        assert!(rank("   ", &entries).is_empty());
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
        assert!(rank("zzz", &entries).is_empty());
    }
}
