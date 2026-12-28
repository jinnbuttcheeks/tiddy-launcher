//! Cover pictures for games that have none, found by title.
//!
//! Games that did not come from Steam have no cover. Their titles are
//! looked up in Steam's public shop search and the best result's library
//! cover is downloaded: the one whose name is the game's own, or else the
//! first. The other results are kept, so the owner can step through them
//! when the pick is wrong. Only the game's title is sent.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::model::Game;

/// The record of what was found, kept beside the other data files.
const RECORD: &str = "artwork.json";
/// The folder, inside the data folder, that holds the pictures.
const FOLDER: &str = "artwork";
/// How many candidates are kept for the owner to choose from.
const CANDIDATES: usize = 5;

/// A game in Steam's shop that might be the one meant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Candidate {
    pub appid: u32,
    pub name: String,
}

/// What is known about covers looked up so far, by game id.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Record {
    /// The picture file of each game that has one.
    pub covers: BTreeMap<String, String>,
    /// Candidates kept by an earlier version, which asked the owner instead
    /// of picking. Moved into `candidates` the next time covers are looked up.
    pub unsure: BTreeMap<String, Vec<Candidate>>,
    /// Games for which nothing was found, or the owner said there is none.
    pub none: BTreeSet<String>,
    /// The shop's results for each game looked up, to choose again from.
    pub candidates: BTreeMap<String, Vec<Candidate>>,
    /// The shop item each game's cover was taken from.
    pub chosen: BTreeMap<String, u32>,
    /// Which rules the record was made under; see [`RULES`].
    pub version: u32,
}

/// The current rules: 2 picks the first result when none is exact, and
/// searches again with fewer words when a title finds nothing.
const RULES: u32 = 2;

impl Record {
    fn knows(&self, id: &str) -> bool {
        self.covers.contains_key(id) || self.none.contains(id)
    }

    /// Brings a record made under older rules up to date: games that found
    /// nothing are looked up again, and kept candidates are picked from.
    fn update(&mut self) {
        if self.version >= RULES {
            return;
        }
        self.none.clear();
        let unsure = std::mem::take(&mut self.unsure);
        self.candidates.extend(unsure);
        self.version = RULES;
    }
}

/// The outcome of comparing a title with the shop's results.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Sure(Candidate),
    Unsure(Vec<Candidate>),
    Nothing,
}

/// A title as words to search for: `MortalShell2` becomes `Mortal Shell 2`.
pub fn search_words(title: &str) -> String {
    let mut words = String::new();
    let mut last: Option<char> = None;
    for now in title.chars() {
        if !now.is_alphanumeric() {
            if !words.ends_with(' ') {
                words.push(' ');
            }
            last = None;
            continue;
        }
        if let Some(before) = last {
            let case_break = before.is_lowercase() && now.is_uppercase();
            let digit_break = before.is_alphabetic() != now.is_alphabetic();
            if case_break || digit_break {
                words.push(' ');
            }
        }
        words.push(now);
        last = Some(now);
    }
    words.trim().to_owned()
}

/// A name reduced to what must agree for two names to be the same game:
/// lowercase letters and digits, with `II` read as `2` and so on.
pub fn key(name: &str) -> String {
    search_words(name)
        .split(' ')
        .map(|word| {
            let word = word.to_lowercase();
            match word.as_str() {
                "ii" => "2".to_owned(),
                "iii" => "3".to_owned(),
                "iv" => "4".to_owned(),
                _ => word,
            }
        })
        .collect()
}

/// The searches to try for a title, most exact first: the whole title,
/// then with words taken off the end (`Call of Duty Launcher` finds
/// nothing, `Call of Duty` does). At most three, never fewer than one word.
pub fn searches(title: &str) -> Vec<String> {
    let words = search_words(title);
    let words: Vec<&str> = words.split(' ').filter(|word| !word.is_empty()).collect();
    (0..3)
        .filter(|dropped| words.len() > *dropped)
        .map(|dropped| words[..words.len() - dropped].join(" "))
        .collect()
}

