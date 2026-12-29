//! Desktop tidy-up: arranging the desktop's icons into groups, and putting
//! them back.
//!
//! Nothing on disk is moved, renamed or deleted. Only icon positions change.

pub mod group;
pub mod layout;
pub mod rustyfiles;
pub mod view;

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::store;
use layout::Cell;

const RECORD: &str = "desktop-layout.json";

/// A position on the desktop, in the desktop view's own pixels.
pub type Point = (i32, i32);

/// One icon's remembered position.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordedIcon {
    pub key: String,
    pub x: i32,
    pub y: i32,
}

/// What the displays were like when icon positions were read. Positions are
/// measured from the corner of a view that spans every display, so they mean
/// something else once that changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Screen {
    /// Where the view's corner is on the screen.
    pub origin: Point,
    /// The primary display's size in pixels, and its scale.
    pub size: Point,
    pub percent: u32,
    /// Every display as `(left, top, right, bottom)` on the screen.
    pub displays: Vec<(i32, i32, i32, i32)>,
}

impl Screen {
    /// Whether a position in the view is on one of the displays.
    fn shows(&self, at: Point) -> bool {
        let (x, y) = (at.0 + self.origin.0, at.1 + self.origin.1);
        self.displays
            .iter()
            .any(|(left, top, right, bottom)| (*left..*right).contains(&x) && (*top..*bottom).contains(&y))
    }
}

/// The owner's own layout, as it was before Tiddy first arranged the icons.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Record {
    pub icons: Vec<RecordedIcon>,
    /// The displays at the time. `None` in a record of an earlier version.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub screen: Option<Screen>,
}

/// Something that can report and set icon positions. The real desktop is one;
/// tests use a fake.
pub trait IconView {
    /// Every icon's key and position.
    fn positions(&self) -> Vec<(String, Point)>;
    /// Moves the icon with `key`. Returns false if there is no such icon.
    fn place(&mut self, key: &str, to: Point) -> bool;
    /// As [`Self::place`] for many icons, with the answer for each.
    fn place_all(&mut self, targets: &[(String, Point)]) -> Vec<bool> {
        targets.iter().map(|(key, to)| self.place(key, *to)).collect()
    }
    /// What the displays are like, if that can be told.
    fn screen(&self) -> Option<Screen> {
        None
    }
}

/// True when there is a layout to put back.
pub fn has_record(data_dir: &Path) -> bool {
    data_dir.join(RECORD).is_file()
}

/// Moves icons to `targets`. Before the first move it records where every
/// icon was, unless a record already exists: the record always holds the
/// owner's own layout, never one of Tiddy's. Returns how many icons moved.
pub fn arrange(view: &mut dyn IconView, data_dir: &Path, targets: &[(String, Point)]) -> usize {
    if !has_record(data_dir) {
        let record = Record {
            icons: view
                .positions()
                .into_iter()
                .map(|(key, (x, y))| RecordedIcon { key, x, y })
                .collect(),
            screen: view.screen(),
        };
        if store::save(data_dir, RECORD, &record).is_err() {
            // Without a record there would be no way back, so do nothing.
            return 0;
        }
    }
    view.place_all(targets).into_iter().filter(|moved| *moved).count()
}

/// How far recorded positions have to move to mean the same places on the
/// screen, or why they cannot.
fn shift(then: &Screen, now: &Screen) -> Result<Point, String> {
    if (then.size, then.percent) != (now.size, now.percent) {
        let ((width, height), percent) = (then.size, then.percent);
        return Err(format!(
            "Those icon places are for a main display of {width} by {height} at {percent} %. Set it to that first."
        ));
    }
    Ok((then.origin.0 - now.origin.0, then.origin.1 - now.origin.1))
}

