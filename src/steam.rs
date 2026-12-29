//! Steam library discovery.
//!
//! Reads Steam's own files on disk; Steam does not need to be running.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::model::{Game, LaunchSpec, Source};

/// A value in Valve's text key-value format (`.vdf`, `.acf`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Vdf {
    Text(String),
    Map(Vec<(String, Vdf)>),
}

impl Vdf {
    /// The child named `key`, compared without regard to case.
    pub fn get(&self, key: &str) -> Option<&Vdf> {
        match self {
            Vdf::Map(entries) => entries
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(key))
                .map(|(_, value)| value),
            Vdf::Text(_) => None,
        }
    }

    /// The text of the child named `key`.
    pub fn text(&self, key: &str) -> Option<&str> {
        match self.get(key)? {
            Vdf::Text(text) => Some(text),
            Vdf::Map(_) => None,
        }
    }

    fn entries(&self) -> &[(String, Vdf)] {
        match self {
            Vdf::Map(entries) => entries,
            Vdf::Text(_) => &[],
        }
    }
}

/// Parses a key-value document. The result is a map holding the top-level keys.
pub fn parse_vdf(text: &str) -> Option<Vdf> {
    let tokens = tokenize(text)?;
    let mut pos = 0;
    let map = parse_map(&tokens, &mut pos, 0)?;
    (pos == tokens.len()).then_some(map)
}

#[derive(Debug, PartialEq, Eq)]
enum Token {
    Text(String),
    Open,
    Close,
}

fn tokenize(text: &str) -> Option<Vec<Token>> {
    let mut tokens = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' => tokens.push(Token::Open),
            '}' => tokens.push(Token::Close),
            '"' => {
                let mut value = String::new();
                loop {
                    match chars.next()? {
                        '"' => break,
                        '\\' => match chars.next()? {
                            'n' => value.push('\n'),
                            't' => value.push('\t'),
                            other => value.push(other),
                        },
                        other => value.push(other),
                    }
                }
                tokens.push(Token::Text(value));
            }
            '/' if chars.peek() == Some(&'/') => {
                for skipped in chars.by_ref() {
                    if skipped == '\n' {
                        break;
                    }
                }
            }
            c if c.is_whitespace() => {}
            c => {
                // An unquoted word runs to the next whitespace or brace.
                let mut value = String::from(c);
                while let Some(&next) = chars.peek() {
                    if next.is_whitespace() || next == '{' || next == '}' || next == '"' {
                        break;
                    }
                    value.push(next);
                    chars.next();
                }
                tokens.push(Token::Text(value));
            }
        }
    }
    Some(tokens)
}

/// How deep the maps in one of Steam's files may lie within each other. Its
/// own go to about eight; a damaged file must not run the stack out.
const DEEPEST: usize = 64;

fn parse_map(tokens: &[Token], pos: &mut usize, depth: usize) -> Option<Vdf> {
    if depth > DEEPEST {
        return None;
    }
    let nested = depth > 0;
    let mut entries = Vec::new();
    loop {
        match tokens.get(*pos) {
            None => return (!nested).then_some(Vdf::Map(entries)),
            Some(Token::Close) => {
                if !nested {
                    return None;
                }
                *pos += 1;
                return Some(Vdf::Map(entries));
            }
            Some(Token::Open) => return None,
            Some(Token::Text(key)) => {
                *pos += 1;
                let value = match tokens.get(*pos)? {
                    Token::Text(value) => {
                        *pos += 1;
                        Vdf::Text(value.clone())
                    }
                    Token::Open => {
                        *pos += 1;
                        parse_map(tokens, pos, depth + 1)?
                    }
                    Token::Close => return None,
                };
                entries.push((key.clone(), value));
            }
        }
    }
}

/// Steam's install folder, from the registry. `None` if Steam is not installed.
pub fn steam_root() -> Option<PathBuf> {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    use windows::core::w;

    let mut buffer = [0_u16; 1024];
    let mut bytes = std::mem::size_of_val(&buffer) as u32;
    // SAFETY: the buffer and its size in bytes are passed together, and the
    // key and value names are static null-terminated strings.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Valve\\Steam"),
            w!("SteamPath"),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    if status.is_err() {
        return None;
    }
    let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    let path = PathBuf::from(String::from_utf16_lossy(&buffer[..len]));
    path.is_dir().then_some(path)
}

