//! The owner's references: web pages kept for every game ("global") and for
//! one game at a time, stored as `peek.json` beside Tiddy's other data.
//!
//! A game is keyed the way the Library knows it (`steam:440`,
//! `manual:...`). Each list is kept in the owner's order, one entry of a
//! list may be its default, and each entry remembers where and how its
//! panel was last shown.

use std::collections::BTreeMap;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};

/// The file the references are kept in, in the data folder.
pub const FILE: &str = "peek.json";

/// The version written into new files.
pub const VERSION: u32 = 1;

/// Longest address accepted, in characters.
pub const MAX_ADDRESS: usize = 2048;
/// Longest name accepted, in characters.
pub const MAX_NAME: usize = 80;

/// Every reference the owner has saved.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct References {
    pub version: u32,
    /// The identifier the next new reference gets.
    pub next_id: u64,
    /// References offered whatever is running.
    pub global: Vec<Reference>,
    /// References for one game, by the game's Library identifier.
    pub games: BTreeMap<String, Vec<Reference>>,
}

impl Default for References {
    fn default() -> Self {
        Self {
            version: VERSION,
            next_id: 1,
            global: Vec::new(),
            games: BTreeMap::new(),
        }
    }
}

/// One saved page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Reference {
    pub id: u64,
    pub name: String,
    /// An `https://`, `http://` or `file:///` address, checked by
    /// [`validate_address`].
    pub address: String,
    /// Opened by the shortcuts when nothing else is chosen. At most one per
    /// list.
    pub default: bool,
    /// Where and how its panel was last shown.
    #[serde(deserialize_with = "lenient")]
    pub placement: Placement,
}

impl Default for Reference {
    fn default() -> Self {
        Self {
            id: 0,
            name: String::new(),
            address: String::new(),
            default: false,
            placement: Placement::default(),
        }
    }
}

/// Where a pinned panel sits and how it looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Placement {
    #[serde(deserialize_with = "lenient")]
    pub corner: Corner,
    /// A position chosen by dragging, in desktop pixels. Dragging is not
    /// offered yet; when set it takes the place of the corner.
    #[serde(deserialize_with = "lenient")]
    pub position: Option<[i32; 2]>,
    #[serde(deserialize_with = "lenient")]
    pub size: PanelSize,
    /// Opacity in percent, one of [`OPACITY_STEPS`].
    #[serde(deserialize_with = "lenient_opacity")]
    pub opacity: u8,
}

impl Default for Placement {
    fn default() -> Self {
        Self {
            corner: Corner::TopRight,
            position: None,
            size: PanelSize::Medium,
            opacity: 85,
        }
    }
}

/// The opacities a pinned panel steps through, in percent.
pub const OPACITY_STEPS: [u8; 4] = [100, 85, 70, 55];

impl Placement {
    /// The next opacity step, going round.
    pub fn next_opacity(self) -> Self {
        let at = OPACITY_STEPS.iter().position(|step| *step == self.opacity);
        let next = OPACITY_STEPS[at.map_or(0, |at| (at + 1) % OPACITY_STEPS.len())];
        Self {
            opacity: next,
            ..self
        }
    }

    /// The next size, going round.
    pub fn next_size(self) -> Self {
        Self {
            size: self.size.next(),
            ..self
        }
    }

    /// The next corner, going round, which also forgets a dragged position.
    pub fn next_corner(self) -> Self {
        Self {
            corner: self.corner.next(),
            position: None,
            ..self
        }
    }
}

/// A corner of the display a pinned panel sits in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Corner {
    TopLeft,
    #[default]
    TopRight,
    BottomRight,
    BottomLeft,
}

impl Corner {
    pub const ALL: [Corner; 4] = [
        Corner::TopLeft,
        Corner::TopRight,
        Corner::BottomRight,
        Corner::BottomLeft,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Corner::TopLeft => "Upper left",
            Corner::TopRight => "Upper right",
            Corner::BottomRight => "Lower right",
            Corner::BottomLeft => "Lower left",
        }
    }

    pub fn next(self) -> Self {
        let at = Self::ALL
            .iter()
            .position(|corner| *corner == self)
            .unwrap_or(0);
        Self::ALL[(at + 1) % Self::ALL.len()]
    }
}

/// The size presets of a pinned panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PanelSize {
    Small,
    #[default]
    Medium,
    Large,
}

impl PanelSize {
    pub const ALL: [PanelSize; 3] = [PanelSize::Small, PanelSize::Medium, PanelSize::Large];