/// The result to take the cover from: the one named like the game when
/// exactly one is, else the first.
pub fn best(title: &str, results: &[Candidate]) -> Option<Candidate> {
    match decide(title, results) {
        Decision::Sure(found) => Some(found),
        _ => results.first().cloned(),
    }
}

/// Picks the result that is the game, if exactly one is.
pub fn decide(title: &str, results: &[Candidate]) -> Decision {
    let wanted = key(title);
    let mut same = results.iter().filter(|result| key(&result.name) == wanted);
    match (same.next(), same.next()) {
        (Some(only), None) => Decision::Sure(only.clone()),
        _ if results.is_empty() => Decision::Nothing,
        _ => Decision::Unsure(results.iter().take(CANDIDATES).cloned().collect()),
    }
}

/// Reads the games out of the shop's search answer.
pub fn parse_search(answer: &str) -> Vec<Candidate> {
    let Ok(answer) = serde_json::from_str::<serde_json::Value>(answer) else {
        return Vec::new();
    };
    answer["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|item| item["type"] == "app")
        .filter_map(|item| {
            Some(Candidate {
                appid: u32::try_from(item["id"].as_u64()?).ok()?,
                name: item["name"].as_str()?.to_owned(),
            })
        })
        .collect()
}

/// Where Steam serves a shop item's pictures from.
const PICTURES: &str = "https://shared.cloudflare.steamstatic.com/store_item_assets/";

/// Reads the address of a game's portrait cover out of the shop's answer
/// about that game.
pub fn parse_cover_address(answer: &str) -> Option<String> {
    let answer = serde_json::from_str::<serde_json::Value>(answer).ok()?;
    let assets = &answer["response"]["store_items"][0]["assets"];
    let format = assets["asset_url_format"].as_str()?;
    let file = assets["library_capsule_2x"]
        .as_str()
        .or_else(|| assets["library_capsule"].as_str())?;
    Some(format!("{PICTURES}{}", format.replace("${FILENAME}", file)))
}

/// Writes `text` so it can stand in a web address.
fn encoded(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => {
                char::from(byte).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

fn search_address(words: &str) -> String {
    format!(
        "https://store.steampowered.com/api/storesearch/?term={}&cc=us&l=en",
        encoded(words)
    )
}

/// The shop's results for a title, trying shorter searches when the whole
/// title finds nothing. `None` when the shop could not be reached at all.
fn search(title: &str) -> Option<Vec<Candidate>> {
    let mut reached = false;
    for words in searches(title) {
        let Some(answer) = download(&search_address(&words)) else {
            continue;
        };
        reached = true;
        let results: Vec<Candidate> = parse_search(&String::from_utf8_lossy(&answer))
            .into_iter()
            .take(CANDIDATES)
            .collect();
        if !results.is_empty() {
            return Some(results);
        }
    }
    reached.then(Vec::new)
}

fn item_address(appid: u32) -> String {
    let ask = format!(
        r#"{{"ids":[{{"appid":{appid}}}],"context":{{"country_code":"US"}},"data_request":{{"include_assets":true}}}}"#
    );
    format!(
        "https://api.steampowered.com/IStoreBrowseService/GetItems/v1?input_json={}",
        encoded(&ask)
    )
}

/// Downloads `address` with the `curl` that ships with Windows, without a
/// console window showing. `None` on any failure.
fn download(address: &str) -> Option<Vec<u8>> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let system = std::env::var_os("SystemRoot").map(PathBuf::from)?;
    let output = std::process::Command::new(system.join("System32").join("curl.exe"))
        // Only ever over HTTPS, redirects included, and nothing larger
        // than a cover picture could be.
        .args([
            "--silent",
            "--fail",
            "--location",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--max-filesize",
            "8000000",
            "--max-time",
            "20",
            address,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    (output.status.success() && !output.stdout.is_empty()).then_some(output.stdout)
}

/// Whether the bytes start like a JPEG or PNG picture.
fn is_picture(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0xFF, 0xD8, 0xFF]) || bytes.starts_with(&[0x89, b'P', b'N', b'G'])
}

/// The picture file name for a game id and the shop item its cover came
/// from. A changed cover gets a new name, so the old picture is not shown
/// from memory.
pub fn file_name(id: &str, appid: u32) -> String {
    let safe: String = id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    // Different ids can read the same once made safe; the length and a sum
    // of the original keep them apart.
    let sum = id.bytes().fold(0_u32, |sum, byte| sum.wrapping_mul(31).wrapping_add(u32::from(byte)));
    let short: String = safe.chars().rev().take(60).collect::<Vec<_>>().into_iter().rev().collect();
    format!("{short}-{sum:08x}-{appid}.jpg")
}

/// Downloads the cover of the shop item `appid` as the picture of game `id`.
fn save_cover(data_dir: &Path, id: &str, appid: u32) -> Option<String> {
    let answer = String::from_utf8(download(&item_address(appid))?).ok()?;
    let picture = download(&parse_cover_address(&answer)?)?;
    if !is_picture(&picture) {
        return None;
    }
    let folder = data_dir.join(FOLDER);
    std::fs::create_dir_all(&folder).ok()?;
    let name = file_name(id, appid);
    std::fs::write(folder.join(&name), picture).ok()?;
    Some(name)
}

/// Changes the record on disk. One change at a time, each starting from what
/// is there now, so that a slow lookup never writes over a choice the owner
/// made while it ran. Nothing in `change` may wait for the network.
fn edit<T>(data_dir: &Path, change: impl FnOnce(&mut Record) -> T) -> Result<T, String> {
    static EDITING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one_at_a_time = EDITING.lock();
    let before: Record = crate::store::load(data_dir, RECORD);
    let mut record = before.clone();
    record.update();
    let result = change(&mut record);
    if record != before {
        crate::store::save(data_dir, RECORD, &record).map_err(|error| error.to_string())?;
    }
    Ok(result)
}

/// Downloads the cover of a shop item for a game. Slow.
fn fetch_cover(data_dir: &Path, id: &str, appid: u32) -> Result<(u32, String), String> {
    save_cover(data_dir, id, appid)
        .map(|name| (appid, name))
        .ok_or_else(|| "That cover could not be downloaded.".to_owned())
}

/// Records a downloaded cover for a game, or that it has none, and removes
/// the picture it had.
fn set_cover(data_dir: &Path, record: &mut Record, id: &str, new: Option<(u32, String)>) {
    let old = record.covers.remove(id);
    record.chosen.remove(id);
    record.none.remove(id);
    if let Some(old) = old.filter(|old| new.as_ref().is_none_or(|(_, name)| name != old)) {
        let _ = std::fs::remove_file(data_dir.join(FOLDER).join(old));
    }
    match new {
        Some((appid, name)) => {
            record.covers.insert(id.to_owned(), name);
            record.chosen.insert(id.to_owned(), appid);
        }
        None => {
            record.none.insert(id.to_owned());
        }
    }
}

/// Gives every game without a cover the one found for it earlier.
pub fn apply(data_dir: &Path, games: &mut [Game]) {
    if games.iter().all(|game| game.cover.is_some()) {
        return;
    }
    let record: Record = crate::store::load(data_dir, RECORD);
    for game in games.iter_mut().filter(|game| game.cover.is_none()) {
        if let Some(name) = record.covers.get(&game.id) {
            let picture = data_dir.join(FOLDER).join(name);
            if picture.is_file() {
                game.cover = Some(picture);
            }
        }
    }
}

/// Looks up a cover for every game that has none and has not been looked
/// up before. Returns whether any cover was downloaded. Slow: it talks to
/// the network, so call it off the drawing thread.
pub fn fetch_missing(data_dir: &Path, games: &[Game]) -> bool {
    let Ok(record) = edit(data_dir, |record| record.clone()) else {
        return false;
    };
    let mut downloaded = false;
    for game in games {
        if game.cover.is_some() || record.knows(&game.id) {
            continue;
        }
        let results = match record.candidates.get(&game.id) {
            Some(kept) => kept.clone(),
            // No answer at all means no network: try again another time.
            None => match search(&game.name) {
                Some(results) => results,
                None => continue,
            },
        };
        // `None`: nothing was found. A cover that was found but did not
        // arrive is tried again another time.
        let cover = best(&game.name, &results).map(|pick| fetch_cover(data_dir, &game.id, pick.appid));
        let added = edit(data_dir, |record| {
            if record.knows(&game.id) {
                // The owner chose one meanwhile.
                return false;
            }
            record.candidates.insert(game.id.clone(), results);
            match cover {
                Some(Ok(cover)) => {
                    set_cover(data_dir, record, &game.id, Some(cover));
                    true
                }
                Some(Err(_)) => false,
                None => {
                    set_cover(data_dir, record, &game.id, None);
                    false
                }
            }
        });
        downloaded |= added == Ok(true);
    }
    downloaded
}

/// What a game's cover can be: each of the shop's results, then no cover.
fn choices(candidates: &[Candidate]) -> Vec<Option<&Candidate>> {
    candidates.iter().map(Some).chain([None]).collect()
}

/// The choice after the current one, going round. A current cover that is
/// not among the results (the owner named it by hand) is followed by the
/// first result.
pub fn after<'a>(candidates: &'a [Candidate], current: Option<u32>) -> Option<&'a Candidate> {
    let choices = choices(candidates);
    let at = choices
        .iter()
        .position(|choice| choice.map(|candidate| candidate.appid) == current);
    let next = at.map_or(0, |at| (at + 1) % choices.len());
    choices[next]
}

