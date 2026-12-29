//! Cover pictures for games that have none, found by title.
//!
//! Games that did not come from Steam have no cover. An app from the
//! Microsoft Store is looked up there by what Windows calls it, so it gets
//! its own cover. Every other title is looked up in the public searches of
//! Steam's shop and the Microsoft Store: the result named like the game
//! gives the cover, or else the first. The other results are kept, so the
//! owner can step through them when the pick is wrong. Only results that
//! have a portrait cover count. Only the game's title, or the Store's name
//! for the app, is sent.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::model::Game;

/// The record of what was found, kept beside the other data files.
const RECORD: &str = "artwork.json";
/// The folder, inside the data folder, that holds the pictures.
const FOLDER: &str = "artwork";
/// How many results are taken from each shop.
const CANDIDATES: usize = 5;

/// A game in a shop that might be the one meant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Candidate {
    /// Its number in Steam's shop. A result of the Microsoft Store has one
    /// made from its picture's address, above any number Steam gives out.
    pub appid: u32,
    pub name: String,
    /// The address of its cover.
    #[serde(default)]
    pub picture: String,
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
/// searches again with fewer words when a title finds nothing. 3 asks the
/// Microsoft Store too and keeps only results that have a cover.
const RULES: u32 = 3;

impl Record {
    fn knows(&self, id: &str) -> bool {
        self.covers.contains_key(id) || self.none.contains(id)
    }

    /// Brings a record made under older rules up to date: games that found
    /// nothing are looked up again.
    fn update(&mut self) {
        if self.version >= RULES {
            return;
        }
        if self.version < 2 {
            self.none.clear();
        } else {
            // Without results nothing was found; with them, "no cover" was
            // the owner's choice.
            let candidates = &self.candidates;
            self.none.retain(|id| candidates.get(id).is_some_and(|found| !found.is_empty()));
        }
        self.unsure.clear();
        // They may have no cover, and do not say where it is.
        self.candidates.clear();
        // Steam does not have these apps: what was found is another game.
        let found: Vec<String> = self.chosen.keys().filter(|id| store_family(id).is_some()).cloned().collect();
        for id in found {
            self.covers.remove(&id);
            self.chosen.remove(&id);
        }
        self.version = RULES;
    }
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

/// The results in the order to offer them: those named like the game first.
/// The first of all is the cover a game is given.
pub fn ranked(title: &str, mut results: Vec<Candidate>) -> Vec<Candidate> {
    let wanted = key(title);
    results.sort_by_key(|result| key(&result.name) != wanted);
    results
}

/// Reads the games' numbers and names out of Steam's search answer.
pub fn parse_search(answer: &str) -> Vec<(u32, String)> {
    let Ok(answer) = serde_json::from_str::<serde_json::Value>(answer) else {
        return Vec::new();
    };
    answer["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|item| item["type"] == "app")
        .filter_map(|item| {
            Some((
                u32::try_from(item["id"].as_u64()?).ok()?,
                item["name"].as_str()?.to_owned(),
            ))
        })
        .collect()
}

/// Where Steam serves a shop item's pictures from.
const PICTURES: &str = "https://shared.cloudflare.steamstatic.com/store_item_assets/";

/// Where the Microsoft Store serves its pictures from.
const STORE_PICTURES: &str = "https://store-images.s-microsoft.com/image/";

/// Reads the address of each game's portrait cover out of Steam's answer
/// about those games. A game without one, as add-ons are, is left out.
pub fn parse_covers(answer: &str) -> BTreeMap<u32, String> {
    let Ok(answer) = serde_json::from_str::<serde_json::Value>(answer) else {
        return BTreeMap::new();
    };
    answer["response"]["store_items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let assets = &item["assets"];
            let format = assets["asset_url_format"].as_str()?;
            let file = assets["library_capsule_2x"]
                .as_str()
                .or_else(|| assets["library_capsule"].as_str())?;
            Some((
                u32::try_from(item["appid"].as_u64()?).ok()?,
                format!("{PICTURES}{}", format.replace("${FILENAME}", file)),
            ))
        })
        .collect()
}

/// Reads the product numbers out of the Microsoft Store's search answer.
pub fn parse_store_search(answer: &str) -> Vec<String> {
    let Ok(answer) = serde_json::from_str::<serde_json::Value>(answer) else {
        return Vec::new();
    };
    answer["Results"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|family| family["Products"].as_array())
        .flatten()
        .filter_map(|product| product["ProductId"].as_str())
        .filter(|id| !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric()))
        .map(str::to_owned)
        .collect()
}

