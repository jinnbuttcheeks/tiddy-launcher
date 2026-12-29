//! Applications: Start menu shortcuts, Store-style apps that have no
//! shortcut file, and programs the owner added by hand.

use std::path::{Path, PathBuf};

use crate::model::{App, Game, LaunchSpec, Source};

/// Words that mark a shortcut as something other than the app itself.
const NOISE: [&str; 9] = [
    "uninstall",
    "readme",
    "read me",
    "help",
    "website",
    "documentation",
    "manual",
    "license",
    "release notes",
];

/// The Start menu folders, least specific first: all users, then this user.
pub fn start_menu_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for var in ["ProgramData", "AppData"] {
        if let Some(base) = std::env::var_os(var) {
            dirs.push(PathBuf::from(base).join(r"Microsoft\Windows\Start Menu\Programs"));
        }
    }
    dirs
}

/// The folder holding shortcuts pinned to the Windows taskbar.
pub fn taskbar_dir() -> Option<PathBuf> {
    std::env::var_os("AppData").map(|base| {
        PathBuf::from(base).join(r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar")
    })
}

/// Finds every app shortcut under `dirs`, sorted by name without regard to case.
/// When two shortcuts share a name, the one from the later folder wins.
pub fn scan(dirs: &[PathBuf]) -> Vec<App> {
    from_shortcuts(&list_shortcuts(dirs))
}

/// A shortcut file and when it was last changed.
pub type Shortcut = (PathBuf, Option<std::time::SystemTime>);

/// The shortcut files under each of `dirs`, in path order.
pub fn list_shortcuts(dirs: &[PathBuf]) -> Vec<Vec<Shortcut>> {
    dirs.iter()
        .map(|dir| {
            let mut shortcuts = Vec::new();
            collect_shortcuts(dir, 0, &mut shortcuts);
            shortcuts.sort();
            shortcuts
        })
        .collect()
}

/// The apps that the shortcuts [`list_shortcuts`] found stand for.
pub fn from_shortcuts(listed: &[Vec<Shortcut>]) -> Vec<App> {
    let mut by_name: std::collections::HashMap<String, App> = std::collections::HashMap::new();
    for shortcuts in listed {
        for (shortcut, _) in shortcuts {
            let Some(name) = shortcut.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let key = name.to_lowercase();
            // Tiddy has no use for its own shortcut.
            if key == "tiddy" || NOISE.iter().any(|word| key.contains(word)) {
                continue;
            }
            let app = App {
                id: shortcut.to_string_lossy().to_lowercase(),
                name: name.to_owned(),
                shortcut: shortcut.clone(),
                pinned: false,
                launches: 0,
            };
            by_name.insert(key, app);
        }
    }
    let mut by_name: Vec<(String, App)> = by_name.into_iter().collect();
    by_name.sort_by(|a, b| a.0.cmp(&b.0));
    by_name.into_iter().map(|(_, app)| app).collect()
}

/// Where Windows lists every app, including the ones with no shortcut file.
const APPS_FOLDER: &str = "shell:AppsFolder";

/// Store-style ("packaged") apps, such as Claude, Calculator and Notepad.
/// They have no shortcut file in the Start menu, so [`scan`] cannot see
/// them; Windows lists them in its Applications folder instead. Each one is
/// opened, and its icon found, through its name in that folder.
pub fn packaged() -> Vec<App> {
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree};
    use windows::Win32::UI::Shell::{
        BHID_EnumItems, IEnumShellItems, IShellItem, SHCreateItemFromParsingName,
        SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING,
    };
    use windows::core::{HSTRING, PWSTR};

    // SAFETY: the string is a PWSTR handed over by the shell, valid until it
    // is freed here.
    unsafe fn take(text: PWSTR) -> Option<String> {
        if text.is_null() {
            return None;
        }
        let owned = unsafe { text.to_string() }.ok();
        unsafe { CoTaskMemFree(Some(text.as_ptr().cast())) };
        owned
    }

    let mut found: Vec<(String, String)> = Vec::new();
    // SAFETY: COM is initialised on this thread before use, and every
    // interface is released when its wrapper is dropped.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let Ok(folder) = SHCreateItemFromParsingName::<_, _, IShellItem>(
            &HSTRING::from(APPS_FOLDER),
            None,
        ) else {
            return Vec::new();
        };
        let Ok(items) = folder.BindToHandler::<_, IEnumShellItems>(None, &BHID_EnumItems) else {
            return Vec::new();
        };
        loop {
            let mut one: [Option<IShellItem>; 1] = [None];
            let mut fetched = 0_u32;
            if items.Next(&mut one, Some(&mut fetched)).is_err() || fetched == 0 {
                break;
            }
            let Some(item) = one[0].take() else {
                break;
            };
            let name = item.GetDisplayName(SIGDN_NORMALDISPLAY).ok().and_then(|t| take(t));
            let id = item.GetDisplayName(SIGDN_PARENTRELATIVEPARSING).ok().and_then(|t| take(t));
            if let (Some(name), Some(id)) = (name, id) {
                found.push((name, id));
            }
        }
    }
    packaged_from(found)
}