/// Changes a game's cover to the next of the shop's results, and after the
/// last to no cover, going round. Returns words for the owner saying what
/// it is now. Slow: it talks to the network.
pub fn change(data_dir: &Path, id: &str, title: &str) -> Result<String, String> {
    let mut record: Record = crate::store::load(data_dir, RECORD);
    record.update();
    let candidates = match record.candidates.get(id) {
        Some(kept) if !kept.is_empty() => kept.clone(),
        _ => search(title).ok_or("The shop could not be reached.")?,
    };
    if candidates.is_empty() {
        return Err(format!("No covers were found for {title}."));
    }
    let next = after(&candidates, record.chosen.get(id).copied());
    let cover = next
        .map(|candidate| fetch_cover(data_dir, id, candidate.appid))
        .transpose()?;
    edit(data_dir, |record| {
        record.candidates.insert(id.to_owned(), candidates.clone());
        set_cover(data_dir, record, id, cover);
    })?;
    Ok(match next {
        Some(candidate) => {
            let place = candidates.iter().position(|c| c == candidate).unwrap_or(0) + 1;
            format!("Cover: {} ({place} of {})", candidate.name, candidates.len())
        }
        None => "No cover".to_owned(),
    })
}

/// Records the owner's answer for a game: the shop item to take the cover
/// from, or `None` for "this game has no cover there".
pub fn choose(data_dir: &Path, id: &str, appid: Option<u32>) -> Result<(), String> {
    let cover = appid
        .map(|appid| fetch_cover(data_dir, id, appid))
        .transpose()?;
    edit(data_dir, |record| set_cover(data_dir, record, id, cover))
}