/// Puts every recorded icon that is still on the desktop back where it was
/// and leaves icons that have appeared since alone. Returns how many icons
/// were put back.
///
/// The record is forgotten once every icon in it has been seen to. If the
/// displays are not as they were, icons on a display that is there go to the
/// same place on it; if any cannot, the record is kept and the error says
/// why.
pub fn put_back(view: &mut dyn IconView, data_dir: &Path) -> Result<usize, String> {
    if !has_record(data_dir) {
        return Ok(0);
    }
    let record: Record = store::load(data_dir, RECORD);
    // Records of earlier versions do not say what the displays were like.
    let screens = record.screen.as_ref().zip(view.screen());
    let (x, y) = match &screens {
        Some((then, now)) => shift(then, now)?,
        None => (0, 0),
    };
    let there: std::collections::HashSet<String> =
        view.positions().into_iter().map(|(key, _)| key).collect();
    let mut away = 0;
    let mut targets = Vec::new();
    for icon in record.icons.iter().filter(|icon| there.contains(&icon.key)) {
        let to = (icon.x + x, icon.y + y);
        if let Some((then, now)) = &screens
            && then.shows((icon.x, icon.y))
            && !now.shows(to)
        {
            away += 1;
        } else {
            targets.push((icon.key.clone(), to));
        }
    }
    let restored = view.place_all(&targets).into_iter().filter(|moved| *moved).count();
    if away > 0 {
        return Err(format!(
            "Put {restored} icons back. {away} more were on a display that is off now: turn it on and try again."
        ));
    }
    if restored < targets.len() {
        return Err(format!(
            "Windows moved only {restored} of {} icons. Try again.",
            targets.len()
        ));
    }
    let _ = std::fs::remove_file(data_dir.join(RECORD));
    Ok(restored)
}

/// The desktop's grid in pixels: where cell (0, 0) is and how far apart
/// cells are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridPixels {
    pub origin: Point,
    pub spacing: Point,
    pub columns: usize,
    pub rows: usize,
}

impl GridPixels {
    /// Works out the grid for an area `(left, top, right, bottom)` given the
    /// desktop's icon spacing and the position of any one existing icon,
    /// which shows how the grid is offset from the area's corner.
    pub fn fit(area: (i32, i32, i32, i32), spacing: Point, sample: Option<Point>) -> Self {
        let (left, top, right, bottom) = area;
        let (step_x, step_y) = (spacing.0.max(1), spacing.1.max(1));
        let (offset_x, offset_y) = sample
            .map(|(x, y)| ((x - left).rem_euclid(step_x), (y - top).rem_euclid(step_y)))
            .unwrap_or((0, 0));
        let origin = (left + offset_x, top + offset_y);
        let columns = ((right - origin.0) / step_x).max(0) as usize;
        let rows = ((bottom - origin.1) / step_y).max(0) as usize;
        Self {
            origin,
            spacing: (step_x, step_y),
            columns,
            rows,
        }
    }

    /// The pixel position of a cell.
    pub fn pixel(&self, cell: Cell) -> Point {
        (
            self.origin.0 + cell.0 as i32 * self.spacing.0,
            self.origin.1 + cell.1 as i32 * self.spacing.1,
        )
    }
}

/// A tidy-up worked out for the real desktop but not yet applied.
pub struct Planned {
    /// Every icon, its group, and where it would go (`None` if it does not fit).
    pub icons: Vec<(view::DesktopIcon, group::Group, Option<Point>)>,
    pub grid: GridPixels,
}

impl Planned {
    /// A line such as "42 icons: 9 games, 26 apps, 2 folders, 5 other".
    pub fn summary(&self) -> String {
        let parts: Vec<String> = group::Group::ALL
            .iter()
            .filter_map(|group| {
                let count = self.icons.iter().filter(|(_, g, _)| g == group).count();
                (count > 0).then(|| format!("{count} {}", group.noun()))
            })
            .collect();
        format!("{} icons: {}", self.icons.len(), parts.join(", "))
    }
}