/// When a packaged app was last added to or removed from this PC: Windows
/// gives each one a folder of its own in `%LOCALAPPDATA%\\Packages`.
pub fn packages_changed() -> Option<std::time::SystemTime> {
    use windows::Win32::UI::Shell::FOLDERID_LocalAppData;
    let packages = known_folder(&FOLDERID_LocalAppData)?.join("Packages");
    std::fs::metadata(packages).and_then(|meta| meta.modified()).ok()
}

/// Turns (name, id) pairs from Windows' Applications folder into apps,
/// keeping only the packaged ones: their ids have the form `Package!App`.
/// Everything else in that folder is a shortcut [`scan`] already finds.
pub fn packaged_from(listed: Vec<(String, String)>) -> Vec<App> {
    listed
        .into_iter()
        .filter(|(name, id)| {
            let key = name.to_lowercase();
            id.contains('!') && !name.is_empty() && !NOISE.iter().any(|word| key.contains(word))
        })
        .map(|(name, id)| {
            let target = format!(r"{APPS_FOLDER}\{id}");
            App {
                id: target.to_lowercase(),
                name,
                shortcut: PathBuf::from(target),
                pinned: false,
                launches: 0,
            }
        })
        .collect()
}

/// Adds the apps in `more` whose names are not already in `apps`, and puts
/// the whole list back in name order.
pub fn merge(apps: &mut Vec<App>, more: Vec<App>) {
    let mut names: std::collections::HashSet<String> =
        apps.iter().map(|app| app.name.to_lowercase()).collect();
    for app in more {
        if names.insert(app.name.to_lowercase()) {
            apps.push(app);
        }
    }
    apps.sort_by_cached_key(|app| app.name.to_lowercase());
}

const CHOICES_FILE: &str = "apps.json";

/// A program the owner added to the apps by hand.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct Added {
    pub name: String,
    pub path: PathBuf,
}

/// What the owner chose about the apps list.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Choices {
    /// Ids of apps left out of the list, Home and search.
    pub hidden: Vec<String>,
    /// Programs added by hand.
    pub added: Vec<Added>,
    /// Ids of apps the owner moved to the Library as games.
    pub games: Vec<String>,
    /// Ids of apps that look like games but the owner moved back to Apps.
    pub not_games: Vec<String>,
}

impl Choices {
    /// The added programs as apps.
    pub fn added_apps(&self) -> Vec<App> {
        self.added
            .iter()
            .map(|added| App {
                id: added.path.to_string_lossy().to_lowercase(),
                name: added.name.clone(),
                shortcut: added.path.clone(),
                pinned: false,
                launches: 0,
            })
            .collect()
    }
}

pub fn choices(dir: &Path) -> Choices {
    crate::store::load(dir, CHOICES_FILE)
}

/// Hides an app, or shows it again.
pub fn set_hidden(dir: &Path, id: &str, hidden: bool) {
    change_choices(dir, |choices| {
        choices.hidden.retain(|entry| entry != id);
        if hidden {
            choices.hidden.push(id.to_owned());
        }
    });
}