    pub fn title(self) -> &'static str {
        match self {
            PanelSize::Small => "S",
            PanelSize::Medium => "M",
            PanelSize::Large => "L",
        }
    }

    /// The panel's size in points, title strip included; it is scaled to
    /// the display it is shown on.
    pub fn points(self) -> (f32, f32) {
        match self {
            PanelSize::Small => (380.0, 300.0),
            PanelSize::Medium => (500.0, 400.0),
            PanelSize::Large => (640.0, 520.0),
        }
    }

    pub fn next(self) -> Self {
        let at = Self::ALL.iter().position(|size| *size == self).unwrap_or(0);
        Self::ALL[(at + 1) % Self::ALL.len()]
    }
}

/// Reads a value, or its default if it is present but not understood, so
/// one odd field written by a newer Tiddy or by hand never costs the owner
/// the whole file.
fn lenient<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned + Default,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

/// An opacity, rounded to the nearest step; anything unreadable is the
/// default.
fn lenient_opacity<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u8, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(value
        .as_f64()
        .map(|wanted| {
            *OPACITY_STEPS
                .iter()
                .min_by(|a, b| {
                    (f64::from(**a) - wanted)
                        .abs()
                        .total_cmp(&(f64::from(**b) - wanted).abs())
                })
                .unwrap_or(&85)
        })
        .unwrap_or(Placement::default().opacity))
}

/// Which list a reference is in.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Scope {
    Global,
    /// The game's Library identifier.
    Game(String),
}

/// Why an address was not accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddressError {
    Empty,
    TooLong,
    /// Not `https://`, `http://` or `file:///`.
    Scheme,
    /// A space, a control character or a character that only a command
    /// line could make use of. Spaces in an address are written `%20`.
    Character,
    /// An `http` or `https` address with no host, or a host with a user
    /// name or password in it.
    Host,
    /// A `file:///` address with no path.
    Path,
}

impl AddressError {
    /// A sentence for the owner.
    pub fn message(self) -> &'static str {
        match self {
            AddressError::Empty => "Type or paste an address first",
            AddressError::TooLong => "That address is too long",
            AddressError::Scheme => "Only https://, http:// and file:/// addresses can be saved",
            AddressError::Character => {
                "That address has spaces or characters an address cannot have"
            }
            AddressError::Host => "That address has no site name, or has a password in it",
            AddressError::Path => "That file address has no file in it",
        }
    }
}

/// Checks an address typed or pasted by the owner and returns it tidied:
/// trimmed, with its scheme in lower case. Only `https://`, `http://` and
/// `file:///` are accepted. The address is passed to Brave as a single
/// argument, so it may not hold spaces, quotes, control characters or
/// characters a command line treats specially, and may not start with a
/// dash.
pub fn validate_address(text: &str) -> Result<String, AddressError> {
    let text = text.trim();
    if text.is_empty() {
        return Err(AddressError::Empty);
    }
    if text.chars().count() > MAX_ADDRESS {
        return Err(AddressError::TooLong);
    }
    if text.chars().any(|c| {
        c.is_whitespace() || c.is_control() || matches!(c, '"' | '\\' | '^' | '`' | '<' | '>' | '|')
    }) {
        return Err(AddressError::Character);
    }
    let lower = text.to_ascii_lowercase();
    let (scheme, rest) = if let Some(rest) = lower.strip_prefix("https://") {
        ("https://", rest)
    } else if let Some(rest) = lower.strip_prefix("http://") {
        ("http://", rest)
    } else if let Some(rest) = lower.strip_prefix("file:///") {
        ("file:///", rest)
    } else {
        return Err(AddressError::Scheme);
    };
    // The rest keeps the owner's own case; only the scheme is lowered.
    let rest_original = &text[text.len() - rest.len()..];
    if scheme == "file:///" {
        if rest_original.is_empty() || rest_original.starts_with('/') {
            return Err(AddressError::Path);
        }
    } else {
        let authority = rest_original
            .split(['/', '?', '#'])
            .next()
            .unwrap_or_default();
        if authority.is_empty() || authority.contains('@') || authority.starts_with(':') {
            return Err(AddressError::Host);
        }
    }
    Ok(format!("{scheme}{rest_original}"))
}