/// Reads the real desktop and works out where each icon would go. Changes
/// nothing.
pub fn plan(desktop: &view::Desktop, games: &group::GameIndex) -> Result<Planned, String> {
    if desktop.auto_arrange() {
        return Err(
            "Turn off \"Auto arrange icons\" first (right-click the desktop, then View)."
                .to_owned(),
        );
    }
    let icons = desktop.icons();
    let area = desktop
        .work_area()
        .ok_or("The desktop's size could not be read.")?;
    // Any icon already on the primary display shows how the grid is offset.
    let sample = icons
        .iter()
        .map(|icon| icon.position)
        .find(|(x, y)| *x >= area.0 && *x < area.2 && *y >= area.1 && *y < area.3);
    let grid = GridPixels::fit(area, desktop.spacing(), sample);
    let grouped: Vec<(view::DesktopIcon, group::Group)> = icons
        .into_iter()
        .map(|icon| {
            let group = group::classify(&icon.info, games);
            (icon, group)
        })
        .collect();
    let wanted: Vec<layout::Icon> = grouped
        .iter()
        .map(|(icon, group)| layout::Icon {
            id: icon.key.clone(),
            name: icon.info.name.clone(),
            group: *group,
        })
        .collect();
    let cells = layout::plan(&wanted, &layout::GridSpec::new(grid.columns, grid.rows));
    let icons = grouped
        .into_iter()
        .map(|(icon, group)| {
            let to = cells
                .iter()
                .find(|(id, _)| *id == icon.key)
                .map(|(_, cell)| grid.pixel(*cell));
            (icon, group, to)
        })
        .collect();
    Ok(Planned { icons, grid })
}

/// Tidies the real desktop. Returns a summary line for the owner.
pub fn tidy(data_dir: &Path, games: &group::GameIndex) -> Result<String, String> {
    let mut desktop = view::Desktop::open().ok_or("The desktop could not be reached.")?;
    let planned = plan(&desktop, games)?;
    let targets: Vec<(String, Point)> = planned
        .icons
        .iter()
        .filter_map(|(icon, _, to)| to.map(|to| (icon.key.clone(), to)))
        .collect();
    if arrange(&mut desktop, data_dir, &targets) == 0 && !targets.is_empty() {
        return Err("The icons could not be moved.".to_owned());
    }
    Ok(planned.summary())
}

/// Puts the real desktop's icons back. Returns how many were moved.
pub fn put_back_now(data_dir: &Path) -> Result<usize, String> {
    let mut desktop = view::Desktop::open().ok_or("The desktop could not be reached.")?;
    put_back(&mut desktop, data_dir)
}

/// The names of everything in the desktop folders, sorted. A change in this
/// list means an icon was added or removed.
pub fn folder_listing(folders: &[std::path::PathBuf]) -> Vec<String> {
    let mut names: Vec<String> = folders
        .iter()
        .filter_map(|folder| std::fs::read_dir(folder).ok())
        .flatten()
        .flatten()
        .map(|entry| entry.path().to_string_lossy().to_lowercase())
        .filter(|path| !path.ends_with("desktop.ini"))
        .collect();
    names.sort();
    names
}

/// The two folders whose contents appear on the desktop: the owner's own and
/// the one shared by all users.
pub fn desktop_folders() -> Vec<std::path::PathBuf> {
    let mut folders: Vec<std::path::PathBuf> = crate::apps::desktop_dir().into_iter().collect();
    if let Some(public) = std::env::var_os("PUBLIC") {
        folders.push(std::path::PathBuf::from(public).join("Desktop"));
    }
    folders
}

// ----- which desktop ----------------------------------------------------------

/// The desktop Tidy works on. Each shell draws its own desktop and keeps
/// its icon positions its own way, so each needs its own way in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Backend {
    /// Explorer's desktop, through its folder view.
    Explorer,
    /// RustyFiles' desktop, through its layout file and a restart of its
    /// desktop (see [`rustyfiles`]).
    RustyFiles,
    /// A desktop Tidy cannot arrange yet, with the line that says so.
    Unsupported(String),
}

/// Chooses the backend. `layout_version` is `None` when RustyFiles' layout
/// file is missing, and `Some(None)` when it has no readable version.
/// `shell` names the program that draws the desktop, when it is known.
pub fn choose(
    explorer_view: bool,
    rustyfiles_host: bool,
    layout_version: Option<Option<u64>>,
    shell: Option<&str>,
) -> Backend {
    if explorer_view {
        return Backend::Explorer;
    }
    if rustyfiles_host {
        return match layout_version {
            None => Backend::Unsupported(
                "RustyFiles' desktop layout was not found, so Tidy cannot arrange it yet.".into(),
            ),
            Some(version) => match rustyfiles::version_refusal(version) {
                None => Backend::RustyFiles,
                Some(refusal) => Backend::Unsupported(refusal),
            },
        };
    }
    Backend::Unsupported(match shell {
        Some(name) => format!("Tidy does not support the desktop {name} draws yet."),
        None => "The desktop could not be reached.".into(),
    })
}