/// Has `with` change the owner's choices, and saves them.
fn change_choices(dir: &Path, with: impl FnOnce(&mut Choices)) {
    let _ = crate::store::change(dir, CHOICES_FILE, |choices| {
        with(choices);
        true
    });
}

/// Adds a program (or a shortcut to one) to the apps, named after its file.
/// Adding the same file twice keeps one entry. Returns the name it was given.
pub fn add(dir: &Path, path: &Path) -> String {
    let name = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| "App".to_owned());
    change_choices(dir, |choices| {
        choices.added.retain(|added| added.path != path);
        choices.added.push(Added {
            name: name.clone(),
            path: path.to_path_buf(),
        });
        // Adding something that was hidden shows it again.
        let id = path.to_string_lossy().to_lowercase();
        choices.hidden.retain(|entry| *entry != id);
    });
    name
}

/// Moves an app to the Library as a game, or back to the Apps list.
pub fn set_game(dir: &Path, id: &str, is_game: bool) {
    change_choices(dir, |choices| {
        choices.games.retain(|entry| entry != id);
        choices.not_games.retain(|entry| entry != id);
        if is_game {
            choices.games.push(id.to_owned());
        } else {
            choices.not_games.push(id.to_owned());
        }
    });
}

/// True when an app is really a game: the owner said so, or it looks like
/// one and the owner has not said otherwise. `target` says where a shortcut
/// points; it is only asked when that matters.
pub fn is_game(
    app: &App,
    choices: &Choices,
    game_folders: &[PathBuf],
    target: impl FnOnce(&Path) -> Option<PathBuf>,
) -> bool {
    if choices.games.contains(&app.id) {
        return true;
    }
    if choices.not_games.contains(&app.id) {
        return false;
    }
    let is_shortcut = app
        .shortcut
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"));
    let target = if is_shortcut && !game_folders.is_empty() {
        target(&app.shortcut)
    } else {
        None
    };
    looks_like_game(app, target.as_deref(), game_folders)
}

/// Where a shortcut points, read on whatever thread asks.
pub fn link_target(shortcut: &Path) -> Option<PathBuf> {
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
    // SAFETY: initialising COM on a thread more than once is allowed.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    crate::desktop::view::shortcut_target(shortcut)
}

/// The signs that an app is a game: Windows registered it as one, its
/// shortcut sits in a Start menu folder called Games, or the program it
/// points at (`target`) lives in one of the owner's game folders.
pub fn looks_like_game(app: &App, target: Option<&Path>, game_folders: &[PathBuf]) -> bool {
    if app.id.starts_with("shell:appsfolder") {
        return app.id.ends_with("!game");
    }
    let in_games_folder = app
        .shortcut
        .parent()
        .into_iter()
        .flat_map(Path::components)
        .any(|part| part.as_os_str().eq_ignore_ascii_case("games"));
    let lower = |path: &Path| path.to_string_lossy().replace('/', "\\").to_lowercase();
    let in_game_folder = target.is_some_and(|target| {
        let target = lower(target);
        game_folders.iter().any(|folder| {
            let folder = lower(folder);
            let folder = folder.trim_end_matches('\\');
            !folder.is_empty()
                && target
                    .strip_prefix(folder)
                    .is_some_and(|rest| rest.starts_with('\\'))
        })
    });
    in_games_folder || in_game_folder
}

/// The id a game made from the app with id `app_id` gets.
pub fn game_id(app_id: &str) -> String {
    format!("app:{app_id}")
}

/// An app shown in the Library as a game. It has no cover art; its icon
/// stands in.
pub fn as_game(app: &App) -> Game {
    Game {
        id: game_id(&app.id),
        source: Source::App,
        name: app.name.clone(),
        cover: None,
        hero: None,
        logo: None,
        launch: LaunchSpec::Open {
            target: app.shortcut.clone(),
        },
        last_played: None,
        install_dir: None,
        process_name: None,
        missing: false,
    }
}

/// How many folders deep the Start menu is searched.
const MAX_DEPTH: usize = 4;