/// Makes a picture file of the owner's own the cover of a game. The file
/// is copied, so the original can be moved or deleted afterwards. Only
/// JPEG and PNG pictures are taken, since those are what Tiddy can draw.
pub fn set_own(data_dir: &Path, id: &str, picture: &Path) -> Result<(), String> {
    let bytes = std::fs::read(picture).map_err(|error| format!("That file could not be read: {error}"))?;
    if !is_picture(&bytes) {
        return Err("That file is not a JPEG or PNG picture.".to_owned());
    }
    let folder = data_dir.join(FOLDER);
    std::fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
    // Named by its contents, so a different picture is a different file
    // and is not shown from memory in place of the old one.
    let sum = bytes
        .iter()
        .fold(0_u32, |sum, byte| sum.wrapping_mul(31).wrapping_add(u32::from(*byte)));
    let name = file_name(id, 0).replace("-0.jpg", &format!("-own-{sum:08x}.jpg"));
    std::fs::write(folder.join(&name), &bytes).map_err(|error| error.to_string())?;
    edit(data_dir, |record| {
        if let Some(old) = record.covers.insert(id.to_owned(), name.clone())
            && old != name
        {
            let _ = std::fs::remove_file(folder.join(old));
        }
        record.chosen.remove(id);
        record.none.remove(id);
    })
}