/// The programs behind the shell window and the taskbar.
fn shell_programs() -> Vec<std::path::PathBuf> {
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    crate::as_user::shell_processes()
        .into_iter()
        .filter_map(|id| {
            // SAFETY: the handle is owned by `Owned` and closed.
            let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id) }.ok()?;
            let process = crate::as_user::Owned(process);
            rustyfiles::program_of(process.0)
        })
        .collect()
}

/// The name to give the shell drawing the desktop: the first of its
/// programs that is not part of Windows, by file name without extension.
pub fn shell_name(programs: &[std::path::PathBuf], windows_folder: &str) -> Option<String> {
    let windows_folder = windows_folder.to_lowercase();
    programs
        .iter()
        .filter(|program| {
            !program
                .to_string_lossy()
                .to_lowercase()
                .starts_with(&windows_folder)
        })
        .find_map(|program| program.file_stem())
        .map(|stem| stem.to_string_lossy().into_owned())
}

/// Whether Explorer runs the shell: owns the shell window or the taskbar.
pub fn shell_is_explorer() -> bool {
    shell_programs().iter().any(|program| {
        program
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("explorer.exe"))
    })
}

/// Looks at the PC and chooses the backend. Reads, changes nothing.
pub fn backend() -> Backend {
    if view::Desktop::open().is_some() {
        return Backend::Explorer;
    }
    let host = rustyfiles::host_running();
    let version = if host {
        rustyfiles::layout_path()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .map(|text| {
                serde_json::from_str::<serde_json::Value>(&text)
                    .ok()
                    .and_then(|value| value.get("version").and_then(serde_json::Value::as_u64))
            })
    } else {
        None
    };
    let windows = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let name = shell_name(&shell_programs(), &windows);
    choose(false, host, version, name.as_deref())
}

/// The line the Desktop tab shows under its rows for `backend`.
pub fn summary(backend: &Backend, games: &group::GameIndex) -> String {
    match backend {
        Backend::Explorer => match view::Desktop::open() {
            Some(view) => match plan(&view, games) {
                Ok(planned) => planned.summary(),
                Err(error) => error,
            },
            None => "The desktop could not be reached.".to_owned(),
        },
        Backend::RustyFiles => match rustyfiles::plan(games) {
            Ok(planned) => format!(
                "{}. Tidy restarts RustyFiles' desktop for a moment.",
                planned.summary()
            ),
            Err(error) => error,
        },
        Backend::Unsupported(reason) => reason.clone(),
    }
}

/// Whether there is a layout to put back on this backend.
pub fn can_put_back(backend: &Backend, data_dir: &Path) -> bool {
    match backend {
        Backend::Explorer => has_record(data_dir),
        Backend::RustyFiles => rustyfiles::newest_backup_in(data_dir).is_some(),
        Backend::Unsupported(_) => false,
    }
}

/// The line said after RustyFiles' desktop was changed.
fn applied_line(applied: rustyfiles::Applied, done: &str) -> String {
    match applied {
        rustyfiles::Applied::Done => done.to_owned(),
        rustyfiles::Applied::DoneAfterStartingGuard => {
            format!("{done}. RustyFiles' desktop did not come back by itself, so Tidy started it.")
        }
    }
}

/// Tidies RustyFiles' desktop. Takes several seconds; call it off the
/// interface's thread.
pub fn tidy_rustyfiles(data_dir: &Path, games: &group::GameIndex) -> Result<String, String> {
    let planned = rustyfiles::plan(games)?;
    rustyfiles::apply_planned(&planned, data_dir)
        .map(|applied| applied_line(applied, "Desktop tidied"))
}

/// Puts RustyFiles' desktop back as it was before the last tidy-up.
pub fn put_back_rustyfiles(data_dir: &Path) -> Result<String, String> {
    rustyfiles::put_back(data_dir).map(|applied| applied_line(applied, "Icons put back"))
}