fn collect_shortcuts(dir: &Path, depth: usize, out: &mut Vec<Shortcut>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        // What an entry is comes with the listing, except for a link, which
        // is looked through.
        let is_folder = match entry.file_type() {
            Ok(kind) if !kind.is_symlink() => kind.is_dir(),
            _ => path.is_dir(),
        };
        if is_folder {
            if depth < MAX_DEPTH {
                collect_shortcuts(&path, depth + 1, out);
            }
        } else if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
        {
            let changed = entry.metadata().and_then(|meta| meta.modified()).ok();
            out.push((path, changed));
        }
    }
}

/// The owner's Desktop folder, wherever Windows keeps it (it may be inside OneDrive).
pub fn desktop_dir() -> Option<PathBuf> {
    use windows::Win32::UI::Shell::FOLDERID_Desktop;
    known_folder(&FOLDERID_Desktop)
}

/// Where Windows keeps one of its standard folders.
pub fn known_folder(id: &windows::core::GUID) -> Option<PathBuf> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{KF_FLAG_DEFAULT, SHGetKnownFolderPath};

    // SAFETY: the returned string is owned by the caller and freed below
    // after being copied.
    unsafe {
        let raw = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let path = raw.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(raw.as_ptr().cast()));
        path
    }
}

/// The ids of the apps in `apps` whose names match shortcuts sitting directly
/// in `folders`. Matches from earlier folders come first; within a folder they
/// are in name order. Used once, on first run, to start the home screen with
/// what the owner already keeps on the taskbar and the Desktop.
pub fn seed_pins(apps: &[App], folders: &[PathBuf]) -> Vec<String> {
    let mut pins: Vec<String> = Vec::new();
    for folder in folders {
        let mut shortcuts = Vec::new();
        collect_shortcuts(folder, MAX_DEPTH, &mut shortcuts);
        let names: Vec<String> = shortcuts
            .iter()
            .filter_map(|(path, _)| path.file_stem().and_then(|s| s.to_str()))
            .map(str::to_lowercase)
            .collect();
        for app in apps {
            if names.contains(&app.name.to_lowercase()) && !pins.contains(&app.id) {
                pins.push(app.id.clone());
            }
        }
    }
    pins
}

/// A 256-pixel PNG of the icon Windows shows for `source` (a shortcut or a
/// program), cached in `cache_dir`. Returns the cached file when it exists.
pub fn icon_png(source: &Path, cache_dir: &Path) -> Option<PathBuf> {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    source.to_string_lossy().to_lowercase().hash(&mut hasher);
    let out = cache_dir.join(format!("app-{:016x}.png", hasher.finish()));
    if out.is_file() {
        return Some(out);
    }
    let rgba = shell_icon(source)?;
    std::fs::create_dir_all(cache_dir).ok()?;
    // Written under another name first: a file cut short by Tiddy being
    // ended would otherwise be taken for the icon from then on.
    let unfinished = out.with_extension(format!("{}.tmp", std::process::id()));
    image::RgbaImage::from_raw(ICON_PX as u32, ICON_PX as u32, rgba)?
        .save_with_format(&unfinished, image::ImageFormat::Png)
        .ok()?;
    std::fs::rename(&unfinished, &out).ok()?;
    // Up to 0.7 it had another name, and may be one of the wrong ones that
    // `shell_icon` tells of.
    let _ = std::fs::remove_file(cache_dir.join(format!("icon-{:016x}.png", hasher.finish())));
    Some(out)
}

const ICON_PX: i32 = 256;