/// Cover, background and logo pictures for one game.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Art {
    pub cover: Option<PathBuf>,
    pub hero: Option<PathBuf>,
    pub logo: Option<PathBuf>,
}

/// Finds a game's pictures in Steam's library cache (`<steam>/appcache/librarycache`).
pub fn art(cache: &Path, appid: u32) -> Art {
    // Current and older layouts keep pictures under a folder named for the
    // app, either directly or one hashed folder down.
    let mut found: HashMap<String, PathBuf> = HashMap::new();
    let app_dir = cache.join(appid.to_string());
    // Whether an entry is a folder comes with the listing; asking Windows
    // about each file by its path is what made this slow.
    let mut keep = |entries: Vec<(PathBuf, bool)>| -> Vec<PathBuf> {
        let mut folders = Vec::new();
        for (path, is_folder) in entries {
            if is_folder {
                folders.push(path);
            } else if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                found.entry(name.to_ascii_lowercase()).or_insert(path);
            }
        }
        folders
    };
    for folder in keep(list_dir(&app_dir)) {
        keep(list_dir(&folder));
    }
    // The oldest layout is flat: `<appid>_<name>` beside the app folders.
    let flat = |name: &str| {
        let path = cache.join(format!("{appid}_{name}"));
        path.is_file().then_some(path)
    };
    let pick = |names: &[&str]| {
        names
            .iter()
            .find_map(|name| found.get(*name).cloned().or_else(|| flat(name)))
    };
    Art {
        cover: pick(&[
            "library_capsule.jpg",
            "library_600x900.jpg",
            "library_header.jpg",
            "header.jpg",
        ]),
        hero: pick(&["library_hero.jpg"]),
        logo: pick(&["logo.png"]),
    }
}

/// The entries of a folder, sorted so results do not depend on disk order.
fn read_dir(dir: &Path) -> Vec<PathBuf> {
    list_dir(dir).into_iter().map(|(path, _)| path).collect()
}

/// The entries of a folder and whether each is a folder itself, sorted by
/// path. A link is looked through, to see what it leads to.
fn list_dir(dir: &Path) -> Vec<(PathBuf, bool)> {
    let mut entries: Vec<(PathBuf, bool)> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| {
            let path = entry.path();
            let is_folder = match entry.file_type() {
                Ok(kind) if !kind.is_symlink() => kind.is_dir(),
                _ => path.is_dir(),
            };
            (path, is_folder)
        })
        .collect();
    entries.sort();
    entries
}

/// Mixes into `stamp` everything [`scan`] and [`shortcut_games`] read from,
/// by name, size and time of last change. Costs a few folder listings.
pub fn add_to_stamp(steam_root: &Path, stamp: &mut crate::store::Stamp) {
    stamp.file(&steam_root.join("steamapps").join("libraryfolders.vdf"));
    for library in library_dirs(steam_root) {
        stamp.folder(&library.join("steamapps"), |name| {
            name.starts_with("appmanifest_")
        });
    }
    // A game's folder of pictures counts as changed when one is added.
    stamp.folder(&steam_root.join("appcache").join("librarycache"), |_| true);
    for account in read_dir(&steam_root.join("userdata")) {
        let config = account.join("config");
        stamp.file(&config.join("shortcuts.vdf"));
        stamp.file(&config.join("grid"));
    }
}

/// The library folders Steam knows about, including its own. Folders that no
/// longer exist (an unplugged drive) are left out.
pub fn library_dirs(steam_root: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![steam_root.to_path_buf()];
    let listed = fs::read_to_string(steam_root.join("steamapps").join("libraryfolders.vdf"))
        .ok()
        .and_then(|text| parse_vdf(&text));
    if let Some(folders) = listed.as_ref().and_then(|doc| doc.get("libraryfolders")) {
        for (_, folder) in folders.entries() {
            if let Some(path) = folder.text("path") {
                dirs.push(PathBuf::from(path));
            }
        }
    }
    let mut seen = Vec::new();
    dirs.retain(|dir| {
        let key = dir.to_string_lossy().replace('/', "\\").to_lowercase();
        let key = key.trim_end_matches('\\').to_owned();
        if seen.contains(&key) || !dir.join("steamapps").is_dir() {
            return false;
        }
        seen.push(key);
        true
    });
    dirs
}