/// A name for a reference: what the owner typed, trimmed, without control
/// characters and cut to [`MAX_NAME`]; or, if that leaves nothing, the
/// address's site or file name.
pub fn tidy_name(typed: &str, address: &str) -> String {
    let typed: String = typed
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .chars()
        .take(MAX_NAME)
        .collect();
    if !typed.is_empty() {
        return typed;
    }
    let rest = address
        .split_once("://")
        .map_or(address, |(_, rest)| rest)
        .trim_start_matches('/');
    let name = if address.starts_with("file:") {
        rest.rsplit('/')
            .find(|part| !part.is_empty())
            .unwrap_or(rest)
    } else {
        rest.split(['/', '?', '#']).next().unwrap_or(rest)
    };
    name.chars().take(MAX_NAME).collect()
}

impl References {
    /// The list for `scope`, if it has one.
    pub fn list(&self, scope: &Scope) -> &[Reference] {
        match scope {
            Scope::Global => &self.global,
            Scope::Game(game) => self.games.get(game).map_or(&[], Vec::as_slice),
        }
    }

    fn list_mut(&mut self, scope: &Scope) -> &mut Vec<Reference> {
        match scope {
            Scope::Global => &mut self.global,
            Scope::Game(game) => self.games.entry(game.clone()).or_default(),
        }
    }

    /// The references to offer while `game` (if any) is in front: the
    /// game's own first, in its order, then the global ones.
    pub fn shown_for(&self, game: Option<&str>) -> Vec<(Scope, &Reference)> {
        let mut shown = Vec::new();
        if let Some(game) = game {
            let scope = Scope::Game(game.to_owned());
            shown.extend(self.list(&scope).iter().map(|entry| (scope.clone(), entry)));
        }
        shown.extend(self.global.iter().map(|entry| (Scope::Global, entry)));
        shown
    }

    /// The reference a shortcut opens while `game` (if any) is in front:
    /// the game's default, then the global default, then the game's first,
    /// then the first global one.
    pub fn default_for(&self, game: Option<&str>) -> Option<&Reference> {
        let own = game.map_or(&[][..], |game| self.list(&Scope::Game(game.to_owned())));
        own.iter()
            .find(|entry| entry.default)
            .or_else(|| self.global.iter().find(|entry| entry.default))
            .or_else(|| own.first())
            .or_else(|| self.global.first())
    }

    /// The reference with `id` and the list it is in.
    pub fn find(&self, id: u64) -> Option<(Scope, &Reference)> {
        if let Some(entry) = self.global.iter().find(|entry| entry.id == id) {
            return Some((Scope::Global, entry));
        }
        self.games.iter().find_map(|(game, list)| {
            list.iter()
                .find(|entry| entry.id == id)
                .map(|entry| (Scope::Game(game.clone()), entry))
        })
    }

    fn find_mut(&mut self, id: u64) -> Option<&mut Reference> {
        self.global
            .iter_mut()
            .chain(self.games.values_mut().flatten())
            .find(|entry| entry.id == id)
    }

    /// Adds a reference at the end of `scope`'s list after checking its
    /// address, and returns its identifier. The first reference of a list
    /// becomes its default.
    pub fn add(&mut self, scope: &Scope, name: &str, address: &str) -> Result<u64, AddressError> {
        let address = validate_address(address)?;
        let id = self.next_id.max(1);
        self.next_id = id + 1;
        let name = tidy_name(name, &address);
        let list = self.list_mut(scope);
        let default = list.is_empty();
        list.push(Reference {
            id,
            name,
            address,
            default,
            placement: Placement::default(),
        });
        Ok(id)
    }

    /// Renames a reference. An empty name keeps the old one.
    pub fn rename(&mut self, id: u64, name: &str) -> bool {
        let Some(entry) = self.find_mut(id) else {
            return false;
        };
        let name = tidy_name(name, "");
        if name.is_empty() {
            return false;
        }
        entry.name = name;
        true
    }

    /// Removes a reference. If it was its list's default, the list has none
    /// until the owner chooses one.
    pub fn remove(&mut self, id: u64) -> bool {
        let before = self.count();
        self.global.retain(|entry| entry.id != id);
        for list in self.games.values_mut() {
            list.retain(|entry| entry.id != id);
        }
        self.games.retain(|_, list| !list.is_empty());
        self.count() != before
    }

    /// Moves a reference `step` places along its own list, stopping at the
    /// ends. Returns its new position, or `None` if it was not found or did
    /// not move.
    pub fn move_by(&mut self, id: u64, step: isize) -> Option<usize> {
        let (scope, _) = self.find(id)?;
        let list = self.list_mut(&scope);
        let from = list.iter().position(|entry| entry.id == id)?;
        let to = from
            .checked_add_signed(step)
            .unwrap_or(0)
            .min(list.len() - 1);
        if to == from {
            return None;
        }
        let entry = list.remove(from);
        list.insert(to, entry);
        Some(to)
    }