/// Asks the Windows shell for an item's icon as straight-alpha RGBA pixels.
/// One at a time: asked by several threads at once, Windows gives some of
/// them a small icon in a frame in place of the large one there is.
fn shell_icon(source: &Path) -> Option<Vec<u8>> {
    static ASKING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one_at_a_time = ASKING.lock();
    use windows::Win32::Foundation::SIZE;
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits,
        ReleaseDC,
    };
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
    use windows::Win32::UI::Shell::{
        IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_ICONONLY,
    };
    use windows::core::HSTRING;

    let mut pixels = vec![0_u8; (ICON_PX * ICON_PX * 4) as usize];
    // SAFETY: COM is initialised on this thread before use. The bitmap handle
    // returned by the shell is owned here and deleted after its pixels are
    // copied into a buffer of exactly the size described by the header.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let factory: IShellItemImageFactory =
            SHCreateItemFromParsingName(&HSTRING::from(source.as_os_str()), None).ok()?;
        let bitmap = factory
            .GetImage(
                SIZE {
                    cx: ICON_PX,
                    cy: ICON_PX,
                },
                SIIGBF_ICONONLY,
            )
            .ok()?;
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: ICON_PX,
                // A negative height asks for rows from the top down.
                biHeight: -ICON_PX,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let screen = GetDC(None);
        let rows = GetDIBits(
            screen,
            bitmap,
            0,
            ICON_PX as u32,
            Some(pixels.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        );
        ReleaseDC(None, screen);
        let _ = DeleteObject(bitmap.into());
        if rows != ICON_PX {
            return None;
        }
    }
    Some(bgra_premultiplied_to_rgba(pixels))
}