/// Reads the games that have a portrait cover out of the Microsoft Store's
/// answer about its products. In-game money and add-ons are left out.
pub fn parse_store_products(answer: &str) -> Vec<Candidate> {
    let Ok(answer) = serde_json::from_str::<serde_json::Value>(answer) else {
        return Vec::new();
    };
    answer["Products"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|product| matches!(product["ProductKind"].as_str(), Some("Game" | "Application")))
        .filter_map(|product| {
            let words = &product["LocalizedProperties"][0];
            let poster = words["Images"]
                .as_array()?
                .iter()
                .find(|image| image["ImagePurpose"] == "Poster")?["Uri"]
                .as_str()?;
            // The size a cover is drawn at, at most; the original can be
            // several megabytes.
            let picture = format!("https:{poster}?q=90&w=600&h=900");
            Some(Candidate {
                appid: store_number(poster),
                name: words["ProductTitle"].as_str()?.to_owned(),
                picture,
            })
        })
        .filter(|candidate| is_known_address(&candidate.picture))
        .collect()
}

/// The number a Microsoft Store result goes by.
fn store_number(address: &str) -> u32 {
    let sum = address
        .bytes()
        .fold(0_u32, |sum, byte| sum.wrapping_mul(31).wrapping_add(u32::from(byte)));
    sum | 0x8000_0000
}