    /// Makes a reference its list's default, or, if it already is, leaves
    /// the list without one. Returns whether it is the default now.
    pub fn toggle_default(&mut self, id: u64) -> Option<bool> {
        let (scope, entry) = self.find(id)?;
        let now = !entry.default;
        for entry in self.list_mut(&scope) {
            entry.default = now && entry.id == id;
        }
        Some(now)
    }

    /// Remembers how a reference's panel is shown.
    pub fn set_placement(&mut self, id: u64, placement: Placement) -> bool {
        match self.find_mut(id) {
            Some(entry) => {
                entry.placement = placement;
                true
            }
            None => false,
        }
    }

    /// How many references there are in all.
    pub fn count(&self) -> usize {
        self.global.len() + self.games.values().map(Vec::len).sum::<usize>()
    }

    /// Puts a file read from disk right: entries with an address that is
    /// no longer accepted are dropped, identifiers are made unique, each
    /// list keeps at most one default, names are tidied, and the next
    /// identifier is past every one in use.
    pub fn sanitize(&mut self) {
        let mut used = std::collections::HashSet::new();
        let mut next = self.next_id.max(1);
        let mut fix = |list: &mut Vec<Reference>| {
            list.retain_mut(|entry| match validate_address(&entry.address) {
                Ok(address) => {
                    entry.address = address;
                    true
                }
                Err(_) => false,
            });
            let mut seen_default = false;
            for entry in list.iter_mut() {
                entry.name = tidy_name(&entry.name, &entry.address);
                if entry.id == 0 || !used.insert(entry.id) {
                    while used.contains(&next) {
                        next += 1;
                    }
                    entry.id = next;
                    used.insert(next);
                }
                if entry.default && seen_default {
                    entry.default = false;
                }
                seen_default |= entry.default;
            }
        };
        fix(&mut self.global);
        for list in self.games.values_mut() {
            fix(list);
        }
        self.games
            .retain(|game, list| !game.is_empty() && !list.is_empty());
        let highest = used.iter().copied().max().unwrap_or(0);
        self.next_id = self.next_id.max(highest + 1).max(1);
        self.version = VERSION;
    }
}

/// Loads the references from `dir`, put right by [`References::sanitize`].
/// A missing file is an empty store; an unreadable one is kept aside as
/// `peek.json.bad` by [`crate::store::load`].
pub fn load(dir: &std::path::Path) -> References {
    let mut references: References = crate::store::load(dir, FILE);
    references.sanitize();
    references
}