/// Every fully installed game in every library, without Steam's own tools.
pub fn scan(steam_root: &Path) -> Vec<Game> {
    let cache = steam_root.join("appcache").join("librarycache");
    let mut games = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for library in library_dirs(steam_root) {
        let apps = library.join("steamapps");
        for path in read_dir(&apps) {
            let is_manifest = path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("appmanifest_") && n.ends_with(".acf"));
            if !is_manifest {
                continue;
            }
            let Some(game) = fs::read_to_string(&path)
                .ok()
                .and_then(|text| parse_vdf(&text))
                .and_then(|doc| game_from_manifest(&doc, &apps, &cache))
            else {
                continue;
            };
            if seen.insert(game.id.clone()) {
                games.push(game);
            }
        }
    }
    games
}

/// Reads a text value from the registry. `None` if it is not there.
pub(crate) fn registry_text(root: windows::Win32::System::Registry::HKEY, key: &str, value: &str) -> Option<String> {
    use windows::Win32::System::Registry::{RRF_RT_REG_SZ, RegGetValueW};
    use windows::core::HSTRING;

    let mut buffer = [0_u16; 1024];
    let mut bytes = std::mem::size_of_val(&buffer) as u32;
    // SAFETY: the buffer and its size in bytes are passed together, and the
    // names are null-terminated strings that outlive the call.
    let status = unsafe {
        RegGetValueW(
            root,
            &HSTRING::from(key),
            &HSTRING::from(value),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    if status.is_err() {
        return None;
    }
    let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..len]))
}

/// Where Windows keeps the "Run this program as an administrator" tick of
/// a program's Compatibility settings, by the program's full path.
const COMPAT_KEY: &str = r"Software\Microsoft\Windows NT\CurrentVersion\AppCompatFlags\Layers";

/// True when a compatibility setting asks for administrator rights.
pub fn compat_asks_for_admin(setting: &str) -> bool {
    setting
        .split_whitespace()
        .any(|word| word.eq_ignore_ascii_case("RUNASADMIN"))
}

/// True when the program's own description of itself (its manifest) asks
/// for administrator rights.
pub fn manifest_asks_for_admin(program: &[u8]) -> bool {
    const MARK: &[u8] = b"requireAdministrator";
    program.windows(MARK.len()).any(|part| part == MARK)
}

/// Whether Windows will only start `exe` with administrator rights: the
/// owner ticked "Run as administrator" for it, or the program asks itself.
pub fn needs_admin(exe: &Path) -> bool {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

    let path = exe.to_string_lossy().replace('/', "\\");
    let ticked = [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE]
        .into_iter()
        .filter_map(|root| registry_text(root, COMPAT_KEY, &path))
        .any(|setting| compat_asks_for_admin(&setting));
    // Only small programs are read; a game's real program can be huge, and
    // the ones that ask for the rights themselves are usually launchers.
    let asks = || {
        fs::metadata(exe).is_ok_and(|meta| meta.len() < 64 * 1024 * 1024)
            && fs::read(exe).is_ok_and(|bytes| manifest_asks_for_admin(&bytes))
    };
    ticked || asks()
}

/// True while Steam says one of its games is running.
pub fn game_is_running() -> bool {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    use windows::core::w;

    let mut id = 0_u32;
    let mut bytes = 4_u32;
    // SAFETY: the value is read into a local of exactly the size given.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Valve\\Steam"),
            w!("RunningAppID"),
            RRF_RT_REG_DWORD,
            None,
            Some(std::ptr::from_mut(&mut id).cast()),
            Some(&mut bytes),
        )
    };
    status.is_ok() && id != 0
}

/// Whether a Task Manager "Startup apps" record leaves the entry switched
/// on. Windows marks a switched-off entry with an odd first byte.
pub fn startup_record_is_on(record: &[u8]) -> bool {
    record.first().is_none_or(|first| first % 2 == 0)
}