/// True while "Keep tidy" is on.
static KEEP_TIDY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static KEEP_TIDY_STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The settings as they are saved now, or `before` if there are none.
fn settings_now(data_dir: &Path, before: &crate::settings::Settings) -> crate::settings::Settings {
    const FILE: &str = "settings.json";
    if data_dir.join(FILE).is_file() {
        store::load(data_dir, FILE)
    } else {
        before.clone()
    }
}

/// Turns "Keep tidy" on or off. While on, a background thread re-tidies the
/// desktop when an icon is added to or removed from either desktop folder.
/// It does not react to the owner dragging icons around.
///
/// The thread sleeps until Windows says a name in one of the folders
/// changed; it does not look at the folders on a timer.
pub fn set_keep_tidy(on: bool, data_dir: std::path::PathBuf, settings: crate::settings::Settings) {
    use std::sync::atomic::Ordering;
    if KEEP_TIDY.swap(on, Ordering::Relaxed) != on {
        crate::quiet::ring();
    }
    if !on || KEEP_TIDY_STARTED.swap(true, Ordering::Relaxed) {
        return;
    }
    crate::quiet::spawn("tiddy-keep-tidy", move || {
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::Storage::FileSystem::{
            FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME, FindFirstChangeNotificationW,
            FindNextChangeNotification,
        };
        use windows::Win32::System::Threading::{INFINITE, WaitForMultipleObjects};
        crate::quiet::background_thread();
        let doorbell = crate::quiet::Doorbell::new();
        let folders = desktop_folders();
        let watches: Vec<HANDLE> = folders
            .iter()
            .filter_map(|folder| {
                let wide: Vec<u16> = folder
                    .as_os_str()
                    .to_string_lossy()
                    .encode_utf16()
                    .chain(std::iter::once(0))
                    .collect();
                // SAFETY: the path is null-terminated and outlives the call.
                unsafe {
                    FindFirstChangeNotificationW(
                        windows::core::PCWSTR(wide.as_ptr()),
                        false,
                        FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME,
                    )
                }
                .ok()
            })
            .collect();
        let mut known = folder_listing(&folders);
        let mut was_on = true;
        // A change was seen while a full-screen program was in front.
        let mut waiting = false;
        loop {
            let mut handles = watches.clone();
            handles.push(doorbell.handle());
            // Without any folder to watch, fall back to looking every three
            // seconds, as before.
            let limit = if watches.is_empty() { 3000 } else { INFINITE };
            // SAFETY: every handle is a change notification or the
            // doorbell's event, all kept open for the life of the thread.
            let woke = unsafe { WaitForMultipleObjects(&handles, false, limit) }.0 as usize;
            let folder_changed = woke < watches.len() || watches.is_empty();
            if folder_changed {
                // Changes come in bursts, such as a download being renamed
                // into place: let them settle first, as the old three-second
                // look did, then ask to hear of the next one.
                std::thread::sleep(std::time::Duration::from_secs(3));
                for watch in &watches {
                    // SAFETY: the handle came from FindFirstChangeNotificationW.
                    unsafe {
                        let _ = FindNextChangeNotification(*watch);
                    }
                }
            }
            crate::quiet::count(crate::quiet::Source::TidyCheck);
            if !KEEP_TIDY.load(Ordering::Relaxed) {
                // Switched off: nothing is read from disk.
                was_on = false;
                continue;
            }
            if !was_on {
                // Just switched back on: start from what is there now, so it
                // does not react to changes made while it was off.
                was_on = true;
                waiting = false;
                known = folder_listing(&folders);
                continue;
            }
            if !folder_changed && !waiting {
                // The doorbell rang for something else.
                continue;
            }
            // Tidying reads the whole library and moves icons, which can
            // wait while a game has the screen. The doorbell rings when it
            // leaves the front.
            waiting = crate::pill::fullscreen::full_screen_in_front();
            if waiting {
                continue;
            }
            if !shell_is_explorer() {
                // Only Explorer's desktop is kept tidy: another shell's
                // would have to be restarted for it. Nothing is read.
                continue;
            }
            let now = folder_listing(&folders);
            if now == known {
                continue;
            }
            known = now;
            // Give Explorer a moment to put the new icon on the desktop.
            std::thread::sleep(std::time::Duration::from_secs(2));
            // The thread lives for months, so the settings it was started
            // with may be long out of date.
            let settings = settings_now(&data_dir, &settings);
            let content = crate::content::load(&data_dir, &settings);
            let extra: Vec<std::path::PathBuf> = settings
                .game_folders
                .iter()
                .map(std::path::PathBuf::from)
                .collect();
            let games = group::GameIndex::new(
                content.all_games.iter().chain(&content.hidden_games),
                &extra,
            );
            let _ = tidy(&data_dir, &games);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fake {
        icons: Vec<(String, Point)>,
        screen: Option<Screen>,
        /// Icons Windows will not move.
        stuck: Vec<String>,
    }

    impl Fake {
        fn with(icons: &[(&str, Point)]) -> Self {
            Self {
                icons: icons.iter().map(|(k, p)| ((*k).to_owned(), *p)).collect(),
                ..Self::default()
            }
        }

        fn at(&self, key: &str) -> Option<Point> {
            self.icons.iter().find(|(k, _)| k == key).map(|(_, p)| *p)
        }
    }

    impl IconView for Fake {
        fn positions(&self) -> Vec<(String, Point)> {
            self.icons.clone()
        }

        fn screen(&self) -> Option<Screen> {
            self.screen.clone()
        }

        fn place(&mut self, key: &str, to: Point) -> bool {
            if self.stuck.iter().any(|stuck| stuck == key) {
                return false;
            }
            match self.icons.iter_mut().find(|(k, _)| k == key) {
                Some(icon) => {
                    icon.1 = to;
                    true
                }
                None => false,
            }
        }
    }

    fn targets(list: &[(&str, Point)]) -> Vec<(String, Point)> {
        list.iter().map(|(k, p)| ((*k).to_owned(), *p)).collect()
    }

    #[test]
    fn arranging_moves_icons_and_records_where_they_were() {
        let dir = tempfile::tempdir().unwrap();
        let mut view = Fake::with(&[("a", (10, 10)), ("b", (500, 300))]);
        let moved = arrange(
            &mut view,
            dir.path(),
            &targets(&[("a", (0, 0)), ("b", (0, 100))]),
        );
        assert_eq!(moved, 2);
        assert_eq!(view.at("a"), Some((0, 0)));
        assert!(has_record(dir.path()));
        let record: Record = store::load(dir.path(), RECORD);
        assert_eq!(record.icons.len(), 2);
        assert_eq!((record.icons[1].x, record.icons[1].y), (500, 300));
    }

    #[test]
    fn a_second_arrangement_keeps_the_original_record() {
        let dir = tempfile::tempdir().unwrap();
        let mut view = Fake::with(&[("a", (10, 10))]);
        arrange(&mut view, dir.path(), &targets(&[("a", (0, 0))]));
        arrange(&mut view, dir.path(), &targets(&[("a", (900, 900))]));
        assert_eq!(view.at("a"), Some((900, 900)));
        assert_eq!(put_back(&mut view, dir.path()), Ok(1));
        // Back to the owner's own position, not Tiddy's first arrangement.
        assert_eq!(view.at("a"), Some((10, 10)));
    }

    #[test]
    fn putting_back_handles_icons_that_came_and_went() {
        let dir = tempfile::tempdir().unwrap();
        let mut view = Fake::with(&[("stays", (10, 10)), ("leaves", (20, 20))]);
        arrange(
            &mut view,
            dir.path(),
            &targets(&[("stays", (0, 0)), ("leaves", (0, 100))]),
        );
        // One icon is deleted and a new one appears before the put-back.
        view.icons.retain(|(key, _)| key != "leaves");
        view.icons.push(("new".to_owned(), (700, 700)));

        assert_eq!(put_back(&mut view, dir.path()), Ok(1));
        assert_eq!(view.at("stays"), Some((10, 10)));
        assert_eq!(view.at("new"), Some((700, 700)));
        assert!(!has_record(dir.path()));
    }

    #[test]
    fn putting_back_with_no_record_does_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let mut view = Fake::with(&[("a", (10, 10))]);
        assert_eq!(put_back(&mut view, dir.path()), Ok(0));
        assert_eq!(view.at("a"), Some((10, 10)));
    }

    const MAIN: (i32, i32, i32, i32) = (0, 0, 3840, 2160);
    /// A second display to the left of the main one.
    const SIDE: (i32, i32, i32, i32) = (-1920, 0, 0, 1080);

    fn screen(displays: &[(i32, i32, i32, i32)]) -> Screen {
        Screen {
            origin: (displays.iter().map(|display| display.0).min().unwrap(), 0),
            size: (3840, 2160),
            percent: 150,
            displays: displays.to_vec(),
        }
    }

    #[test]
    fn icons_go_back_to_the_same_place_when_the_second_display_is_off() {
        let dir = tempfile::tempdir().unwrap();
        // The view begins at the second display, 1920 pixels to the left.
        let mut view = Fake::with(&[("main", (1930, 10)), ("side", (20, 20))]);
        view.screen = Some(screen(&[MAIN, SIDE]));
        arrange(&mut view, dir.path(), &targets(&[("main", (0, 0)), ("side", (0, 100))]));

        view.screen = Some(screen(&[MAIN]));
        let said = put_back(&mut view, dir.path()).unwrap_err();
        assert!(said.contains("1 more"), "{said}");
        assert_eq!(view.at("main"), Some((10, 10)));
        // Its place is not on any display now, so it is left, and remembered.
        assert_eq!(view.at("side"), Some((0, 100)));
        assert!(has_record(dir.path()));

        view.screen = Some(screen(&[MAIN, SIDE]));
        assert_eq!(put_back(&mut view, dir.path()), Ok(2));
        assert_eq!(view.at("main"), Some((1930, 10)));
        assert_eq!(view.at("side"), Some((20, 20)));
        assert!(!has_record(dir.path()));
    }

    #[test]
    fn places_for_another_resolution_or_scale_are_kept_for_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut view = Fake::with(&[("a", (3000, 10))]);
        view.screen = Some(screen(&[MAIN]));
        arrange(&mut view, dir.path(), &targets(&[("a", (0, 0))]));
        for (size, percent) in [((1920, 1440), 150), ((3840, 2160), 100)] {
            view.screen = Some(Screen {
                size,
                percent,
                ..screen(&[MAIN])
            });
            assert!(put_back(&mut view, dir.path()).unwrap_err().contains("3840 by 2160 at 150 %"));
            assert_eq!(view.at("a"), Some((0, 0)));
            assert!(has_record(dir.path()));
        }
    }

    #[test]
    fn a_record_of_an_earlier_version_is_still_put_back() {
        let dir = tempfile::tempdir().unwrap();
        let old = r#"{"icons": [{"key": "a", "x": 10, "y": 20}]}"#;
        std::fs::write(dir.path().join(RECORD), old).unwrap();
        let mut view = Fake::with(&[("a", (0, 0))]);
        view.screen = Some(screen(&[MAIN]));
        assert_eq!(put_back(&mut view, dir.path()), Ok(1));
        assert_eq!(view.at("a"), Some((10, 20)));
        assert!(!has_record(dir.path()));
    }

    #[test]
    fn the_record_is_kept_while_windows_will_not_move_an_icon() {
        let dir = tempfile::tempdir().unwrap();
        let mut view = Fake::with(&[("a", (10, 10)), ("b", (20, 20))]);
        arrange(&mut view, dir.path(), &targets(&[("a", (0, 0)), ("b", (0, 100))]));
        view.stuck.push("b".to_owned());
        assert!(put_back(&mut view, dir.path()).is_err());
        view.stuck.clear();
        assert_eq!(put_back(&mut view, dir.path()), Ok(2));
        assert_eq!(view.at("b"), Some((20, 20)));
    }

    #[test]
    fn keep_tidy_goes_by_the_settings_of_the_moment() {
        use crate::settings::Settings;
        let dir = tempfile::tempdir().unwrap();
        let with = |folder: &str| Settings {
            game_folders: vec![folder.to_owned()],
            ..Settings::default()
        };
        let first = with("C:/Old");
        assert_eq!(settings_now(dir.path(), &first).game_folders, first.game_folders);
        for folder in ["C:/New", "C:/Newer"] {
            store::save(dir.path(), "settings.json", &with(folder)).unwrap();
            assert_eq!(settings_now(dir.path(), &first).game_folders, [folder.to_owned()]);
        }
    }

    #[test]
    fn arranging_reports_only_icons_that_exist() {
        let dir = tempfile::tempdir().unwrap();
        let mut view = Fake::with(&[("a", (10, 10))]);
        let moved = arrange(
            &mut view,
            dir.path(),
            &targets(&[("a", (0, 0)), ("ghost", (5, 5))]),
        );
        assert_eq!(moved, 1);
    }

    #[test]
    fn folder_listing_notices_an_added_or_removed_file() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let folders = [a.path().to_path_buf(), b.path().to_path_buf()];
        std::fs::write(a.path().join("One.lnk"), "x").unwrap();
        std::fs::write(a.path().join("desktop.ini"), "x").unwrap();
        let before = folder_listing(&folders);
        assert_eq!(before.len(), 1);

        std::fs::write(b.path().join("Two.lnk"), "x").unwrap();
        let added = folder_listing(&folders);
        assert_ne!(added, before);
        assert_eq!(added.len(), 2);

        std::fs::remove_file(b.path().join("Two.lnk")).unwrap();
        assert_eq!(folder_listing(&folders), before);
        // A folder that does not exist is simply skipped.
        assert_eq!(
            folder_listing(&[a.path().join("missing")]),
            Vec::<String>::new()
        );
    }

    #[test]
    fn the_grid_follows_an_existing_icon_and_the_area() {
        // Icons 113 by 150 apart, with one known to sit at (19, 2).
        let grid = GridPixels::fit((0, 0, 3840, 2088), (113, 150), Some((245, 302)));
        assert_eq!(grid.origin, (19, 2));
        assert_eq!(grid.columns, 33);
        assert_eq!(grid.rows, 13);
        assert_eq!(grid.pixel((0, 0)), (19, 2));
        assert_eq!(grid.pixel((2, 3)), (245, 452));
    }

    #[test]
    fn the_grid_works_for_an_area_that_does_not_start_at_zero() {
        let grid = GridPixels::fit((1920, 0, 5760, 2160), (100, 100), Some((1935, 10)));
        assert_eq!(grid.origin, (1935, 10));
        assert_eq!(grid.pixel((1, 1)), (2035, 110));
        let none = GridPixels::fit((1920, 0, 5760, 2160), (100, 100), None);
        assert_eq!(none.origin, (1920, 0));
    }
}