/// Converts the shell's pixel format (blue first, colour already multiplied
/// by alpha) to plain RGBA. Icons with no alpha channel at all become opaque.
fn bgra_premultiplied_to_rgba(mut pixels: Vec<u8>) -> Vec<u8> {
    let has_alpha = pixels.chunks_exact(4).any(|p| p[3] != 0);
    for p in pixels.chunks_exact_mut(4) {
        p.swap(0, 2);
        if !has_alpha {
            p[3] = 255;
        } else if p[3] != 0 && p[3] != 255 {
            let alpha = u32::from(p[3]);
            for channel in &mut p[..3] {
                *channel = ((u32::from(*channel) * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
    }
    pixels
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// Whether an icon is a small one in the middle of a thin frame.
    fn framed(icon: &[u8]) -> bool {
        let alpha = |x: usize, y: usize| icon[(y * ICON_PX as usize + x) * 4 + 3];
        let clear = (20..236).all(|x| (20..60).all(|y| alpha(x, y) == 0));
        clear && (0..256).any(|x| alpha(x, 0) != 0)
    }

    /// The programs whose icons come out framed when `threads` ask. Windows
    /// answers the same from then on, so only the first time counts.
    fn framed_with(threads: usize) -> String {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let mut apps = scan(&start_menu_dirs());
        merge(&mut apps, packaged());
        let next = AtomicUsize::new(0);
        let found = std::sync::Mutex::new(Vec::new());
        std::thread::scope(|scope| {
            for _ in 0..threads {
                scope.spawn(|| {
                    while let Some(app) = apps.get(next.fetch_add(1, Ordering::Relaxed)) {
                        if shell_icon(&app.shortcut).is_some_and(|icon| framed(&icon)) {
                            found.lock().unwrap().push(app.name.clone());
                        }
                    }
                });
            }
        });
        let mut found = found.into_inner().unwrap();
        found.sort();
        format!("framed: {found:?}")
    }

    /// Some programs have no large icon, so what one thread gets is what is
    /// right. Each count of threads needs a process of its own.
    #[test]
    #[ignore = "reads the icons of this PC's programs"]
    fn icons_asked_for_at_once_are_those_asked_for_one_at_a_time() {
        const THREADS: &str = "TIDDY_TEST_ICON_THREADS";
        if let Ok(threads) = std::env::var(THREADS) {
            println!("{}", framed_with(threads.parse().unwrap()));
            return;
        }
        let with = |threads: &str| {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["icons_asked_for_at_once", "--ignored", "--nocapture"])
                .env(THREADS, threads)
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&output.stdout).into_owned();
            let line = text.lines().find(|line| line.contains("framed: "));
            line.unwrap_or_else(|| panic!("{text}")).to_owned()
        };
        let right = with("1");
        for _ in 0..3 {
            assert_eq!(with("4"), right);
        }
    }

    #[test]
    fn an_icon_an_older_version_kept_is_made_anew() {
        let dir = tempfile::tempdir().unwrap();
        let program = std::env::current_exe().unwrap();
        let made = icon_png(&program, dir.path()).unwrap();
        let old = made.with_file_name(
            made.file_name().unwrap().to_str().unwrap().replace("app-", "icon-"),
        );
        fs::rename(&made, &old).unwrap();
        assert_eq!(icon_png(&program, dir.path()), Some(made.clone()));
        assert!(made.is_file() && !old.exists());
    }

    fn touch(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "x").unwrap();
    }

    fn names(apps: &[App]) -> Vec<&str> {
        apps.iter().map(|a| a.name.as_str()).collect()
    }

    #[test]
    fn scan_finds_lnk_files_recursively() {
        let dir = tempfile::tempdir().unwrap();
        touch(&dir.path().join("b.lnk"));
        touch(&dir.path().join("Sub/Deep/A.lnk"));
        touch(&dir.path().join("desktop.ini"));
        touch(&dir.path().join("Notes.txt"));
        let apps = scan(&[dir.path().to_path_buf()]);
        assert_eq!(names(&apps), ["A", "b"]);
        assert_eq!(
            apps[0].id,
            apps[0].shortcut.to_string_lossy().to_lowercase()
        );
        assert!(!apps[0].pinned);
    }

    #[test]
    fn scan_skips_uninstallers_and_docs() {
        let dir = tempfile::tempdir().unwrap();
        for name in [
            "Uninstall Foo",
            "Foo Readme",
            "Foo Help",
            "Foo Website",
            "Foo Documentation",
            "Foo",
        ] {
            touch(&dir.path().join(format!("{name}.lnk")));
        }
        assert_eq!(names(&scan(&[dir.path().to_path_buf()])), ["Foo"]);
    }

    #[test]
    fn scan_dedupes_same_name_across_dirs() {
        let all_users = tempfile::tempdir().unwrap();
        let this_user = tempfile::tempdir().unwrap();
        touch(&all_users.path().join("Steam/Steam.lnk"));
        touch(&this_user.path().join("steam.lnk"));
        let apps = scan(&[
            all_users.path().to_path_buf(),
            this_user.path().to_path_buf(),
        ]);
        assert_eq!(apps.len(), 1);
        assert!(apps[0].shortcut.starts_with(this_user.path()));
    }

    #[test]
    fn scan_ignores_folders_that_do_not_exist() {
        let dir = tempfile::tempdir().unwrap();
        touch(&dir.path().join("A.lnk"));
        let apps = scan(&[dir.path().join("nope"), dir.path().to_path_buf()]);
        assert_eq!(names(&apps), ["A"]);
    }

    #[test]
    fn pixel_conversion_swaps_channels_and_undoes_premultiplication() {
        // Half-transparent pure red, stored blue-first and premultiplied.
        let converted = bgra_premultiplied_to_rgba(vec![0, 0, 128, 128, 10, 20, 30, 255]);
        assert_eq!(&converted[..4], &[255, 0, 0, 128]);
        assert_eq!(&converted[4..], &[30, 20, 10, 255]);
    }

    #[test]
    fn pixel_conversion_makes_alpha_less_icons_opaque() {
        let converted = bgra_premultiplied_to_rgba(vec![1, 2, 3, 0, 4, 5, 6, 0]);
        assert_eq!(converted, [3, 2, 1, 255, 6, 5, 4, 255]);
    }

    #[test]
    fn seed_pins_matches_shortcuts_by_name_taskbar_first() {
        let menu = tempfile::tempdir().unwrap();
        let taskbar = tempfile::tempdir().unwrap();
        let desktop = tempfile::tempdir().unwrap();
        for name in ["Brave", "Discord", "Mpv", "Zotero"] {
            touch(&menu.path().join(format!("{name}.lnk")));
        }
        touch(&taskbar.path().join("zotero.lnk"));
        touch(&taskbar.path().join("Not In Menu.lnk"));
        touch(&desktop.path().join("mpv.lnk"));
        touch(&desktop.path().join("Discord.lnk"));
        touch(&desktop.path().join("Zotero.lnk"));
        touch(&desktop.path().join("Folder/Brave.lnk"));
        let apps = scan(&[menu.path().to_path_buf()]);
        let id = |name: &str| apps.iter().find(|a| a.name == name).unwrap().id.clone();
        let pins = seed_pins(
            &apps,
            &[taskbar.path().to_path_buf(), desktop.path().to_path_buf()],
        );
        // Taskbar first, then the Desktop in name order, nothing twice, and
        // shortcuts inside Desktop folders are not counted.
        assert_eq!(pins, [id("Zotero"), id("Discord"), id("Mpv")]);
    }
    #[test]
    fn packaged_keeps_only_package_ids() {
        let apps = packaged_from(vec![
            ("Claude".into(), "Claude_pzs8sxrjxfjjc!Claude".into()),
            ("Steam".into(), r"{6D809377}\Steam\steam.exe".into()),
            ("Get Help".into(), "Microsoft.GetHelp_8wekyb3d8bbwe!App".into()),
        ]);
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].name, "Claude");
        assert_eq!(
            apps[0].shortcut,
            PathBuf::from(r"shell:AppsFolder\Claude_pzs8sxrjxfjjc!Claude")
        );
    }

    #[test]
    fn merge_skips_names_already_present_and_sorts() {
        let app = |name: &str, id: &str| App {
            id: id.into(),
            name: name.into(),
            shortcut: PathBuf::from(id),
            pinned: false,
            launches: 0,
        };
        let mut apps = vec![app("Brave", "a"), app("Zotero", "b")];
        merge(&mut apps, vec![app("brave", "c"), app("Claude", "d")]);
        let ids: Vec<&str> = apps.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, ["a", "d", "b"]);
    }

    #[test]
    fn hiding_adding_and_showing_are_remembered() {
        let dir = tempfile::tempdir().unwrap();
        set_hidden(dir.path(), "one", true);
        set_hidden(dir.path(), "one", true);
        assert_eq!(choices(dir.path()).hidden, ["one"]);
        set_hidden(dir.path(), "one", false);
        assert!(choices(dir.path()).hidden.is_empty());

        let exe = Path::new(r"C:\Tools\Thing.exe");
        set_hidden(dir.path(), r"c:\tools\thing.exe", true);
        assert_eq!(add(dir.path(), exe), "Thing");
        assert_eq!(add(dir.path(), exe), "Thing");
        let saved = choices(dir.path());
        assert_eq!(saved.added.len(), 1);
        assert!(saved.hidden.is_empty());
        assert_eq!(saved.added_apps()[0].id, r"c:\tools\thing.exe");
    }
    #[test]
    fn games_are_recognised_by_folder_registration_and_owner_choice() {
        let app = |id: &str, path: &str| App {
            id: id.to_lowercase(),
            name: "X".into(),
            shortcut: PathBuf::from(path),
            pinned: false,
            launches: 0,
        };
        let folders = [PathBuf::from(r"D:\GAMES")];
        let menu = r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs";
        let in_games = app("a", &format!(r"{menu}\Games\Cyberpunk 2077\Cyberpunk 2077.lnk"));
        assert!(looks_like_game(&in_games, None, &folders));
        let plain = app("b", &format!(r"{menu}\Zotero.lnk"));
        assert!(!looks_like_game(&plain, None, &folders));
        assert!(looks_like_game(&plain, Some(Path::new(r"d:\games\Thing\thing.exe")), &folders));
        assert!(!looks_like_game(&plain, Some(Path::new(r"D:\GAMESTUFF\thing.exe")), &folders));
        let minecraft = r"shell:AppsFolder\Microsoft.MinecraftUWP_8wekyb3d8bbwe!Game";
        assert!(looks_like_game(&app(minecraft, minecraft), None, &[]));
        let notepad = r"shell:AppsFolder\Microsoft.WindowsNotepad_8wekyb3d8bbwe!App";
        assert!(!looks_like_game(&app(notepad, notepad), None, &[]));

        // The owner's word beats the signs, both ways.
        let dir = tempfile::tempdir().unwrap();
        set_game(dir.path(), "b", true);
        set_game(dir.path(), "a", false);
        let saved = choices(dir.path());
        assert!(is_game(&plain, &saved, &[], |_| None));
        assert!(!is_game(&in_games, &saved, &[], |_| None));
        set_game(dir.path(), "a", true);
        assert_eq!(choices(dir.path()).not_games, Vec::<String>::new());
        assert_eq!(as_game(&plain).id, "app:b");
    }
}