/// True if Steam is set to start when the owner signs in: it has an entry
/// among the sign-in programs and the owner has not switched that off.
pub fn starts_at_sign_in() -> bool {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_BINARY, RegGetValueW};
    use windows::core::w;

    if registry_text(
        HKEY_CURRENT_USER,
        r"Software\Microsoft\Windows\CurrentVersion\Run",
        "Steam",
    )
    .is_none()
    {
        return false;
    }
    let mut record = [0_u8; 32];
    let mut bytes = record.len() as u32;
    // SAFETY: the buffer and its size in bytes are passed together, and the
    // key and value names are static null-terminated strings.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run"),
            w!("Steam"),
            RRF_RT_REG_BINARY,
            None,
            Some(record.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    // No record means the owner never touched the switch: it is on.
    status.is_err() || startup_record_is_on(&record[..(bytes as usize).min(record.len())])
}

/// A game the owner added to Steam as a "non-Steam game".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shortcut {
    pub appid: u32,
    pub name: String,
    /// The program, without the quotes Steam keeps round it.
    pub exe: PathBuf,
    pub start_dir: Option<PathBuf>,
    /// Unix time it was last played through Steam; 0 if never.
    pub last_played: u64,
    pub hidden: bool,
}

/// The id Steam's `steam://rungameid/` link takes for a non-Steam game:
/// its 32-bit id in the high half, and a marker in the low half.
pub fn shortcut_game_id(appid: u32) -> u64 {
    (u64::from(appid) << 32) | 0x0200_0000
}

/// A value in Steam's binary key-value format (`shortcuts.vdf`).
enum Binary {
    Map(Vec<(String, Binary)>),
    Text(String),
    Number(u32),
}

/// Reads a null-terminated string at `pos`, leaving `pos` after it.
fn binary_text(bytes: &[u8], pos: &mut usize) -> Option<String> {
    let rest = bytes.get(*pos..)?;
    let length = rest.iter().position(|&byte| byte == 0)?;
    let text = String::from_utf8_lossy(&rest[..length]).into_owned();
    *pos += length + 1;
    Some(text)
}

/// Reads the entries of a map up to its end marker. Each entry is a type
/// byte (0 map, 1 text, 2 number), a name, and the value; 8 ends the map.
fn binary_map(bytes: &[u8], pos: &mut usize, depth: usize) -> Option<Vec<(String, Binary)>> {
    let mut entries = Vec::new();
    loop {
        let kind = *bytes.get(*pos)?;
        *pos += 1;
        if kind == 8 {
            return Some(entries);
        }
        let name = binary_text(bytes, pos)?;
        let value = match kind {
            0 if depth < 8 => Binary::Map(binary_map(bytes, pos, depth + 1)?),
            1 => Binary::Text(binary_text(bytes, pos)?),
            2 => {
                let raw: [u8; 4] = bytes.get(*pos..*pos + 4)?.try_into().ok()?;
                *pos += 4;
                Binary::Number(u32::from_le_bytes(raw))
            }
            _ => return None,
        };
        entries.push((name, value));
    }
}

/// Reads Steam's list of non-Steam games. Entries without an id, a name or
/// a program are left out; a damaged file gives an empty list.
pub fn parse_shortcuts(bytes: &[u8]) -> Vec<Shortcut> {
    let mut pos = 0;
    let Some(top) = binary_map(bytes, &mut pos, 0).or_else(|| {
        // The file may end without the outermost end marker.
        let mut padded = bytes.to_vec();
        padded.push(8);
        let mut pos = 0;
        binary_map(&padded, &mut pos, 0)
    }) else {
        return Vec::new();
    };
    let Some((_, Binary::Map(list))) = top
        .into_iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("shortcuts"))
    else {
        return Vec::new();
    };
    let mut shortcuts = Vec::new();
    for (_, entry) in list {
        let Binary::Map(fields) = entry else {
            continue;
        };
        let text = |key: &str| {
            fields.iter().find_map(|(name, value)| match value {
                Binary::Text(text) if name.eq_ignore_ascii_case(key) => Some(text.as_str()),
                _ => None,
            })
        };
        let number = |key: &str| {
            fields.iter().find_map(|(name, value)| match value {
                Binary::Number(number) if name.eq_ignore_ascii_case(key) => Some(*number),
                _ => None,
            })
        };
        let unquote = |text: &str| text.trim().trim_matches('"').to_owned();
        let (Some(appid), Some(name), Some(exe)) = (number("appid"), text("AppName"), text("Exe"))
        else {
            continue;
        };
        let exe = unquote(exe);
        if appid == 0 || name.is_empty() || exe.is_empty() {
            continue;
        }
        shortcuts.push(Shortcut {
            appid,
            name: name.to_owned(),
            exe: PathBuf::from(exe),
            start_dir: text("StartDir")
                .map(unquote)
                .filter(|dir| !dir.is_empty())
                .map(PathBuf::from),
            last_played: u64::from(number("LastPlayTime").unwrap_or(0)),
            hidden: number("IsHidden").unwrap_or(0) != 0,
        });
    }
    shortcuts
}