/// Saves the references into `dir`.
pub fn save(dir: &std::path::Path, references: &References) -> std::io::Result<()> {
    crate::store::save(dir, FILE, references)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(id: &str) -> Scope {
        Scope::Game(id.to_owned())
    }

    #[test]
    fn only_web_and_file_addresses_are_accepted() {
        assert_eq!(
            validate_address("  https://fieldguide.wiki/cellar#3 ").as_deref(),
            Ok("https://fieldguide.wiki/cellar#3")
        );
        assert_eq!(
            validate_address("HTTP://Example.com/A").as_deref(),
            Ok("http://Example.com/A")
        );
        assert_eq!(
            validate_address("file:///D:/tiddy-v2/peek/proto/pages/guide.html").as_deref(),
            Ok("file:///D:/tiddy-v2/peek/proto/pages/guide.html")
        );
        assert_eq!(validate_address(""), Err(AddressError::Empty));
        assert_eq!(validate_address("   "), Err(AddressError::Empty));
        for bad in [
            "javascript:alert(1)",
            "ftp://example.com",
            "chrome://settings",
            "brave://settings",
            "data:text/html,hi",
            "file://server/share",
            "example.com",
            "--app=https://x.com",
            "about:blank",
        ] {
            assert_eq!(validate_address(bad), Err(AddressError::Scheme), "{bad}");
        }
        for bad in [
            "https://x.com/a b",
            "https://x.com/\"--flag",
            "https://x.com/a\tb",
            "https://x.com/a\nb",
            "https://x.com/a^b",
            "https://x.com/a|b",
            "file:///C:\\Windows",
        ] {
            assert_eq!(validate_address(bad), Err(AddressError::Character), "{bad}");
        }
        assert_eq!(validate_address("https://"), Err(AddressError::Host));
        assert_eq!(validate_address("https:///path"), Err(AddressError::Host));
        assert_eq!(
            validate_address("https://user:pw@x.com"),
            Err(AddressError::Host)
        );
        assert_eq!(validate_address("file:///"), Err(AddressError::Path));
        assert_eq!(validate_address("file:////server"), Err(AddressError::Path));
        let long = format!("https://x.com/{}", "a".repeat(MAX_ADDRESS));
        assert_eq!(validate_address(&long), Err(AddressError::TooLong));
    }

    #[test]
    fn a_reference_without_a_name_is_named_after_its_site_or_file() {
        assert_eq!(
            tidy_name("", "https://fieldguide.wiki/cellar"),
            "fieldguide.wiki"
        );
        assert_eq!(tidy_name("  ", "file:///D:/pages/guide.html"), "guide.html");
        assert_eq!(
            tidy_name(" Cellar\u{7} walkthrough ", "https://x.com"),
            "Cellar walkthrough"
        );
        assert_eq!(
            tidy_name(&"n".repeat(200), "https://x.com").chars().count(),
            MAX_NAME
        );
    }

    #[test]
    fn the_first_of_a_list_is_its_default_and_lists_keep_their_order() {
        let mut refs = References::default();
        let a = refs.add(&game("steam:1"), "A", "https://a.com").unwrap();
        let b = refs.add(&game("steam:1"), "B", "https://b.com").unwrap();
        let g = refs.add(&Scope::Global, "G", "https://g.com").unwrap();
        assert!(refs.find(a).unwrap().1.default);
        assert!(!refs.find(b).unwrap().1.default);
        assert!(refs.find(g).unwrap().1.default);
        assert_ne!(a, b);
        assert_eq!(
            refs.add(&Scope::Global, "x", "ftp://x"),
            Err(AddressError::Scheme)
        );
        assert_eq!(refs.count(), 3);
        let names: Vec<&str> = refs
            .shown_for(Some("steam:1"))
            .iter()
            .map(|(_, r)| r.name.as_str())
            .collect();
        assert_eq!(names, ["A", "B", "G"]);
        let names: Vec<&str> = refs
            .shown_for(None)
            .iter()
            .map(|(_, r)| r.name.as_str())
            .collect();
        assert_eq!(names, ["G"]);
        let names: Vec<&str> = refs
            .shown_for(Some("steam:2"))
            .iter()
            .map(|(_, r)| r.name.as_str())
            .collect();
        assert_eq!(names, ["G"]);
    }

    #[test]
    fn moving_stays_within_its_own_list_and_stops_at_the_ends() {
        let mut refs = References::default();
        let a = refs.add(&game("g"), "A", "https://a.com").unwrap();
        let b = refs.add(&game("g"), "B", "https://b.com").unwrap();
        let c = refs.add(&game("g"), "C", "https://c.com").unwrap();
        let g = refs.add(&Scope::Global, "G", "https://g.com").unwrap();
        assert_eq!(refs.move_by(c, -1), Some(1));
        assert_eq!(refs.move_by(c, -5), Some(0));
        assert_eq!(refs.move_by(c, -1), None);
        assert_eq!(refs.move_by(a, 9), Some(2));
        let order: Vec<u64> = refs.list(&game("g")).iter().map(|r| r.id).collect();
        assert_eq!(order, [c, b, a]);
        assert_eq!(refs.move_by(g, 1), None);
        assert_eq!(refs.move_by(999, 1), None);
    }

    #[test]
    fn one_default_per_list_and_the_shortcut_falls_back_in_order() {
        let mut refs = References::default();
        let a = refs.add(&game("g"), "A", "https://a.com").unwrap();
        let b = refs.add(&game("g"), "B", "https://b.com").unwrap();
        let g = refs.add(&Scope::Global, "G", "https://g.com").unwrap();
        let h = refs.add(&Scope::Global, "H", "https://h.com").unwrap();
        assert_eq!(refs.default_for(Some("g")).map(|r| r.id), Some(a));
        assert_eq!(refs.toggle_default(b), Some(true));
        assert!(!refs.find(a).unwrap().1.default);
        assert_eq!(refs.default_for(Some("g")).map(|r| r.id), Some(b));
        // Taking the default away: the global default is next.
        assert_eq!(refs.toggle_default(b), Some(false));
        assert_eq!(refs.default_for(Some("g")).map(|r| r.id), Some(g));
        // With no default anywhere, the game's first.
        refs.toggle_default(g);
        assert_eq!(refs.default_for(Some("g")).map(|r| r.id), Some(a));
        assert_eq!(refs.default_for(None).map(|r| r.id), Some(g));
        refs.toggle_default(h);
        assert_eq!(refs.default_for(None).map(|r| r.id), Some(h));
        assert_eq!(refs.default_for(Some("other")).map(|r| r.id), Some(h));
        assert_eq!(References::default().default_for(Some("g")), None);
    }

    #[test]
    fn rename_remove_and_placement() {
        let mut refs = References::default();
        let a = refs.add(&game("g"), "A", "https://a.com").unwrap();
        assert!(refs.rename(a, " Cellar "));
        assert_eq!(refs.find(a).unwrap().1.name, "Cellar");
        assert!(!refs.rename(a, "   "));
        let placement = Placement::default()
            .next_corner()
            .next_size()
            .next_opacity();
        assert!(refs.set_placement(a, placement));
        assert_eq!(refs.find(a).unwrap().1.placement, placement);
        assert!(refs.remove(a));
        assert!(!refs.remove(a));
        assert!(refs.games.is_empty());
    }

    #[test]
    fn placement_steps_go_round() {
        let mut p = Placement::default();
        let mut opacities = vec![p.opacity];
        for _ in 0..4 {
            p = p.next_opacity();
            opacities.push(p.opacity);
        }
        assert_eq!(opacities, [85, 70, 55, 100, 85]);
        assert_eq!(PanelSize::Large.next(), PanelSize::Small);
        assert_eq!(Corner::BottomLeft.next(), Corner::TopLeft);
        let dragged = Placement {
            position: Some([10, 10]),
            ..Placement::default()
        };
        assert_eq!(dragged.next_corner().position, None);
    }

    #[test]
    fn saving_and_loading_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let mut refs = References::default();
        refs.add(&game("steam:440"), "Guide", "https://a.com")
            .unwrap();
        refs.add(&Scope::Global, "Notes", "file:///D:/notes.html")
            .unwrap();
        save(dir.path(), &refs).unwrap();
        assert_eq!(load(dir.path()), refs);
        // A missing file is an empty store.
        let empty = tempfile::tempdir().unwrap();
        assert_eq!(load(empty.path()), References::default());
    }

    #[test]
    fn an_old_or_unknown_file_still_loads_what_it_can() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(FILE),
            r#"{
                "version": 7,
                "future_field": {"x": 1},
                "global": [
                    {"name": "Kept", "address": "https://kept.com", "default": true,
                     "placement": {"corner": "middle", "size": "huge", "opacity": 72, "tilt": 3}},
                    {"id": 4, "name": "Bad", "address": "javascript:alert(1)"},
                    {"id": 4, "name": "", "address": "HTTPS://dup.com/x", "default": true}
                ],
                "games": {
                    "steam:440": [{"id": 4, "name": "Same id", "address": "https://s.com"}],
                    "": [{"id": 9, "name": "No game", "address": "https://n.com"}],
                    "steam:1": [{"id": 3, "address": "ftp://only-bad"}]
                }
            }"#,
        )
        .unwrap();
        let refs = load(dir.path());
        assert_eq!(refs.version, VERSION);
        assert_eq!(refs.global.len(), 2);
        let kept = &refs.global[0];
        assert_eq!(kept.name, "Kept");
        // Unknown corner and size fall back; opacity goes to the nearest step.
        assert_eq!(kept.placement.corner, Corner::TopRight);
        assert_eq!(kept.placement.size, PanelSize::Medium);
        assert_eq!(kept.placement.opacity, 70);
        let dup = &refs.global[1];
        assert_eq!(dup.address, "https://dup.com/x");
        assert_eq!(dup.name, "dup.com");
        assert!(!dup.default, "only one default per list");
        // Every identifier is unique and the next one is past them all.
        let mut ids: Vec<u64> = refs
            .global
            .iter()
            .chain(refs.games.values().flatten())
            .map(|r| r.id)
            .collect();
        let count = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), count);
        assert!(ids.iter().all(|id| *id > 0 && *id < refs.next_id));
        // Empty and emptied lists are dropped.
        assert_eq!(refs.games.keys().collect::<Vec<_>>(), ["steam:440"]);
    }

    #[test]
    fn a_file_that_is_not_json_is_set_aside() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(FILE), "{nope").unwrap();
        assert_eq!(load(dir.path()), References::default());
        assert!(dir.path().join(format!("{FILE}.bad")).exists());
    }
}