#[cfg(test)]
mod backend_tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn explorer_comes_first_then_rustyfiles_then_a_plain_line() {
        assert_eq!(choose(true, true, Some(Some(1)), None), Backend::Explorer);
        assert_eq!(choose(false, true, Some(Some(1)), None), Backend::RustyFiles);
        let unsupported = |backend: Backend| match backend {
            Backend::Unsupported(line) => line,
            other => panic!("{other:?}"),
        };
        assert!(unsupported(choose(false, true, Some(Some(2)), None)).contains("version 2"));
        assert!(unsupported(choose(false, true, Some(None), None)).contains("no version"));
        assert!(unsupported(choose(false, true, None, None)).contains("not found"));
        assert!(unsupported(choose(false, false, None, Some("othershell"))).contains("othershell"));
        assert!(unsupported(choose(false, false, Some(Some(1)), None)).contains("could not be reached"));
    }

    #[test]
    fn the_shell_is_named_after_its_own_program_not_windows() {
        let programs = [
            PathBuf::from(r"C:\Windows\SystemApps\ShellAppRuntime.exe"),
            PathBuf::from(r"C:\Program Files\RustyFiles\rustyfiles.exe"),
        ];
        assert_eq!(shell_name(&programs, r"C:\WINDOWS").as_deref(), Some("rustyfiles"));
        assert_eq!(shell_name(&programs[..1], r"C:\Windows"), None);
        assert_eq!(shell_name(&[], r"C:\Windows"), None);
    }
}