/// The record, for showing the owner what is still undecided.
pub fn record(data_dir: &Path) -> Record {
    crate::store::load(data_dir, RECORD)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(appid: u32, name: &str) -> Candidate {
        Candidate {
            appid,
            name: name.to_owned(),
        }
    }

    #[test]
    fn run_together_titles_become_search_words() {
        assert_eq!(search_words("MortalShell2"), "Mortal Shell 2");
        assert_eq!(search_words("CONTROL Resonant"), "CONTROL Resonant");
        assert_eq!(search_words("Cyberpunk 2077"), "Cyberpunk 2077");
        assert_eq!(search_words("CB's Hellraiser - Revival"), "CB s Hellraiser Revival");
    }

    #[test]
    fn names_agree_across_spacing_case_marks_and_roman_numbers() {
        assert_eq!(key("MortalShell2"), key("Mortal Shell II"));
        assert_eq!(key("Black Myth Wukong"), key("Black Myth: Wukong"));
        assert_eq!(key("cyberpunk 2077"), key("Cyberpunk 2077™"));
        assert_ne!(key("Hellraiser"), key("Clive Barker's Hellraiser: Revival"));
    }

    #[test]
    fn only_an_exact_single_match_is_taken_without_asking() {
        let results = [
            candidate(1, "Mortal Shell II"),
            candidate(2, "Mortal Shell II - Open Beta"),
        ];
        assert_eq!(
            decide("MortalShell2", &results),
            Decision::Sure(candidate(1, "Mortal Shell II"))
        );
        let results = [candidate(3, "Clive Barker's Hellraiser: Revival")];
        assert_eq!(decide("Hellraiser", &results), Decision::Unsure(results.to_vec()));
        assert_eq!(decide("Hellraiser", &[]), Decision::Nothing);
        let twins = [candidate(4, "Prey"), candidate(5, "Prey")];
        assert_eq!(decide("Prey", &twins), Decision::Unsure(twins.to_vec()));
    }

    #[test]
    fn a_title_that_finds_nothing_is_searched_again_with_fewer_words() {
        assert_eq!(
            searches("Call of Duty Launcher"),
            ["Call of Duty Launcher", "Call of Duty", "Call of"]
        );
        assert_eq!(searches("Minecraft: Java Edition"), ["Minecraft Java Edition", "Minecraft Java", "Minecraft"]);
        assert_eq!(searches("Raft"), ["Raft"]);
    }

    #[test]
    fn the_cover_comes_from_the_exact_result_or_else_the_first() {
        let results = [
            candidate(2, "Mortal Shell II - Open Beta"),
            candidate(1, "Mortal Shell II"),
        ];
        assert_eq!(best("MortalShell2", &results), Some(candidate(1, "Mortal Shell II")));
        let results = [candidate(3, "Clive Barker's Hellraiser: Revival"), candidate(4, "Medved Hellraiser")];
        assert_eq!(best("Hellraiser", &results), Some(results[0].clone()));
        assert_eq!(best("Hellraiser", &[]), None);
    }

    #[test]
    fn changing_a_cover_steps_through_the_results_then_none_and_round() {
        let results = [candidate(1, "One"), candidate(2, "Two")];
        assert_eq!(after(&results, Some(1)), Some(&results[1]));
        assert_eq!(after(&results, Some(2)), None);
        assert_eq!(after(&results, None), Some(&results[0]));
        // A cover the owner named by hand is followed by the first result.
        assert_eq!(after(&results, Some(99)), Some(&results[0]));
    }

    #[test]
    fn an_older_record_is_looked_up_again_under_the_new_rules() {
        let mut record = Record::default();
        record.none.insert("manual:cod".to_owned());
        record.unsure.insert("manual:hell".to_owned(), vec![candidate(3, "Hellraiser")]);
        record.covers.insert("manual:kept".to_owned(), "kept.jpg".to_owned());
        record.update();
        assert!(!record.knows("manual:cod"));
        assert_eq!(record.candidates["manual:hell"], vec![candidate(3, "Hellraiser")]);
        assert!(record.unsure.is_empty());
        assert!(record.knows("manual:kept"));
        // Once brought up to date, an owner's "no cover" stays.
        record.none.insert("manual:mc".to_owned());
        record.update();
        assert!(record.knows("manual:mc"));
    }

    #[test]
    fn the_shops_answers_are_read() {
        let search = r#"{"total":2,"items":[{"type":"app","name":"Mortal Shell II","id":2584270},{"type":"bundle","name":"A bundle","id":7}]}"#;
        assert_eq!(parse_search(search), vec![candidate(2584270, "Mortal Shell II")]);
        assert!(parse_search("not json").is_empty());

        let item = r#"{"response":{"store_items":[{"assets":{"asset_url_format":"steam/apps/10/${FILENAME}?t=5","library_capsule":"abc/library_capsule.jpg","library_capsule_2x":"abc/library_capsule_2x.jpg"}}]}}"#;
        assert_eq!(
            parse_cover_address(item).unwrap(),
            "https://shared.cloudflare.steamstatic.com/store_item_assets/steam/apps/10/abc/library_capsule_2x.jpg?t=5"
        );
        assert!(parse_cover_address(r#"{"response":{}}"#).is_none());
    }

    #[test]
    fn a_found_cover_is_given_to_its_game_only_when_the_file_is_there() {
        let dir = tempfile::tempdir().unwrap();
        let mut record = Record::default();
        record.covers.insert("manual:1".to_owned(), file_name("manual:1", 7));
        record.covers.insert("manual:2".to_owned(), file_name("manual:2", 7));
        crate::store::save(dir.path(), RECORD, &record).unwrap();
        std::fs::create_dir_all(dir.path().join(FOLDER)).unwrap();
        std::fs::write(dir.path().join(FOLDER).join(file_name("manual:1", 7)), b"x").unwrap();

        let game = |id: &str| Game {
            id: id.to_owned(),
            source: crate::model::Source::Manual,
            name: id.to_owned(),
            cover: None,
            hero: None,
            logo: None,
            launch: crate::model::LaunchSpec::Open { target: PathBuf::new() },
            last_played: None,
            install_dir: None,
            process_name: None,
            missing: false,
        };
        let mut games = vec![game("manual:1"), game("manual:2")];
        apply(dir.path(), &mut games);
        assert!(games[0].cover.as_ref().unwrap().ends_with(file_name("manual:1", 7)));
        assert!(games[1].cover.is_none());
    }

    #[test]
    fn the_owners_own_picture_becomes_the_cover_and_replaces_the_old_one() {
        let dir = tempfile::tempdir().unwrap();
        let png = dir.path().join("mine.png");
        std::fs::write(&png, [0x89, b'P', b'N', b'G', 1, 2, 3]).unwrap();
        set_own(dir.path(), "manual:1", &png).unwrap();
        let first = record(dir.path()).covers["manual:1"].clone();
        assert!(dir.path().join(FOLDER).join(&first).is_file());

        let jpeg = dir.path().join("other.jpg");
        std::fs::write(&jpeg, [0xFF, 0xD8, 0xFF, 9, 9]).unwrap();
        set_own(dir.path(), "manual:1", &jpeg).unwrap();
        let second = record(dir.path()).covers["manual:1"].clone();
        assert_ne!(first, second);
        assert!(!dir.path().join(FOLDER).join(&first).exists());
        assert!(dir.path().join(FOLDER).join(&second).is_file());

        let text = dir.path().join("notes.txt");
        std::fs::write(&text, "not a picture").unwrap();
        assert!(set_own(dir.path(), "manual:1", &text).is_err());
        assert_eq!(record(dir.path()).covers["manual:1"], second);
    }

    #[test]
    fn picture_names_are_safe_and_differ_for_different_games() {
        let one = file_name(r"app:c:\games\a.lnk", 7);
        assert!(one.chars().all(|c| c.is_ascii_alphanumeric() || "_-.".contains(c)));
        assert_ne!(one, file_name(r"app:c:\games/a.lnk", 7));
        assert_ne!(one, file_name(r"app:c:\games\a.lnk", 8));
    }
}