/// The Store's name for the app a game was made from ("package family"),
/// for a game whose app came from the Microsoft Store.
fn store_family(id: &str) -> Option<&str> {
    let rest = id.strip_prefix(r"app:shell:appsfolder\")?;
    let (family, _) = rest.split_once('!')?;
    let known = |c: char| c.is_ascii_alphanumeric() || "._-".contains(c);
    (family.contains('_') && family.chars().all(known)).then_some(family)
}

/// Whether a picture's address is at one of the two shops. The record it is
/// kept in is a file that any program can change.
fn is_known_address(address: &str) -> bool {
    address.starts_with(PICTURES) || address.starts_with(STORE_PICTURES)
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

/// Steam's results for some words that have a cover. `None` when its shop
/// could not be reached.
fn search_steam(words: &str) -> Option<Vec<Candidate>> {
    let answer = download(&search_address(words))?;
    let mut found = parse_search(&String::from_utf8_lossy(&answer));
    found.truncate(CANDIDATES);
    if found.is_empty() {
        return Some(Vec::new());
    }
    let appids: Vec<u32> = found.iter().map(|(appid, _)| *appid).collect();
    let answer = download(&items_address(&appids))?;
    let mut covers = parse_covers(&String::from_utf8_lossy(&answer));
    Some(
        found
            .into_iter()
            .filter_map(|(appid, name)| {
                let picture = covers.remove(&appid)?;
                Some(Candidate { appid, name, picture })
            })
            .collect(),
    )
}

const STORE: &str = "https://displaycatalog.mp.microsoft.com/v7.0/";

/// The Microsoft Store's results for some words that have a cover. `None`
/// when it could not be reached.
fn search_store(words: &str) -> Option<Vec<Candidate>> {
    let answer = download(&format!(
        "{STORE}productFamilies/autosuggest?market=US&languages=en-US&query={}&productFamilyNames=Games&topProducts={CANDIDATES}",
        encoded(words)
    ))?;
    let mut ids = parse_store_search(&String::from_utf8_lossy(&answer));
    ids.truncate(CANDIDATES);
    if ids.is_empty() {
        return Some(Vec::new());
    }
    let answer = download(&format!(
        "{STORE}products?bigIds={}&market=US&languages=en-US&fieldsTemplate=Details",
        ids.join(",")
    ))?;
    let mut found = parse_store_products(&String::from_utf8_lossy(&answer));
    // Editions of one game often share their picture.
    let mut seen = BTreeSet::new();
    found.retain(|candidate| seen.insert(candidate.appid));
    Some(found)
}

/// The app with this name in the Microsoft Store. `None` when the Store
/// could not be reached or does not know it.
fn store_app(family: &str) -> Option<Candidate> {
    let answer = download(&format!(
        "{STORE}products/lookup?alternateId=PackageFamilyName&value={}&market=US&languages=en-US&fieldsTemplate=Details",
        encoded(family)
    ))?;
    parse_store_products(&String::from_utf8_lossy(&answer)).into_iter().next()
}

/// What the shops have for a game, best first: the app itself when it came
/// from the Microsoft Store, then what its title finds, trying shorter
/// searches when the whole title finds nothing. `None` when neither shop
/// could be reached.
fn search(id: &str, title: &str) -> Option<Vec<Candidate>> {
    let own = store_family(id).and_then(store_app);
    let mut reached = own.is_some();
    let mut results = Vec::new();
    for words in searches(title) {
        // Both at once: each takes a second or so.
        let (steam, store) = std::thread::scope(|scope| {
            let steam = scope.spawn(|| search_steam(&words));
            let store = search_store(&words);
            (steam.join().ok().flatten(), store)
        });
        reached |= steam.is_some() || store.is_some();
        // Compared with the words that found them, so that `Call of Duty
        // Launcher` gets `Call of Duty` and not the newest of its games.
        results = ranked(&words, steam.into_iter().chain(store).flatten().collect());
        if !results.is_empty() {
            break;
        }
    }
    if let Some(own) = own {
        results.retain(|result| result.appid != own.appid);
        results.insert(0, own);
    }
    reached.then_some(results)
}

fn items_address(appids: &[u32]) -> String {
    let ids: Vec<String> = appids.iter().map(|appid| format!(r#"{{"appid":{appid}}}"#)).collect();
    let ids = ids.join(",");
    let ask = format!(
        r#"{{"ids":[{ids}],"context":{{"country_code":"US"}},"data_request":{{"include_assets":true}}}}"#
    );
    format!(
        "https://api.steampowered.com/IStoreBrowseService/GetItems/v1?input_json={}",
        encoded(&ask)
    )
}

/// Downloads `address`, if it is no larger than a cover picture could be.
/// `None` on any failure.
fn download(address: &str) -> Option<Vec<u8>> {
    crate::fetch::get(address, 8_000_000, 20)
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

/// Downloads the cover at `address` as the picture of game `id`.
fn save_cover(data_dir: &Path, id: &str, appid: u32, address: &str) -> Option<String> {
    if !is_known_address(address) {
        return None;
    }
    let picture = download(address)?;
    if !is_picture(&picture) {
        return None;
    }
    let folder = data_dir.join(FOLDER);
    std::fs::create_dir_all(&folder).ok()?;
    let name = file_name(id, appid);
    // Under another name first, so that a cover cut short never shows.
    let unfinished = folder.join(format!("{name}.tmp"));
    std::fs::write(&unfinished, picture).ok()?;
    std::fs::rename(unfinished, folder.join(&name)).ok()?;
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
    // Covers the newer rules no longer trust.
    for (id, name) in &before.covers {
        if !record.covers.contains_key(id) {
            let _ = std::fs::remove_file(data_dir.join(FOLDER).join(name));
        }
    }
    let result = change(&mut record);
    if record != before {
        crate::store::save(data_dir, RECORD, &record).map_err(|error| error.to_string())?;
    }
    Ok(result)
}

/// Downloads the cover of a result for a game. Slow.
fn fetch_cover(data_dir: &Path, id: &str, from: &Candidate) -> Option<(u32, String)> {
    save_cover(data_dir, id, from.appid, &from.picture).map(|name| (from.appid, name))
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
    let mut record: Record = crate::store::load(data_dir, RECORD);
    record.update();
    for game in games.iter_mut().filter(|game| game.cover.is_none()) {
        if let Some(name) = record.covers.get(&game.id) {
            let picture = data_dir.join(FOLDER).join(name);
            if picture.is_file() {
                game.cover = Some(picture);
            }
        }
    }
}

/// What came of looking for covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Fetched {
    /// Some cover was downloaded.
    pub any: bool,
    /// Some game is to be looked up another time, for want of a network.
    pub again: bool,
}

/// Looks up a cover for every game that has none and has not been looked
/// up before. Slow: it talks to the network, so call it off the drawing
/// thread.
pub fn fetch_missing(data_dir: &Path, games: &[Game]) -> Fetched {
    fetch_missing_with(data_dir, games, &search)
}

fn fetch_missing_with(
    data_dir: &Path,
    games: &[Game],
    search: &dyn Fn(&str, &str) -> Option<Vec<Candidate>>,
) -> Fetched {
    let Ok(record) = edit(data_dir, |record| record.clone()) else {
        return Fetched { any: false, again: true };
    };
    let mut fetched = Fetched::default();
    for game in games {
        if game.cover.is_some() || record.knows(&game.id) {
            continue;
        }
        let results = match record.candidates.get(&game.id) {
            Some(kept) => kept.clone(),
            // No answer at all means no network: try again another time.
            None => match search(&game.id, &game.name) {
                Some(results) => results,
                None => {
                    fetched.again = true;
                    continue;
                }
            },
        };
        // The first that arrives. If something was found but nothing
        // arrives, it is tried again another time.
        let cover = results.iter().find_map(|result| fetch_cover(data_dir, &game.id, result));
        let nothing = results.is_empty();
        fetched.again |= cover.is_none() && !nothing;
        let added = edit(data_dir, |record| {
            if record.knows(&game.id) {
                // The owner chose one meanwhile.
                return false;
            }
            record.candidates.insert(game.id.clone(), results);
            match cover {
                Some(cover) => {
                    set_cover(data_dir, record, &game.id, Some(cover));
                    true
                }
                None => {
                    if nothing {
                        set_cover(data_dir, record, &game.id, None);
                    }
                    false
                }
            }
        });
        fetched.any |= added == Ok(true);
    }
    fetched
}

/// What to change a game's cover to, in the order to try: each of the
/// results after the current one, then no cover, going round to the one
/// before it. A current cover that is not among the results (the owner named
/// it by hand) is followed by the first.
pub fn following(candidates: &[Candidate], current: Option<u32>) -> Vec<Option<&Candidate>> {
    let mut choices: Vec<Option<&Candidate>> = candidates.iter().map(Some).chain([None]).collect();
    let at = choices
        .iter()
        .position(|choice| choice.map(|candidate| candidate.appid) == current);
    if let Some(at) = at {
        choices.rotate_left(at);
        choices.remove(0);
    }
    choices
}

/// The first of `choices` that works, given what fetches a cover. One that
/// does not arrive is passed over, so it can never keep the owner from the
/// ones after it; but then "no cover" is too, or a lost connection would
/// take the cover away. `None` when nothing worked.
fn first_that_works<'a, T>(
    choices: &[Option<&'a Candidate>],
    mut fetch: impl FnMut(&Candidate) -> Option<T>,
) -> Option<Option<(&'a Candidate, T)>> {
    let mut failed = false;
    for choice in choices {
        match choice {
            Some(candidate) => match fetch(candidate) {
                Some(cover) => return Some(Some((candidate, cover))),
                None => failed = true,
            },
            None if !failed => return Some(None),
            None => {}
        }
    }
    None
}

/// Changes a game's cover to the next of the shops' results, and after the
/// last to no cover, going round. Returns words for the owner saying what
/// it is now. Slow: it talks to the network.
pub fn change(data_dir: &Path, id: &str, title: &str) -> Result<String, String> {
    let mut record: Record = crate::store::load(data_dir, RECORD);
    record.update();
    let candidates = match record.candidates.get(id) {
        Some(kept) if !kept.is_empty() => kept.clone(),
        _ => search(id, title).ok_or("The cover search could not be reached. Is the PC online?")?,
    };
    if candidates.is_empty() {
        return Err(format!("No covers were found for {title}. You can use your own picture."));
    }
    let choices = following(&candidates, record.chosen.get(id).copied());
    let Some(next) = first_that_works(&choices, |candidate| fetch_cover(data_dir, id, candidate)) else {
        // The addresses kept may be out of date: search again next time.
        edit(data_dir, |record| record.candidates.remove(id))?;
        return Err("No other cover could be downloaded. Is the PC online?".to_owned());
    };
    let words = match &next {
        Some((candidate, _)) => {
            let place = candidates.iter().position(|c| c == *candidate).unwrap_or(0) + 1;
            format!("Cover: {} ({place} of {})", candidate.name, candidates.len())
        }
        None => "No cover".to_owned(),
    };
    edit(data_dir, |record| {
        record.candidates.insert(id.to_owned(), candidates.clone());
        set_cover(data_dir, record, id, next.map(|(_, cover)| cover));
    })?;
    Ok(words)
}

/// Records the owner's answer for a game: the shop item to take the cover
/// from, or `None` for "this game has no cover there".
pub fn choose(data_dir: &Path, id: &str, appid: Option<u32>) -> Result<(), String> {
    let cover = appid
        .map(|appid| {
            let answer = download(&items_address(&[appid]))?;
            let address = parse_covers(&String::from_utf8_lossy(&answer)).remove(&appid)?;
            Some((appid, save_cover(data_dir, id, appid, &address)?))
        })
        .map(|cover| cover.ok_or("That cover could not be downloaded."))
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
            picture: format!("{PICTURES}{appid}.jpg"),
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
    fn a_search_without_a_network_is_to_be_made_again() {
        let dir = tempfile::tempdir().unwrap();
        let games = [Game {
            id: "manual:a".into(),
            source: crate::model::Source::Manual,
            name: "A".into(),
            cover: None,
            hero: None,
            logo: None,
            launch: crate::model::LaunchSpec::Open { target: std::path::PathBuf::new() },
            last_played: None,
            install_dir: None,
            process_name: None,
            missing: false,
        }];
        let offline = fetch_missing_with(dir.path(), &games, &|_, _| None);
        assert_eq!(offline, Fetched { any: false, again: true });
        // An answer that nothing is known settles it.
        let nothing = fetch_missing_with(dir.path(), &games, &|_, _| Some(Vec::new()));
        assert_eq!(nothing, Fetched::default());
        let asked = std::cell::Cell::new(false);
        fetch_missing_with(dir.path(), &games, &|_, _| {
            asked.set(true);
            None
        });
        assert!(!asked.get());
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
    fn results_named_like_the_game_come_first() {
        let results = vec![
            candidate(2, "Mortal Shell II - Open Beta"),
            candidate(1, "Mortal Shell II"),
        ];
        let order: Vec<u32> = ranked("MortalShell2", results).iter().map(|c| c.appid).collect();
        assert_eq!(order, [1, 2]);
        let results = vec![candidate(3, "Clive Barker's Hellraiser: Revival"), candidate(4, "Medved Hellraiser")];
        assert_eq!(ranked("Hellraiser", results.clone()), results);
    }

    #[test]
    fn changing_a_cover_steps_through_the_results_then_none_and_round() {
        let results = [candidate(1, "One"), candidate(2, "Two")];
        let (one, two) = (Some(&results[0]), Some(&results[1]));
        assert_eq!(following(&results, Some(1)), [two, None]);
        assert_eq!(following(&results, Some(2)), [None, one]);
        assert_eq!(following(&results, None), [one, two]);
        // A cover the owner named by hand is followed by the first result.
        assert_eq!(following(&results, Some(99)), [one, two, None]);
    }

    #[test]
    fn a_cover_that_does_not_arrive_is_passed_over() {
        let results = [candidate(1, "One"), candidate(2, "Two"), candidate(3, "Three")];
        let working = |good: &'static [u32], current| {
            first_that_works(&following(&results, current), |c| good.contains(&c.appid).then_some(()))
                .map(|next| next.map(|(c, ())| c.appid))
        };
        // From the first, the second is dead: the third, not an error.
        assert_eq!(working(&[1, 3], Some(1)), Some(Some(3)));
        // The last ones are dead: round to the first, not to no cover.
        assert_eq!(working(&[1, 2], Some(2)), Some(Some(1)));
        assert_eq!(working(&[1, 2, 3], Some(3)), Some(None));
        // Offline: the cover stays as it is.
        assert_eq!(working(&[], Some(1)), None);
    }

    #[test]
    fn an_older_record_is_looked_up_again_under_the_new_rules() {
        let java = r"app:shell:appsfolder\microsoft.minecraftjavaedition_8wekyb3d8bbwe!game";
        let mut record = Record { version: 2, ..Record::default() };
        for (id, appid) in [(java, 1928870), ("manual:cod", 1938090)] {
            record.covers.insert(id.to_owned(), file_name(id, appid));
            record.chosen.insert(id.to_owned(), appid);
            record.candidates.insert(id.to_owned(), vec![candidate(appid, "A game")]);
        }
        record.covers.insert("manual:own".to_owned(), "own.jpg".to_owned());
        record.none.insert("manual:nothing".to_owned());
        record.none.insert("manual:refused".to_owned());
        record.candidates.insert("manual:refused".to_owned(), vec![candidate(3, "Hellraiser")]);
        record.update();
        // A Store app was given some other game's cover; the rest stay.
        assert!(!record.knows(java));
        assert!(record.knows("manual:cod") && record.knows("manual:own"));
        assert!(!record.knows("manual:nothing"));
        assert!(record.knows("manual:refused"));
        assert!(record.candidates.is_empty());
        // Once brought up to date, nothing is dropped again.
        record.covers.insert(java.to_owned(), "java.jpg".to_owned());
        record.chosen.insert(java.to_owned(), 5);
        record.update();
        assert!(record.knows(java));
    }

    #[test]
    fn steams_answers_are_read_and_results_without_a_cover_left_out() {
        let search = r#"{"total":2,"items":[{"type":"app","name":"Mortal Shell II","id":2584270},{"type":"bundle","name":"A bundle","id":7}]}"#;
        assert_eq!(parse_search(search), vec![(2584270, "Mortal Shell II".to_owned())]);
        assert!(parse_search("not json").is_empty());

        let items = r#"{"response":{"store_items":[
            {"appid":10,"assets":{"asset_url_format":"steam/apps/10/${FILENAME}?t=5","library_capsule":"abc/library_capsule.jpg","library_capsule_2x":"abc/library_capsule_2x.jpg"}},
            {"appid":11,"assets":{"asset_url_format":"steam/apps/11/${FILENAME}?t=5","header":"header.jpg"}}]}}"#;
        let covers = parse_covers(items);
        assert_eq!(covers.len(), 1);
        assert_eq!(
            covers[&10],
            "https://shared.cloudflare.steamstatic.com/store_item_assets/steam/apps/10/abc/library_capsule_2x.jpg?t=5"
        );
        assert!(parse_covers(r#"{"response":{}}"#).is_empty());
    }

    #[test]
    fn the_microsoft_stores_answers_are_read() {
        let search = r#"{"Results":[{"Products":[{"ProductId":"9PMF91N3LZ3M"},{"ProductId":"a&b"}]}]}"#;
        assert_eq!(parse_store_search(search), ["9PMF91N3LZ3M"]);
        let product = |kind: &str, purpose: &str, host: &str| {
            format!(
                r#"{{"ProductKind":"{kind}","LocalizedProperties":[{{"ProductTitle":"Roblox","Images":[{{"ImagePurpose":"Logo","Uri":"//x"}},{{"ImagePurpose":"{purpose}","Uri":"//{host}/image/apps.1"}}]}}]}}"#
            )
        };
        let host = "store-images.s-microsoft.com";
        let answer = format!(
            r#"{{"Products":[{},{},{},{}]}}"#,
            product("Game", "Poster", host),
            product("Consumable", "Poster", host),
            product("Game", "Tile", host),
            product("Game", "Poster", "elsewhere.example"),
        );
        let found = parse_store_products(&answer);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].picture, "https://store-images.s-microsoft.com/image/apps.1?q=90&w=600&h=900");
        assert!(found[0].appid >= 0x8000_0000);
    }

    #[test]
    fn a_store_app_is_known_by_its_name_in_windows() {
        let family = |id| store_family(id);
        assert_eq!(
            family(r"app:shell:appsfolder\microsoft.minecraftuwp_8wekyb3d8bbwe!game"),
            Some("microsoft.minecraftuwp_8wekyb3d8bbwe")
        );
        assert_eq!(family(r"app:shell:appsfolder\com.squirrel.discord.discord"), None);
        assert_eq!(family(r"app:c:\games\a.lnk"), None);
        assert_eq!(family("manual:1"), None);
    }

    /// Asks the real shops, so it is not part of the ordinary run:
    /// `cargo test --lib the_real_shops -- --ignored --nocapture`.
    #[test]
    #[ignore = "talks to the network"]
    fn the_real_shops_have_covers_for_these() {
        let games = [
            (r"app:shell:appsfolder\microsoft.minecraftjavaedition_8wekyb3d8bbwe!game", "Minecraft: Java Edition"),
            (r"app:shell:appsfolder\microsoft.minecraftuwp_8wekyb3d8bbwe!game", "Minecraft for Windows"),
            ("manual:cod", "Call of Duty Launcher"),
            ("manual:roblox", "Roblox Player"),
        ];
        std::thread::scope(|scope| {
            for (id, title) in games {
                scope.spawn(move || {
                    let dir = tempfile::tempdir().unwrap();
                    let started = std::time::Instant::now();
                    // Twice round, so every result is asked for.
                    let count = search(id, title).unwrap().len();
                    for _ in 0..count + 2 {
                        let said = change(dir.path(), id, title);
                        println!("{title}: {said:?} at {:.1} s", started.elapsed().as_secs_f32());
                        assert!(said.is_ok());
                    }
                });
            }
        });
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
            launch: crate::model::LaunchSpec::Open { target: std::path::PathBuf::new() },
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