/// The owner's non-Steam games from every Steam account on this PC, as
/// library games that start through Steam. Pictures the owner set for them
/// in Steam are used when there are any.
pub fn shortcut_games(steam_root: &Path) -> Vec<(Shortcut, Game)> {
    let mut games: Vec<(Shortcut, Game)> = Vec::new();
    for account in read_dir(&steam_root.join("userdata")) {
        let config = account.join("config");
        let Ok(bytes) = fs::read(config.join("shortcuts.vdf")) else {
            continue;
        };
        let grid = config.join("grid");
        for shortcut in parse_shortcuts(&bytes) {
            if shortcut.hidden || games.iter().any(|(have, _)| have.appid == shortcut.appid) {
                continue;
            }
            let appid = shortcut.appid;
            let picture = |suffix: &str| {
                ["png", "jpg", "jpeg", "webp"]
                    .iter()
                    .map(|ext| grid.join(format!("{appid}{suffix}.{ext}")))
                    .find(|path| path.is_file())
            };
            let game = Game {
                id: format!("steam-shortcut:{appid}"),
                source: Source::Steam,
                name: shortcut.name.clone(),
                cover: picture("p"),
                hero: picture("_hero"),
                logo: picture("_logo"),
                launch: LaunchSpec::SteamShortcut {
                    appid,
                    exe: shortcut.exe.clone(),
                },
                last_played: (shortcut.last_played > 0).then_some(shortcut.last_played),
                install_dir: shortcut
                    .start_dir
                    .clone()
                    .or_else(|| shortcut.exe.parent().map(Path::to_path_buf)),
                process_name: None,
                missing: false,
            };
            games.push((shortcut, game));
        }
    }
    games
}

/// Steam's "fully installed" state flag.
const STATE_INSTALLED: u32 = 4;

/// App ids of Steam's own tools, which are not games.
const TOOL_IDS: [u32; 2] = [228980, 250820];

/// Name prefixes of Steam's own tools.
const TOOL_PREFIXES: [&str; 3] = ["Proton ", "Steam Linux Runtime", "Steamworks Common"];

fn game_from_manifest(doc: &Vdf, apps: &Path, cache: &Path) -> Option<Game> {
    let state = doc.get("AppState")?;
    let appid: u32 = state.text("appid")?.parse().ok()?;
    let name = state.text("name")?.to_owned();
    let flags: u32 = state.text("StateFlags")?.parse().ok()?;
    if flags & STATE_INSTALLED == 0
        || TOOL_IDS.contains(&appid)
        || TOOL_PREFIXES.iter().any(|prefix| name.starts_with(prefix))
    {
        return None;
    }
    let last_played = state
        .text("LastPlayed")
        .and_then(|t| t.parse::<u64>().ok())
        .filter(|&t| t > 0);
    let pictures = art(cache, appid);
    Some(Game {
        id: format!("steam:{appid}"),
        source: Source::Steam,
        name,
        cover: pictures.cover,
        hero: pictures.hero,
        logo: pictures.logo,
        launch: LaunchSpec::SteamApp { appid },
        last_played,
        install_dir: state
            .text("installdir")
            .map(|dir| apps.join("common").join(dir)),
        process_name: None,
        missing: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn manifest(appid: u32, name: &str, dir: &str, flags: u32, last_played: u64) -> String {
        format!(
            "\"AppState\"\n{{\n\t\"appid\"\t\t\"{appid}\"\n\t\"name\"\t\t\"{name}\"\n\t\"StateFlags\"\t\t\"{flags}\"\n\t\"installdir\"\t\t\"{dir}\"\n\t\"LastPlayed\"\t\t\"{last_played}\"\n\t\"UserConfig\"\n\t{{\n\t\t\"language\"\t\t\"english\"\n\t}}\n}}\n"
        )
    }

    /// A Steam folder with one real library and one that points nowhere.
    fn steam_fixture() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let gone = root
            .join("unplugged")
            .to_string_lossy()
            .replace('\\', "\\\\");
        let here = root.to_string_lossy().replace('\\', "\\\\");
        write(
            &root.join("steamapps/libraryfolders.vdf"),
            &format!(
                "\"libraryfolders\"\n{{\n\t\"0\"\n\t{{\n\t\t\"path\"\t\t\"{here}\"\n\t\t\"apps\"\n\t\t{{\n\t\t\t\"570\"\t\t\"1\"\n\t\t}}\n\t}}\n\t\"1\"\n\t{{\n\t\t\"path\"\t\t\"{gone}\"\n\t}}\n}}\n"
            ),
        );
        write(
            &root.join("steamapps/appmanifest_570.acf"),
            &manifest(570, "Dota 2", "dota 2 beta", 4, 1765000000),
        );
        write(
            &root.join("steamapps/appmanifest_228980.acf"),
            &manifest(
                228980,
                "Steamworks Common Redistributables",
                "Steamworks Shared",
                4,
                0,
            ),
        );
        write(
            &root.join("steamapps/appmanifest_1493710.acf"),
            &manifest(
                1493710,
                "Proton Experimental",
                "Proton - Experimental",
                4,
                0,
            ),
        );
        write(
            &root.join("steamapps/appmanifest_1628350.acf"),
            &manifest(
                1628350,
                "Steam Linux Runtime 3.0 (sniper)",
                "SteamLinuxRuntime_sniper",
                4,
                0,
            ),
        );
        write(
            &root.join("steamapps/appmanifest_999.acf"),
            &manifest(999, "Half Downloaded", "half", 1026, 0),
        );
        dir
    }

    #[test]
    fn a_file_with_maps_without_end_is_refused_and_not_followed_down() {
        let deep = |depth: usize| format!("{}{}", "\"a\" {".repeat(depth), "}".repeat(depth));
        assert!(parse_vdf(&deep(20)).is_some());
        assert!(parse_vdf(&deep(100_000)).is_none());
    }

    #[test]
    fn parse_vdf_reads_nested_maps_and_escapes() {
        let doc = parse_vdf("\"a\"\n{\n\t\"path\"\t\"C:\\\\Games\"\n\t\"b\" { \"c\" \"d\" }\n}\n")
            .unwrap();
        let a = doc.get("a").unwrap();
        assert_eq!(a.text("path"), Some("C:\\Games"));
        assert_eq!(a.get("b").unwrap().text("c"), Some("d"));
        assert_eq!(a.text("PATH"), Some("C:\\Games"));
    }

    #[test]
    fn parse_vdf_rejects_unbalanced_braces() {
        assert!(parse_vdf("\"a\" { \"b\" \"c\"").is_none());
    }

    #[test]
    fn scan_reads_games_from_fixture() {
        let steam = steam_fixture();
        let games = scan(steam.path());
        assert_eq!(games.len(), 1, "{games:?}");
        let game = &games[0];
        assert_eq!(game.id, "steam:570");
        assert_eq!(game.source, Source::Steam);
        assert_eq!(game.name, "Dota 2");
        assert_eq!(game.last_played, Some(1765000000));
        assert_eq!(game.launch, LaunchSpec::SteamApp { appid: 570 });
        assert!(
            game.install_dir
                .as_ref()
                .unwrap()
                .ends_with("steamapps/common/dota 2 beta")
        );
        assert!(!game.missing);
    }

    #[test]
    fn scan_skips_missing_library_folder() {
        let steam = steam_fixture();
        assert_eq!(library_dirs(steam.path()), vec![steam.path().to_path_buf()]);
        assert_eq!(scan(steam.path()).len(), 1);
    }

    #[test]
    fn scan_excludes_tools_and_unfinished_installs() {
        let steam = steam_fixture();
        let ids: Vec<String> = scan(steam.path()).into_iter().map(|g| g.id).collect();
        for excluded in [
            "steam:228980",
            "steam:1493710",
            "steam:1628350",
            "steam:999",
        ] {
            assert!(
                !ids.contains(&excluded.to_owned()),
                "{excluded} should be excluded"
            );
        }
    }

    #[test]
    fn scan_treats_zero_last_played_as_never() {
        let steam = steam_fixture();
        write(
            &steam.path().join("steamapps/appmanifest_10.acf"),
            &manifest(10, "Never Played", "np", 4, 0),
        );
        let games = scan(steam.path());
        let game = games.iter().find(|g| g.id == "steam:10").unwrap();
        assert_eq!(game.last_played, None);
    }

    #[test]
    fn art_found_in_all_three_cache_layouts() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path();
        // Current layout: a hashed folder per picture.
        write(&cache.join("570/aaa/library_capsule.jpg"), "x");
        write(&cache.join("570/bbb/library_hero.jpg"), "x");
        write(&cache.join("570/ccc/logo.png"), "x");
        // Older layout: pictures directly in the app's folder.
        write(&cache.join("440/library_600x900.jpg"), "x");
        write(&cache.join("440/library_hero.jpg"), "x");
        write(&cache.join("440/logo.png"), "x");
        // Oldest layout: flat files prefixed with the app id.
        write(&cache.join("730_library_600x900.jpg"), "x");
        write(&cache.join("730_library_hero.jpg"), "x");
        write(&cache.join("730_logo.png"), "x");

        let new = art(cache, 570);
        assert!(new.cover.unwrap().ends_with("570/aaa/library_capsule.jpg"));
        assert!(new.hero.unwrap().ends_with("570/bbb/library_hero.jpg"));
        assert!(new.logo.unwrap().ends_with("570/ccc/logo.png"));

        let older = art(cache, 440);
        assert!(older.cover.unwrap().ends_with("440/library_600x900.jpg"));
        assert!(older.hero.unwrap().ends_with("440/library_hero.jpg"));
        assert!(older.logo.unwrap().ends_with("440/logo.png"));

        let oldest = art(cache, 730);
        assert!(oldest.cover.unwrap().ends_with("730_library_600x900.jpg"));
        assert!(oldest.hero.unwrap().ends_with("730_library_hero.jpg"));
        assert!(oldest.logo.unwrap().ends_with("730_logo.png"));
    }

    #[test]
    fn art_prefers_capsule_over_header() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path();
        write(&cache.join("570/aaa/library_header.jpg"), "x");
        write(&cache.join("570/header.jpg"), "x");
        assert!(
            art(cache, 570)
                .cover
                .unwrap()
                .to_string_lossy()
                .contains("header")
        );
        write(&cache.join("570/bbb/library_capsule.jpg"), "x");
        assert!(
            art(cache, 570)
                .cover
                .unwrap()
                .ends_with("570/bbb/library_capsule.jpg")
        );
    }

    #[test]
    fn art_missing_is_none() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(art(dir.path(), 570), Art::default());
    }
    /// A `shortcuts.vdf` with two entries, in the layout Steam writes.
    fn shortcuts_file() -> Vec<u8> {
        let mut bytes = b"\x00shortcuts\x00".to_vec();
        for (index, appid, name, exe, hidden) in [
            ("0", 0xd605_984e_u32, "MortalShell2", "\"D:\\GAMES\\MS\\MortalShell2.exe\"", 0_u8),
            ("1", 0x979f_83c3_u32, "Hellraiser", "\"D:\\GAMES\\H R\\Hellraiser.exe\"", 1_u8),
        ] {
            bytes.push(0);
            bytes.extend(index.as_bytes());
            bytes.push(0);
            bytes.extend(b"\x02appid\x00");
            bytes.extend(appid.to_le_bytes());
            bytes.extend(b"\x01AppName\x00");
            bytes.extend(name.as_bytes());
            bytes.push(0);
            bytes.extend(b"\x01Exe\x00");
            bytes.extend(exe.as_bytes());
            bytes.push(0);
            bytes.extend(b"\x01StartDir\x00D:\\GAMES\\\x00");
            bytes.extend(b"\x02IsHidden\x00");
            bytes.extend([hidden, 0, 0, 0]);
            bytes.extend(b"\x02LastPlayTime\x00\x39\xca\x20\x6b");
            bytes.extend(b"\x00tags\x00\x08\x08");
        }
        bytes.extend(b"\x08\x08");
        bytes
    }

    #[test]
    fn non_steam_games_are_read_from_the_binary_list() {
        let shortcuts = parse_shortcuts(&shortcuts_file());
        assert_eq!(shortcuts.len(), 2);
        assert_eq!(shortcuts[0].appid, 0xd605_984e);
        assert_eq!(shortcuts[0].name, "MortalShell2");
        assert_eq!(shortcuts[0].exe, PathBuf::from(r"D:\GAMES\MS\MortalShell2.exe"));
        assert_eq!(shortcuts[0].start_dir, Some(PathBuf::from(r"D:\GAMES\")));
        assert_eq!(shortcuts[0].last_played, 0x6b20_ca39);
        assert!(!shortcuts[0].hidden);
        assert!(shortcuts[1].hidden);
        assert_eq!(shortcuts[1].exe, PathBuf::from(r"D:\GAMES\H R\Hellraiser.exe"));
    }

    #[test]
    fn damaged_shortcut_lists_give_nothing() {
        assert!(parse_shortcuts(b"").is_empty());
        assert!(parse_shortcuts(b"\x00shortcuts\x00\x00\x30\x00\x02appid\x00\x01").is_empty());
        assert!(parse_shortcuts(b"not a list at all").is_empty());
    }

    #[test]
    fn steam_takes_the_id_in_the_high_half() {
        assert_eq!(shortcut_game_id(0xd605_984e), 0xd605_984e_0200_0000);
    }

    #[test]
    fn non_steam_games_start_through_steam_and_skip_hidden_ones() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("userdata").join("42").join("config");
        fs::create_dir_all(config.join("grid")).unwrap();
        fs::write(config.join("shortcuts.vdf"), shortcuts_file()).unwrap();
        fs::write(config.join("grid").join(format!("{}p.png", 0xd605_984e_u32)), b"x").unwrap();
        let games = shortcut_games(dir.path());
        assert_eq!(games.len(), 1);
        let game = &games[0].1;
        assert_eq!(game.id, format!("steam-shortcut:{}", 0xd605_984e_u32));
        assert_eq!(
            game.launch,
            LaunchSpec::SteamShortcut {
                appid: 0xd605_984e,
                exe: PathBuf::from(r"D:\GAMES\MS\MortalShell2.exe"),
            }
        );
        assert!(game.cover.is_some());
        assert_eq!(game.last_played, Some(0x6b20_ca39));
    }
    #[test]
    fn a_startup_entry_is_on_unless_its_record_says_otherwise() {
        assert!(startup_record_is_on(&[]));
        assert!(startup_record_is_on(&[2, 0, 0, 0]));
        assert!(startup_record_is_on(&[6, 0, 0, 0]));
        assert!(!startup_record_is_on(&[3, 0, 0, 0]));
        assert!(!startup_record_is_on(&[7, 0, 0, 0]));
    }

    #[test]
    fn admin_needs_are_read_from_settings_and_manifests() {
        assert!(compat_asks_for_admin("RUNASADMIN"));
        assert!(compat_asks_for_admin("~ HIGHDPIAWARE runasadmin "));
        assert!(!compat_asks_for_admin("HIGHDPIAWARE"));
        assert!(!compat_asks_for_admin(""));
        assert!(manifest_asks_for_admin(b"<requestedExecutionLevel level=\"requireAdministrator\"/>"));
        assert!(!manifest_asks_for_admin(b"<requestedExecutionLevel level=\"asInvoker\"/>"));
    }
}
