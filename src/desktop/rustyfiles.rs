//! Tidying the desktop RustyFiles draws when it is the Windows shell.
//!
//! RustyFiles (github.com/gelenmedya/rustyfiles, MIT) keeps its icon grid
//! in `%APPDATA%\rustyfiles\desktop-layout.json` and reads it only when its
//! shell host starts. What this module relies on, from RustyFiles 1.3.2:
//!
//! - `crates/rf-core/src/desktop/store.rs` (`Store`, `Slot`,
//!   `MonitorLayout`): the file is `version` 1 with `icon_size`,
//!   `auto_arrange`, `spacing {icon, x, y}`, a placement counter `clock`,
//!   and `layouts`, keyed by display device path and then by mode
//!   `"<W>x<H>@<scale%>"`. Each mode holds `items`, key to
//!   `{col, row, dx, dy, at}`. `at` is the value of `clock` when the item
//!   was placed: the smaller `at` keeps a cell two items claim. `dx` and
//!   `dy` are offsets inside the cell, used only when `align_to_grid` is
//!   off. Unknown fields are ignored, and dropped when RustyFiles next
//!   saves.
//! - `crates/rf-core/src/desktop/items.rs` (`ItemId`): `u:<name>` is a file
//!   in the owner's Desktop folder and `p:<name>` one in the Public Desktop
//!   folder, the name in lower case; `::{CLSID}` is a shell item such as
//!   the Recycle Bin.
//! - `crates/rf-core/src/desktop/grid.rs` (`Grid`, `metrics_spaced`) and
//!   `layout.rs` (`layout_key`): cells are laid out from the top left of
//!   the display's work area, column by column. A cell is
//!   `max(icon + spacing.x - spacing.icon, 64)` pixels across and
//!   `max(icon + spacing.y - spacing.icon, 64)` down at 100 %, scaled by the
//!   display's scale and rounded half up; without `spacing` it is
//!   `max(icon + 27, 64)` both ways. The columns are the work area's width
//!   divided by the cell width; the rows likewise, plus one more when the
//!   rest is at least `max(4/5 of a cell, the icon)`. The mode's width and
//!   height are the display's real pixels, and the scale is
//!   `(dpi * 100 + 48) / 96`.
//! - `crates/rf-win/src/desktop/monitors.rs`: the display key is the
//!   device interface name from `EnumDisplayDevicesW` with
//!   `EDD_GET_DEVICE_INTERFACE_NAME`.
//! - `crates/rf-shellguard/src/machine.rs`: the guard starts the host
//!   (`rustyfiles.exe --shell --mode shell`) again at once, without counting
//!   a crash, when the host exits with code 77 (`EXIT_RESTART`) after more
//!   than three seconds. Code 78 sends the PC back to Explorer and is never
//!   used here; any other code counts as a crash.
//!
//! So a tidy-up writes the new cells to the file and ends the host with
//! code 77; the host the guard starts reads the new layout.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Map, Value};

use super::group::{self, Group, IconInfo};
use super::layout;

/// The only version of the file this module reads.
pub const VERSION: u64 = 1;
/// The exit code that has RustyFiles' guard restart the host without
/// counting a crash.
pub const EXIT_RESTART: u32 = 77;
/// The host must have been running this long before it is restarted, well
/// beyond the guard's three seconds for a fast crash.
pub const MIN_HOST_UPTIME: Duration = Duration::from_secs(10);
/// The least time between two layouts Tiddy applies.
pub const MIN_BETWEEN_APPLIES: Duration = Duration::from_secs(30);
/// How long to wait for the guard to start a new host.
pub const NEW_HOST_WAIT: Duration = Duration::from_secs(10);
/// How many backups of the layout Tiddy keeps.
pub const BACKUPS_KEPT: usize = 10;

/// What RustyFiles' grid looks like on one display.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Grid {
    pub columns: u32,
    pub rows: u32,
}

/// A whole number of pixels at `percent` scale, rounded half up, as
/// RustyFiles' `scaled` does.
fn scaled(pixels: u32, percent: u32) -> u32 {
    (pixels * percent + 50) / 100
}

/// RustyFiles' grid for a work area of `width` by `height` real pixels at
/// `percent` scale.
pub fn grid(
    width: u32,
    height: u32,
    icon: u32,
    spacing: Option<(u32, u32, u32)>,
    percent: u32,
) -> Grid {
    let (across, down) = match spacing {
        Some((spacing_icon, x, y)) => (
            (icon + x).saturating_sub(spacing_icon).max(64),
            (icon + y).saturating_sub(spacing_icon).max(64),
        ),
        None => ((icon + 27).max(64), (icon + 27).max(64)),
    };
    let pitch_x = scaled(across, percent).max(1);
    let pitch_y = scaled(down, percent).max(1);
    let extra_row = height % pitch_y >= (pitch_y * 4 / 5).max(scaled(icon, percent));
    Grid {
        columns: width / pitch_x,
        rows: height / pitch_y + u32::from(extra_row),
    }
}

/// The name of a display mode, such as `1920x1440@100`.
pub fn mode_key(width: u32, height: u32, percent: u32) -> String {
    format!("{width}x{height}@{percent}")
}

/// What an item's key stands for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    /// A file in the owner's Desktop folder, by lower-case name.
    User(String),
    /// A file in the Public Desktop folder, by lower-case name.
    Public(String),
    /// A shell item such as the Recycle Bin, by its parsing name.
    Shell(String),
    /// A key this module does not know.
    Unknown,
}

/// Reads an item's key.
pub fn item(key: &str) -> Item {
    if let Some(name) = key.strip_prefix("u:") {
        Item::User(name.to_owned())
    } else if let Some(name) = key.strip_prefix("p:") {
        Item::Public(name.to_owned())
    } else if key.starts_with("::{") {
        Item::Shell(key.to_owned())
    } else {
        Item::Unknown
    }
}

/// The key RustyFiles gives a file in the owner's (`public` false) or the
/// Public Desktop folder.
pub fn file_key(public: bool, file_name: &str) -> String {
    format!(
        "{}:{}",
        if public { "p" } else { "u" },
        file_name.to_lowercase()
    )
}

/// The name of a shell item RustyFiles can show on the desktop.
pub fn shell_item_name(key: &str) -> &'static str {
    match key.to_uppercase().as_str() {
        "::{645FF040-5081-101B-9F08-00AA002F954E}" => "Recycle Bin",
        "::{20D04FE0-3AEA-1069-A2D8-08002B30309D}" => "This PC",
        "::{59031A47-3F72-44A7-89C5-5595FE6B30EE}" => "User Files",
        "::{F02C1A0D-BE21-4350-88B0-7367FC96EF3C}" => "Network",
        "::{5399E694-6CE5-4D6C-8FCE-1D8870FDCBA0}" => "Control Panel",
        _ => "Shell item",
    }
}

/// Why a layout cannot be used.
pub fn version_refusal(version: Option<u64>) -> Option<String> {
    match version {
        Some(VERSION) => None,
        Some(other) => Some(format!(
            "RustyFiles' desktop layout is version {other}, which Tidy does not read yet."
        )),
        None => Some("RustyFiles' desktop layout has no version, so Tidy leaves it alone.".into()),
    }
}

/// RustyFiles' layout file, held as JSON so that everything Tiddy does not
/// change is written back as it was.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    root: Map<String, Value>,
}

impl Layout {
    /// Reads the file's text. Refuses a version other than 1.
    pub fn parse(text: &str) -> Result<Self, String> {
        let root = match serde_json::from_str::<Value>(text) {
            Ok(Value::Object(root)) => root,
            _ => return Err("RustyFiles' desktop layout could not be read.".into()),
        };
        let layout = Self { root };
        match version_refusal(layout.version()) {
            Some(refusal) => Err(refusal),
            None => Ok(layout),
        }
    }

    /// The file's version.
    pub fn version(&self) -> Option<u64> {
        self.root.get("version").and_then(Value::as_u64)
    }

    /// Whether RustyFiles arranges the icons itself.
    pub fn auto_arrange(&self) -> bool {
        self.root
            .get("auto_arrange")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    /// The icon size at 100 %.
    pub fn icon_size(&self) -> u32 {
        self.root
            .get("icon_size")
            .and_then(Value::as_u64)
            .map_or(48, |size| size as u32)
    }

    /// The grid spacing as `(icon, x, y)`, when the file has one.
    pub fn spacing(&self) -> Option<(u32, u32, u32)> {
        let spacing = self.root.get("spacing")?.as_object()?;
        let field = |name: &str| spacing.get(name)?.as_u64().map(|value| value as u32);
        Some((field("icon")?, field("x")?, field("y")?))
    }

    /// The grid for a work area of `width` by `height` at `percent`.
    pub fn grid(&self, width: u32, height: u32, percent: u32) -> Grid {
        grid(width, height, self.icon_size(), self.spacing(), percent)
    }

    /// Whether the file has a layout for this display and mode.
    pub fn has_entry(&self, display: &str, mode: &str) -> bool {
        self.entry(display, mode).is_some()
    }

    fn entry(&self, display: &str, mode: &str) -> Option<&Map<String, Value>> {
        self.root
            .get("layouts")?
            .get(display)?
            .get(mode)?
            .get("items")?
            .as_object()
    }

    /// Every item of a display and mode with its cell.
    pub fn cells(&self, display: &str, mode: &str) -> Vec<(String, (u32, u32))> {
        let Some(items) = self.entry(display, mode) else {
            return Vec::new();
        };
        items
            .iter()
            .filter_map(|(key, slot)| {
                let col = slot.get("col")?.as_u64()? as u32;
                let row = slot.get("row")?.as_u64()? as u32;
                Some((key.clone(), (col, row)))
            })
            .collect()
    }

    /// Puts items in cells on one display and mode, as RustyFiles does
    /// when an icon is moved: the offsets inside the cell become zero and
    /// the item gets the next value of the placement counter. Every other
    /// field, item, mode and display is left as it was.
    pub fn place(&mut self, display: &str, mode: &str, cells: &[(String, (u32, u32))]) {
        let mut clock = self.root.get("clock").and_then(Value::as_u64).unwrap_or(0);
        let Some(items) = self
            .root
            .get_mut("layouts")
            .and_then(|layouts| layouts.get_mut(display))
            .and_then(|modes| modes.get_mut(mode))
            .and_then(Value::as_object_mut)
            .map(|entry| {
                entry
                    .entry("items")
                    .or_insert_with(|| Value::Object(Map::new()))
            })
            .and_then(Value::as_object_mut)
        else {
            return;
        };
        for (key, (col, row)) in cells {
            clock += 1;
            let slot = items
                .entry(key.clone())
                .or_insert_with(|| Value::Object(Map::new()));
            if let Some(slot) = slot.as_object_mut() {
                slot.insert("col".into(), Value::from(*col));
                slot.insert("row".into(), Value::from(*row));
                slot.insert("dx".into(), Value::from(0));
                slot.insert("dy".into(), Value::from(0));
                slot.insert("at".into(), Value::from(clock));
            }
        }
        self.root.insert("clock".into(), Value::from(clock));
    }

    /// Gives the items on one display and mode the places they have in
    /// `old`, and returns their cells. Items that have appeared since keep
    /// theirs, items that have gone stay gone, and every other display, mode
    /// and setting is left as it is.
    fn take_places(&mut self, old: &Self, display: &str, mode: &str) -> Vec<(String, (u32, u32))> {
        let (Some(places), Some(items)) = (
            old.entry(display, mode),
            self.root
                .get_mut("layouts")
                .and_then(|layouts| layouts.get_mut(display))
                .and_then(|modes| modes.get_mut(mode))
                .and_then(|entry| entry.get_mut("items"))
                .and_then(Value::as_object_mut),
        ) else {
            return Vec::new();
        };
        for (key, slot) in items.iter_mut() {
            if let Some(place) = places.get(key) {
                *slot = place.clone();
            }
        }
        let mut cells = old.cells(display, mode);
        cells.retain(|(key, _)| items.contains_key(key));
        cells
    }

    /// The file's text, laid out the way RustyFiles writes it.
    pub fn text(&self) -> String {
        serde_json::to_string_pretty(&self.root).unwrap_or_default()
    }
}

/// Items by key, each with its column and row.
pub type Cells = Vec<(String, (u32, u32))>;

/// Whether every item of `wanted` on this display and mode is in the same
/// cell in `found`: RustyFiles kept the layout Tiddy wrote.
pub fn cells_kept(wanted: &Layout, found: &str, display: &str, mode: &str) -> bool {
    placed_kept(&wanted.cells(display, mode), found, display, mode)
}

/// Whether the items of `placed` are still in those cells in `found`. Items
/// Tiddy did not place do not count: RustyFiles may drop one whose file has
/// gone.
pub fn placed_kept(
    placed: &[(String, (u32, u32))],
    found: &str,
    display: &str,
    mode: &str,
) -> bool {
    let Ok(found) = Layout::parse(found) else {
        return false;
    };
    let found = found.cells(display, mode);
    placed.iter().all(|cell| found.contains(cell))
}

/// The text that puts the icons of one display and mode back where they are
/// in `old`, changing nothing else in `read`, and the cells it gives them.
pub fn put_back_text(
    read: &str,
    old: &str,
    display: &str,
    mode: &str,
) -> Result<(String, Cells), String> {
    let mut layout = Layout::parse(read)?;
    let old = Layout::parse(old)?;
    if layout.auto_arrange() {
        return Err(
            "RustyFiles is arranging the icons itself. Turn off its Auto arrange first.".into(),
        );
    }
    if !layout.has_entry(display, mode) || !old.has_entry(display, mode) {
        return Err("The earlier layout is for another display or resolution.".into());
    }
    let before = layout.clone();
    let cells = layout.take_places(&old, display, mode);
    // The backup holds every display and mode, and the tidy-up it was made
    // for may have been on another one. It is kept for that one then.
    if layout == before && old.root.get("layouts") != before.root.get("layouts") {
        return Err(
            "The icons are already as they were here. The earlier layout is for another display or resolution."
                .into(),
        );
    }
    Ok((layout.text(), cells))
}

/// One desktop item as Tidy sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Icon {
    pub key: String,
    pub name: String,
    /// Its group, or `None` when the item could not be found, in which
    /// case it stays where it is.
    pub group: Option<Group>,
    /// Its cell now, if it has one.
    pub cell: Option<(u32, u32)>,
}

/// The next free cell in RustyFiles' order, down each column then across,
/// starting at `from` and going round.
fn next_free(
    from: (u32, u32),
    grid: Grid,
    taken: &std::collections::HashSet<(u32, u32)>,
) -> Option<(u32, u32)> {
    let total = grid.columns * grid.rows;
    if total == 0 {
        return None;
    }
    let start = from.0.min(grid.columns - 1) * grid.rows + from.1.min(grid.rows - 1);
    (0..total)
        .map(|step| (start + step) % total)
        .map(|index| (index / grid.rows, index % grid.rows))
        .find(|cell| !taken.contains(cell))
}

/// Works out the tidy layout: the same groups and order as on Explorer's
/// desktop, on RustyFiles' grid. Items that could not be found keep their
/// cells, and no two items share one. Returns the cells of the items that
/// were arranged; anything that does not fit is left out and so keeps its
/// cell.
pub fn arrange(icons: &[Icon], grid: Grid) -> Vec<(String, (u32, u32))> {
    use std::collections::HashSet;
    let inside = |cell: &(u32, u32)| cell.0 < grid.columns && cell.1 < grid.rows;
    let mut taken: HashSet<(u32, u32)> = icons
        .iter()
        .filter(|icon| icon.group.is_none())
        .filter_map(|icon| icon.cell)
        .filter(inside)
        .collect();
    let wanted: Vec<layout::Icon> = icons
        .iter()
        .filter_map(|icon| {
            Some(layout::Icon {
                id: icon.key.clone(),
                name: icon.name.clone(),
                group: icon.group?,
            })
        })
        .collect();
    let planned = layout::plan(
        &wanted,
        &layout::GridSpec::new(grid.columns as usize, grid.rows as usize),
    );
    let mut cells = Vec::new();
    let mut place = |key: &str, from: (u32, u32), taken: &mut HashSet<(u32, u32)>| {
        let cell = if inside(&from) && !taken.contains(&from) {
            Some(from)
        } else {
            next_free(from, grid, taken)
        };
        if let Some(cell) = cell {
            taken.insert(cell);
            cells.push((key.to_owned(), cell));
        }
    };
    for (key, (col, row)) in &planned {
        place(key, (*col as u32, *row as u32), &mut taken);
    }
    // Items the plan had no room for go to the first free cells.
    for icon in &wanted {
        if !planned.iter().any(|(key, _)| *key == icon.id) {
            place(&icon.id, (0, 0), &mut taken);
        }
    }
    cells
}

/// The backups to delete so that only the newest `keep` remain. Backups are
/// named `layout-<milliseconds>.json`.
pub fn stale_backups(names: &[String], keep: usize) -> Vec<String> {
    let mut dated: Vec<(u128, &String)> = names
        .iter()
        .filter_map(|name| {
            let stamp = name.strip_prefix("layout-")?.strip_suffix(".json")?;
            Some((stamp.parse().ok()?, name))
        })
        .collect();
    dated.sort();
    let excess = dated.len().saturating_sub(keep);
    dated
        .into_iter()
        .take(excess)
        .map(|(_, name)| name.clone())
        .collect()
}

/// The newest backup's name.
pub fn newest_backup(names: &[String]) -> Option<String> {
    names
        .iter()
        .filter_map(|name| {
            let stamp: u128 = name
                .strip_prefix("layout-")?
                .strip_suffix(".json")?
                .parse()
                .ok()?;
            Some((stamp, name))
        })
        .max()
        .map(|(_, name)| name.clone())
}

// ----- applying a layout -------------------------------------------------------

/// RustyFiles' shell host as found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Host {
    pub id: u32,
    /// The host's program, `rustyfiles.exe`.
    pub program: PathBuf,
    /// How long it has been running.
    pub uptime: Duration,
}

/// What applying a layout needs from the PC. The real one touches the file
/// and the host; tests use a fake.
pub trait Shell {
    /// A full-screen program is in front.
    fn game_in_front(&self) -> bool;
    /// RustyFiles' shell host, identified exactly, or why not.
    fn host(&self) -> Result<Host, String>;
    /// The layout file's text.
    fn read(&self) -> Result<String, String>;
    /// Keeps a copy of `text` in Tiddy's own folder, with the newest ten,
    /// and returns the copy's name.
    fn backup(&self, text: &str) -> Result<String, String>;
    /// Deletes a copy that is not needed after all.
    fn discard(&self, name: &str);
    /// Writes the layout file in one step.
    fn write(&self, text: &str) -> Result<(), String>;
    /// Gets what [`Self::start_guard`] needs from the host while it is still
    /// running.
    fn prepare_guard(&self, host: &Host);
    /// Ends the host with the restart code.
    fn restart(&self, host: &Host) -> Result<(), String>;
    /// Waits for a host other than `old`. False if none came.
    fn wait_for_new_host(&self, old: &Host) -> bool;
    /// Starts RustyFiles' guard from beside `old`'s program, as the owner.
    fn start_guard(&self, old: &Host) -> Result<(), String>;
    /// Gives the new host a moment to read and settle the layout.
    fn settle(&self);
}

/// Why nothing is applied now, if anything stops it. Checked in this order.
pub fn refusal(
    game_in_front: bool,
    since_last_apply: Option<Duration>,
    host: &Result<Host, String>,
) -> Option<String> {
    if game_in_front {
        return Some("Tidy will not restart the desktop over a game.".into());
    }
    if since_last_apply.is_some_and(|since| since < MIN_BETWEEN_APPLIES) {
        return Some("Tidy changed the desktop moments ago. Try again in half a minute.".into());
    }
    match host {
        Err(reason) => Some(reason.clone()),
        Ok(host) if host.uptime < MIN_HOST_UPTIME => {
            Some("RustyFiles' desktop has only just started. Try again in a few seconds.".into())
        }
        Ok(_) => None,
    }
}

/// What came of applying a layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Applied {
    /// RustyFiles restarted with the new layout.
    Done,
    /// It worked, but the guard did not start a new host by itself, so
    /// Tiddy started the guard.
    DoneAfterStartingGuard,
}

/// Applies `new` in place of `read`, the text the plan was made from:
/// checks, backs up the file, writes the new one, restarts RustyFiles'
/// desktop and checks that the new layout was kept. `kept` says whether a
/// re-read file still has it. `wrote` is called once the file has been
/// written, so the caller can note the time. If RustyFiles could not be
/// restarted, the file is put back as it was, so that the new layout does not
/// turn up at some later start after a failure was reported.
pub fn apply(
    shell: &dyn Shell,
    read: &str,
    new: &str,
    since_last_apply: Option<Duration>,
    kept: &dyn Fn(&str) -> bool,
    wrote: &mut dyn FnMut(),
) -> Result<Applied, String> {
    let host = shell.host();
    if let Some(reason) = refusal(shell.game_in_front(), since_last_apply, &host) {
        return Err(reason);
    }
    let host = host?;
    if shell.read()? != read {
        return Err(
            "The desktop layout changed while Tidy was working, so nothing was changed.".into(),
        );
    }
    let backup = shell.backup(read)?;
    if let Err(error) = shell.write(new) {
        shell.discard(&backup);
        return Err(error);
    }
    wrote();
    shell.prepare_guard(&host);
    let restarted = shell.restart(&host).and_then(|()| {
        if shell.wait_for_new_host(&host) {
            return Ok(Applied::Done);
        }
        shell.start_guard(&host).map_err(|error| {
            format!("RustyFiles' desktop did not come back, and starting it failed: {error}")
        })?;
        Ok(Applied::DoneAfterStartingGuard)
    });
    let applied = match restarted {
        Ok(applied) => applied,
        Err(error) => {
            // Anything else in the file by now was put there by RustyFiles,
            // which may have made it from the new layout. The backup goes
            // only if the file is as it was.
            let now = shell.read().unwrap_or_default();
            if now == read || (now == new && shell.write(read).is_ok()) {
                shell.discard(&backup);
            }
            return Err(error);
        }
    };
    shell.settle();
    let now = shell.read()?;
    if kept(&now) {
        Ok(applied)
    } else {
        Err("RustyFiles replaced the new layout with its own, so it was left that way.".into())
    }
}

// ----- the real PC -----------------------------------------------------------

/// The layout file's path.
pub fn layout_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|folder| {
        PathBuf::from(folder)
            .join("rustyfiles")
            .join("desktop-layout.json")
    })
}

/// When Tiddy last wrote the layout file.
static LAST_APPLY: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

/// How long ago Tiddy last wrote the layout file.
pub fn since_last_apply() -> Option<Duration> {
    LAST_APPLY
        .lock()
        .ok()
        .and_then(|last| last.map(|at| at.elapsed()))
}

/// Notes that Tiddy has just written the layout file.
pub fn note_apply() {
    if let Ok(mut last) = LAST_APPLY.lock() {
        *last = Some(std::time::Instant::now());
    }
}

/// The primary display as RustyFiles names it, its mode and its work area
/// in real pixels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Display {
    pub key: String,
    pub mode: String,
    pub width: u32,
    pub height: u32,
    pub percent: u32,
}

/// Reads the primary display. Tiddy measures in real pixels throughout
/// (see `main`), so the sizes are not scaled.
pub fn primary_display() -> Option<Display> {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{
        DISPLAY_DEVICEW, EnumDisplayDevicesW, GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY,
        MONITORINFO, MONITORINFOEXW, MonitorFromPoint,
    };
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    use windows::core::PCWSTR;
    const EDD_GET_DEVICE_INTERFACE_NAME: u32 = 1;
    // SAFETY: every structure is local, carries its own size where the
    // call asks for it, and is only read after the call succeeded.
    unsafe {
        let monitor = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFOEXW {
            monitorInfo: MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFOEXW>() as u32,
                ..Default::default()
            },
            ..Default::default()
        };
        if !GetMonitorInfoW(monitor, std::ptr::from_mut(&mut info).cast()).as_bool() {
            return None;
        }
        let mut device = DISPLAY_DEVICEW {
            cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };
        if !EnumDisplayDevicesW(
            PCWSTR(info.szDevice.as_ptr()),
            0,
            &mut device,
            EDD_GET_DEVICE_INTERFACE_NAME,
        )
        .as_bool()
        {
            return None;
        }
        let end = device
            .DeviceID
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(device.DeviceID.len());
        let key = String::from_utf16_lossy(&device.DeviceID[..end]);
        let (mut dpi, mut dpi_y) = (96_u32, 96_u32);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y);
        let percent = (dpi * 100 + 48) / 96;
        let whole = info.monitorInfo.rcMonitor;
        let work = info.monitorInfo.rcWork;
        Some(Display {
            key,
            mode: mode_key(
                (whole.right - whole.left) as u32,
                (whole.bottom - whole.top) as u32,
                percent,
            ),
            width: (work.right - work.left).max(0) as u32,
            height: (work.bottom - work.top).max(0) as u32,
            percent,
        })
    }
}

/// The desktop items, from the file's display and mode and from both
/// desktop folders, each classified the way Tidy classifies Explorer's
/// icons.
pub fn icons(layout: &Layout, display: &Display, games: &group::GameIndex) -> Vec<Icon> {
    let mut icons: Vec<Icon> = Vec::new();
    let folders: Vec<(bool, PathBuf)> = crate::apps::desktop_dir()
        .map(|folder| (false, folder))
        .into_iter()
        .chain(
            std::env::var_os("PUBLIC").map(|public| (true, PathBuf::from(public).join("Desktop"))),
        )
        .collect();
    let cells = layout.cells(&display.key, &display.mode);
    let cell_of = |key: &str| {
        cells
            .iter()
            .find(|(found, _)| found == key)
            .map(|(_, cell)| *cell)
    };
    // Every file in either desktop folder.
    for (public, folder) in &folders {
        let Ok(entries) = std::fs::read_dir(folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let file_name = entry.file_name().to_string_lossy().into_owned();
            if file_name.eq_ignore_ascii_case("desktop.ini") {
                continue;
            }
            let key = file_key(*public, &file_name);
            let path = entry.path();
            let info = describe(&path);
            icons.push(Icon {
                cell: cell_of(&key),
                key,
                name: info.name.clone(),
                group: Some(group::classify(&info, games)),
            });
        }
    }
    // Shell items, and anything in the file that is not in the folders.
    for (key, cell) in &cells {
        if icons.iter().any(|icon| icon.key == *key) {
            continue;
        }
        let group = match item(key) {
            Item::Shell(_) => Some(group::classify(
                &IconInfo {
                    name: shell_item_name(key).to_owned(),
                    ..Default::default()
                },
                games,
            )),
            _ => None,
        };
        icons.push(Icon {
            key: key.clone(),
            name: match item(key) {
                Item::Shell(_) => shell_item_name(key).to_owned(),
                _ => key.clone(),
            },
            group,
            cell: Some(*cell),
        });
    }
    icons
}

/// What a desktop file is, with the name shown under it: shortcuts and
/// internet shortcuts without their extension, as on Explorer's desktop.
fn describe(path: &Path) -> IconInfo {
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let extension = path
        .extension()
        .map(|ext| ext.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let name = if matches!(extension.as_str(), "lnk" | "url") {
        path.file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or(file_name)
    } else {
        file_name
    };
    super::view::describe(&path.to_string_lossy(), name)
}

/// The tidy-up worked out for RustyFiles' desktop, not yet applied.
#[derive(Debug, Clone)]
pub struct Planned {
    pub display: Display,
    /// The file's text the plan was made from.
    pub read: String,
    /// The new layout.
    pub layout: Layout,
    /// The items it places, with their cells.
    pub cells: Vec<(String, (u32, u32))>,
    /// Each item with its group, when known.
    pub icons: Vec<Icon>,
}

impl Planned {
    /// A line such as "42 icons: 9 games, 26 apps, 2 folders, 5 other".
    pub fn summary(&self) -> String {
        let parts: Vec<String> = Group::ALL
            .iter()
            .filter_map(|group| {
                let count = self
                    .icons
                    .iter()
                    .filter(|icon| icon.group == Some(*group))
                    .count();
                (count > 0).then(|| format!("{count} {}", group.noun()))
            })
            .collect();
        format!("{} icons: {}", self.icons.len(), parts.join(", "))
    }
}

/// Reads RustyFiles' layout and works out the tidy one. Changes nothing.
pub fn plan(games: &group::GameIndex) -> Result<Planned, String> {
    let path = layout_path().ok_or("RustyFiles' layout file could not be found.")?;
    let read = std::fs::read_to_string(&path)
        .map_err(|_| "RustyFiles' layout file could not be read.".to_owned())?;
    let layout = Layout::parse(&read)?;
    if layout.auto_arrange() {
        return Err(
            "RustyFiles is arranging the icons itself. Turn off its Auto arrange first.".into(),
        );
    }
    let display = primary_display().ok_or("The main display could not be read.")?;
    if !layout.has_entry(&display.key, &display.mode) {
        return Err("RustyFiles has no layout for this display yet.".into());
    }
    let icons = icons(&layout, &display, games);
    let grid = layout.grid(display.width, display.height, display.percent);
    let cells = arrange(&icons, grid);
    let mut new = layout.clone();
    new.place(&display.key, &display.mode, &cells);
    Ok(Planned {
        display,
        read,
        layout: new,
        cells,
        icons,
    })
}

/// The folder in Tiddy's data folder that holds the layout backups.
pub fn backup_folder(data_dir: &Path) -> PathBuf {
    data_dir.join("rustyfiles-layouts")
}

fn backup_names(folder: &Path) -> Vec<String> {
    std::fs::read_dir(folder)
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default()
}

/// The newest backup Tidy took, if any.
pub fn newest_backup_in(data_dir: &Path) -> Option<PathBuf> {
    let folder = backup_folder(data_dir);
    newest_backup(&backup_names(&folder)).map(|name| folder.join(name))
}

/// The real PC.
pub struct Live {
    pub layout: PathBuf,
    pub backups: PathBuf,
    /// The ordinary rights of the host, copied before it was ended. Only
    /// used when Tiddy has administrator rights.
    token: std::cell::RefCell<Option<crate::as_user::Owned>>,
}

impl Live {
    fn new(data_dir: &Path) -> Result<Self, String> {
        Ok(Self {
            layout: layout_path().ok_or("RustyFiles' layout file could not be found.")?,
            backups: backup_folder(data_dir),
            token: std::cell::RefCell::new(None),
        })
    }
}

/// Starts `program` with the rights of `token` through a copy of Tiddy, the
/// way [`crate::as_user::open`] does with a token of the running shell.
fn open_with_token(token: &crate::as_user::Owned, program: &Path) -> Result<(), String> {
    use crate::as_user;
    let tiddy = std::env::current_exe()
        .map_err(|error| format!("Tiddy's own program could not be found: {error}"))?;
    let target = program.to_string_lossy();
    let line = as_user::command_line(
        &tiddy.to_string_lossy(),
        &as_user::opener_arguments(&target, None, None),
    )
    .ok_or("Tiddy's own path could not be used.")?;
    let started = as_user::start_with_token(token.0, &tiddy, &line)?;
    as_user::check_and_resume(&started)?;
    as_user::opener_outcome(as_user::exit_code(started.process.0, NEW_HOST_WAIT))
}

/// A process's program path, read through a handle.
pub(crate) fn program_of(process: windows::Win32::Foundation::HANDLE) -> Option<PathBuf> {
    use windows::Win32::System::Threading::{PROCESS_NAME_WIN32, QueryFullProcessImageNameW};
    use windows::core::PWSTR;
    let mut buffer = [0_u16; 1024];
    let mut length = buffer.len() as u32;
    // SAFETY: the name is written into a local buffer whose length is
    // passed in.
    unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut length,
        )
        .ok()?;
    }
    Some(PathBuf::from(String::from_utf16_lossy(
        &buffer[..length as usize],
    )))
}

/// When a process started, in Windows file time.
fn start_time(process: windows::Win32::Foundation::HANDLE) -> Option<u64> {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::GetProcessTimes;
    let (mut created, mut exited, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    // SAFETY: the handle is live and every time is a local.
    unsafe { GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user) }.ok()?;
    Some(u64::from(created.dwHighDateTime) << 32 | u64::from(created.dwLowDateTime))
}

/// Now in Windows file time.
fn now_file_time() -> u64 {
    // SAFETY: the call has no preconditions.
    let now = unsafe { windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime() };
    u64::from(now.dwHighDateTime) << 32 | u64::from(now.dwLowDateTime)
}

/// A process's command line, read with `NtQueryInformationProcess`, which
/// needs only the right to query limited information.
fn command_line_of(process: windows::Win32::Foundation::HANDLE) -> Option<String> {
    #[repr(C)]
    struct UnicodeString {
        length: u16,
        maximum: u16,
        buffer: *const u16,
    }
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtQueryInformationProcess(
            process: windows::Win32::Foundation::HANDLE,
            class: u32,
            information: *mut core::ffi::c_void,
            length: u32,
            returned: *mut u32,
        ) -> i32;
    }
    /// `ProcessCommandLineInformation`.
    const COMMAND_LINE: u32 = 60;
    let mut buffer = vec![0_u64; 1024];
    let mut returned = 0_u32;
    // SAFETY: the buffer is writable for the length given and aligned for
    // the string header Windows puts at its start; the text it points to
    // lies inside the same buffer.
    unsafe {
        let status = NtQueryInformationProcess(
            process,
            COMMAND_LINE,
            buffer.as_mut_ptr().cast(),
            (buffer.len() * 8) as u32,
            &mut returned,
        );
        if status < 0 {
            return None;
        }
        let header = &*buffer.as_ptr().cast::<UnicodeString>();
        if header.buffer.is_null() {
            return None;
        }
        let text = std::slice::from_raw_parts(header.buffer, usize::from(header.length) / 2);
        Some(String::from_utf16_lossy(text))
    }
}

/// Whether a command line holds `--shell` as a word of its own.
pub fn is_shell_host_command(line: &str) -> bool {
    line.split_whitespace().any(|word| word == "--shell")
}

/// Whether the process names identify RustyFiles' shell host under its
/// guard.
pub fn is_rustyfiles_host(program: &str, command: &str, parent: Option<&str>) -> bool {
    program.eq_ignore_ascii_case("rustyfiles.exe")
        && is_shell_host_command(command)
        && parent.is_some_and(|parent| parent.eq_ignore_ascii_case("rustyfiles-shellguard.exe"))
}

/// Finds RustyFiles' shell host: the program behind the taskbar or the
/// shell window, which must be `rustyfiles.exe` started with `--shell` by
/// `rustyfiles-shellguard.exe`.
pub fn find_host() -> Result<Host, String> {
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    let processes = crate::trimmer::windows::process_list().unwrap_or_default();
    for id in crate::as_user::shell_processes() {
        // SAFETY: the handle is owned by `Owned` and closed.
        let Ok(process) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id) })
        else {
            continue;
        };
        let process = crate::as_user::Owned(process);
        let Some(program) = program_of(process.0) else {
            continue;
        };
        let name = program
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let command = command_line_of(process.0).unwrap_or_default();
        let parent = processes
            .iter()
            .find(|found| found.id == id)
            .and_then(|found| processes.iter().find(|parent| parent.id == found.parent))
            .map(|parent| parent.name.as_str());
        if !is_rustyfiles_host(&name, &command, parent) {
            continue;
        }
        let started = start_time(process.0).ok_or("RustyFiles' desktop could not be checked.")?;
        let uptime = Duration::from_micros(now_file_time().saturating_sub(started) / 10);
        return Ok(Host {
            id,
            program,
            uptime,
        });
    }
    Err("RustyFiles' desktop host could not be identified, so Tidy leaves it alone.".into())
}

/// Whether RustyFiles' shell host is running, for choosing the backend.
pub fn host_running() -> bool {
    find_host().is_ok()
}

impl Shell for Live {
    fn game_in_front(&self) -> bool {
        crate::pill::fullscreen::full_screen_in_front()
    }

    fn host(&self) -> Result<Host, String> {
        find_host()
    }

    fn read(&self) -> Result<String, String> {
        std::fs::read_to_string(&self.layout)
            .map_err(|_| "RustyFiles' layout file could not be read.".to_owned())
    }

    fn backup(&self, text: &str) -> Result<String, String> {
        std::fs::create_dir_all(&self.backups).map_err(|error| error.to_string())?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|since| since.as_millis())
            .unwrap_or(0);
        let made = format!("layout-{stamp}.json");
        std::fs::write(self.backups.join(&made), text)
            .map_err(|error| format!("The layout could not be backed up: {error}"))?;
        for name in stale_backups(&backup_names(&self.backups), BACKUPS_KEPT) {
            let _ = std::fs::remove_file(self.backups.join(name));
        }
        Ok(made)
    }

    fn discard(&self, name: &str) {
        let _ = std::fs::remove_file(self.backups.join(name));
    }

    fn write(&self, text: &str) -> Result<(), String> {
        use std::io::Write;
        let folder = self
            .layout
            .parent()
            .ok_or("RustyFiles' folder is missing.")?;
        let temporary = folder.join(format!(
            "desktop-layout.json.tiddy-{}.tmp",
            std::process::id()
        ));
        let written = std::fs::File::create(&temporary).and_then(|mut file| {
            file.write_all(text.as_bytes())?;
            file.sync_all()
        });
        if let Err(error) = written.and_then(|()| std::fs::rename(&temporary, &self.layout)) {
            let _ = std::fs::remove_file(&temporary);
            return Err(format!("The new layout could not be written: {error}"));
        }
        Ok(())
    }

    fn prepare_guard(&self, _host: &Host) {
        // The guard must get the owner's ordinary rights, and with
        // administrator rights those can only be copied from the shell. Once
        // the host has ended there is no shell to copy them from.
        if crate::trimmer::windows::is_elevated() {
            *self.token.borrow_mut() = crate::as_user::checked_shell_token().ok();
        }
    }

    fn restart(&self, host: &Host) -> Result<(), String> {
        use windows::Win32::System::Threading::{
            OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, TerminateProcess,
        };
        // SAFETY: the handle is owned by `Owned` and closed. The process is
        // checked to be the same program before it is ended.
        unsafe {
            let process = crate::as_user::Owned(
                OpenProcess(
                    PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION,
                    false,
                    host.id,
                )
                .map_err(|error| format!("RustyFiles' desktop could not be restarted: {error}"))?,
            );
            if program_of(process.0).as_deref() != Some(host.program.as_path()) {
                return Err("RustyFiles' desktop changed before it could be restarted.".into());
            }
            TerminateProcess(process.0, EXIT_RESTART)
                .map_err(|error| format!("RustyFiles' desktop could not be restarted: {error}"))
        }
    }

    fn wait_for_new_host(&self, old: &Host) -> bool {
        let start = std::time::Instant::now();
        while start.elapsed() < NEW_HOST_WAIT {
            if find_host().is_ok_and(|host| host.id != old.id) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        false
    }

    fn start_guard(&self, old: &Host) -> Result<(), String> {
        let guard = old.program.with_file_name("rustyfiles-shellguard.exe");
        if !guard.is_file() {
            return Err("RustyFiles' guard was not found beside it.".into());
        }
        match self.token.borrow().as_ref() {
            Some(token) => open_with_token(token, &guard),
            None => crate::launch::open_as_user(guard.as_os_str()),
        }
    }

    fn settle(&self) {
        std::thread::sleep(Duration::from_secs(2));
    }
}

/// Applies a planned tidy-up to the real desktop.
pub fn apply_planned(planned: &Planned, data_dir: &Path) -> Result<Applied, String> {
    let live = Live::new(data_dir)?;
    let display = &planned.display;
    apply(
        &live,
        &planned.read,
        &planned.layout.text(),
        since_last_apply(),
        &|now| placed_kept(&planned.cells, now, &display.key, &display.mode),
        &mut note_apply,
    )
}

/// The name of the copy of what the last Put back replaced. It is not one of
/// the backups Put back goes to.
const BEFORE_PUT_BACK: &str = "before-put-back.json";

/// Puts the icons of the main display back where they were in the newest
/// layout Tidy backed up, the same way.
pub fn put_back(data_dir: &Path) -> Result<Applied, String> {
    let live = Live::new(data_dir)?;
    let backup = newest_backup_in(data_dir).ok_or("Tidy has no earlier layout to put back.")?;
    let old = std::fs::read_to_string(&backup)
        .map_err(|_| "The earlier layout could not be read.".to_owned())?;
    let display = primary_display().ok_or("The main display could not be read.")?;
    let read = live.read()?;
    let (new, cells) = put_back_text(&read, &old, &display.key, &display.mode)?;
    let result = apply(
        &live,
        &read,
        &new,
        since_last_apply(),
        &|now| placed_kept(&cells, now, &display.key, &display.mode),
        &mut note_apply,
    );
    sort_backups(data_dir, &backup, result.is_ok());
    result
}

/// After a Put back of `chosen`: the backup taken just now holds the tidy
/// layout that was replaced, which the next Put back must not go to, so it is
/// kept under another name. `chosen` has done its work if the icons went
/// back, and the next Put back goes to the one before it.
fn sort_backups(data_dir: &Path, chosen: &Path, put_back: bool) {
    if let Some(newest) = newest_backup_in(data_dir).filter(|newest| newest != chosen) {
        let _ = std::fs::rename(&newest, newest.with_file_name(BEFORE_PUT_BACK));
    }
    if put_back {
        let _ = std::fs::remove_file(chosen);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// Written by RustyFiles, with made-up names.
    const REAL: &str = include_str!("fixtures/rustyfiles-layout.json");
    const MAIN: &str =
        r"\\?\DISPLAY#MON0001#1&1a2b3c4&0&UID1#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}";
    const SIDE: &str =
        r"\\?\DISPLAY#MON0002#1&1a2b3c4&0&UID2#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}";

    /// A layout with fields Tiddy does not know, two displays, a second
    /// mode, a shell item and an item no folder holds.
    const MADE: &str = r#"{
      "version": 1,
      "icon_size": 48,
      "auto_arrange": false,
      "align_to_grid": true,
      "future_setting": {"kept": [1, 2, 3]},
      "clock": 10,
      "spacing": {"icon": 48, "x": 76, "y": 98},
      "layouts": {
        "A": {
          "1000x500@100": {
            "items": {
              "::{645FF040-5081-101B-9F08-00AA002F954E}": {"col": 0, "row": 0, "dx": 0, "dy": 0, "at": 1},
              "u:game.lnk": {"col": 3, "row": 1, "dx": 5, "dy": 7, "at": 2, "extra": true},
              "u:gone.lnk": {"col": 0, "row": 1, "dx": 0, "dy": 0, "at": 3}
            },
            "removed": {"u:old.txt": {"col": 1, "row": 1, "dx": 0, "dy": 0, "at": 4, "gone_ms": 5}}
          },
          "1280x720@125": {"items": {"u:game.lnk": {"col": 9, "row": 9, "dx": 0, "dy": 0, "at": 6}}, "removed": {}}
        },
        "B": {"1920x1080@100": {"items": {"u:game.lnk": {"col": 2, "row": 2, "dx": 0, "dy": 0, "at": 7}}, "removed": {}}}
      }
    }"#;

    #[test]
    fn the_grid_follows_rustyfiles_rules() {
        // 76 by 98 cells: 1920 / 76 = 25 columns; 1392 / 98 = 14 rest 20.
        assert_eq!(
            grid(1920, 1392, 48, Some((48, 76, 98)), 100),
            Grid {
                columns: 25,
                rows: 14
            }
        );
        // A rest of 80 pixels is at least 4/5 of a 98-pixel row: one more row.
        assert_eq!(
            grid(1920, 98 * 14 + 80, 48, Some((48, 76, 98)), 100).rows,
            15
        );
        // Without spacing the cells are 75 square, at 150 % 113 (rounded).
        assert_eq!(
            grid(1130, 1130, 48, None, 150),
            Grid {
                columns: 10,
                rows: 10
            }
        );
        // Never smaller than 64 pixels.
        assert_eq!(
            grid(640, 640, 32, Some((48, 40, 40)), 100),
            Grid {
                columns: 10,
                rows: 10
            }
        );
        assert_eq!(mode_key(1920, 1440, 100), "1920x1440@100");
    }

    #[test]
    fn keys_are_read_as_rustyfiles_writes_them() {
        assert_eq!(item("u:game.lnk"), Item::User("game.lnk".into()));
        assert_eq!(item("p:brave.lnk"), Item::Public("brave.lnk".into()));
        assert!(matches!(
            item("::{645FF040-5081-101B-9F08-00AA002F954E}"),
            Item::Shell(_)
        ));
        assert_eq!(item("x:other"), Item::Unknown);
        assert_eq!(file_key(true, "Call of Duty.lnk"), "p:call of duty.lnk");
        assert_eq!(file_key(false, "Notes.TXT"), "u:notes.txt");
        assert_eq!(
            shell_item_name("::{645ff040-5081-101b-9f08-00aa002f954e}"),
            "Recycle Bin"
        );
    }

    #[test]
    fn a_layout_as_rustyfiles_writes_it_reads_and_writes_back_unchanged() {
        let layout = Layout::parse(REAL).unwrap();
        assert_eq!(layout.version(), Some(1));
        assert!(!layout.auto_arrange());
        assert_eq!(layout.spacing(), Some((48, 76, 98)));
        assert_eq!(layout.cells(MAIN, "1920x1440@100").len(), 43);
        assert!(layout.cells(SIDE, "1920x1080@100").is_empty());
        let again = Layout::parse(&layout.text()).unwrap();
        assert_eq!(again, layout);
        let original: Value = serde_json::from_str(REAL).unwrap();
        let written: Value = serde_json::from_str(&layout.text()).unwrap();
        assert_eq!(original, written);
    }

    #[test]
    fn placing_changes_only_the_chosen_display_and_mode() {
        let mut layout = Layout::parse(MADE).unwrap();
        let before: Value = serde_json::from_str(MADE).unwrap();
        layout.place(
            "A",
            "1000x500@100",
            &[("u:game.lnk".into(), (1, 0)), ("u:new.txt".into(), (2, 0))],
        );
        let mut after: Value = serde_json::from_str(&layout.text()).unwrap();
        let slot = &after["layouts"]["A"]["1000x500@100"]["items"]["u:game.lnk"];
        assert_eq!(
            (slot["col"].as_u64(), slot["row"].as_u64()),
            (Some(1), Some(0))
        );
        assert_eq!(
            (slot["dx"].as_i64(), slot["dy"].as_i64()),
            (Some(0), Some(0))
        );
        assert_eq!(slot["at"].as_u64(), Some(11));
        assert_eq!(slot["extra"], Value::Bool(true));
        assert_eq!(
            after["layouts"]["A"]["1000x500@100"]["items"]["u:new.txt"]["at"].as_u64(),
            Some(12)
        );
        assert_eq!(after["clock"].as_u64(), Some(12));
        // Put the changed parts back: the rest must be as it was.
        after["clock"] = before["clock"].clone();
        after["layouts"]["A"]["1000x500@100"]["items"] =
            before["layouts"]["A"]["1000x500@100"]["items"].clone();
        assert_eq!(after, before);
    }

    #[test]
    fn other_versions_and_broken_files_are_refused() {
        assert!(
            Layout::parse(&MADE.replace("\"version\": 1", "\"version\": 2"))
                .unwrap_err()
                .contains("version 2")
        );
        assert!(Layout::parse(&MADE.replace("\"version\": 1,", "")).is_err());
        assert!(Layout::parse("not json").is_err());
        assert!(
            Layout::parse(&MADE.replace("\"auto_arrange\": false", "\"auto_arrange\": true"))
                .unwrap()
                .auto_arrange()
        );
    }

    fn icon(key: &str, group: Option<Group>, cell: Option<(u32, u32)>) -> Icon {
        Icon {
            key: key.into(),
            name: key.into(),
            group,
            cell,
        }
    }

    #[test]
    fn the_arrangement_has_no_collisions_and_stays_inside() {
        let grid = Grid {
            columns: 8,
            rows: 3,
        };
        let mut icons = vec![
            icon("lost", None, Some((0, 0))),
            icon("lost-outside", None, Some((40, 40))),
        ];
        for index in 0..18 {
            let group = [
                Group::Games,
                Group::Apps,
                Group::Links,
                Group::Folders,
                Group::Other,
            ][index % 5];
            icons.push(icon(
                &format!("i{index:02}"),
                Some(group),
                Some((index as u32, 0)),
            ));
        }
        let cells = arrange(&icons, grid);
        let mut seen = std::collections::HashSet::new();
        seen.insert((0, 0));
        for (key, cell) in &cells {
            assert!(
                cell.0 < grid.columns && cell.1 < grid.rows,
                "{key} {cell:?}"
            );
            assert!(seen.insert(*cell), "{key} shares {cell:?}");
            assert_ne!(key, "lost");
        }
        assert_eq!(cells.len(), 18);
    }

    #[test]
    fn a_full_grid_leaves_what_does_not_fit_where_it_was() {
        let grid = Grid {
            columns: 2,
            rows: 2,
        };
        let icons: Vec<Icon> = (0..6)
            .map(|index| icon(&format!("i{index}"), Some(Group::Apps), Some((index, 0))))
            .collect();
        let cells = arrange(&icons, grid);
        assert_eq!(cells.len(), 4);
        let unique: std::collections::HashSet<_> = cells.iter().map(|(_, cell)| *cell).collect();
        assert_eq!(unique.len(), 4);
    }

    #[test]
    fn games_come_first_from_the_left() {
        let grid = Grid {
            columns: 10,
            rows: 4,
        };
        let icons = vec![
            icon("app", Some(Group::Apps), None),
            icon("game", Some(Group::Games), None),
            icon("folder", Some(Group::Folders), None),
        ];
        let cells = arrange(&icons, grid);
        let cell = |key: &str| cells.iter().find(|(found, _)| found == key).unwrap().1;
        assert_eq!(cell("game"), (0, 0));
        assert!(cell("app").0 > 0 && cell("app").0 < 5);
        assert!(cell("folder").0 >= 5);
    }

    #[test]
    fn only_the_newest_ten_backups_are_kept() {
        let names: Vec<String> = (0..13)
            .map(|n| format!("layout-{}.json", 1000 + n))
            .chain(["other.txt".to_owned()])
            .collect();
        let stale = stale_backups(&names, 10);
        assert_eq!(
            stale,
            ["layout-1000.json", "layout-1001.json", "layout-1002.json"]
        );
        assert_eq!(newest_backup(&names).as_deref(), Some("layout-1012.json"));
        assert!(stale_backups(&names[..4], 10).is_empty());
    }

    #[test]
    fn the_host_must_be_rustyfiles_under_its_guard() {
        let command = r#""C:\RF\rustyfiles.exe" --shell --mode shell"#;
        assert!(is_rustyfiles_host(
            "rustyfiles.exe",
            command,
            Some("rustyfiles-shellguard.exe")
        ));
        assert!(is_rustyfiles_host(
            "RustyFiles.exe",
            command,
            Some("RUSTYFILES-SHELLGUARD.EXE")
        ));
        assert!(!is_rustyfiles_host(
            "rustyfiles.exe",
            r#""C:\RF\rustyfiles.exe""#,
            Some("rustyfiles-shellguard.exe")
        ));
        assert!(!is_rustyfiles_host(
            "rustyfiles.exe",
            "rustyfiles.exe --shellish",
            Some("rustyfiles-shellguard.exe")
        ));
        assert!(!is_rustyfiles_host(
            "rustyfiles.exe",
            command,
            Some("explorer.exe")
        ));
        assert!(!is_rustyfiles_host("rustyfiles.exe", command, None));
        assert!(!is_rustyfiles_host(
            "ShellAppRuntime.exe",
            command,
            Some("rustyfiles-shellguard.exe")
        ));
    }

    fn host(seconds: u64) -> Host {
        Host {
            id: 42,
            program: PathBuf::from(r"C:\RF\rustyfiles.exe"),
            uptime: Duration::from_secs(seconds),
        }
    }

    #[test]
    fn every_refusal_is_checked() {
        let ok: Result<Host, String> = Ok(host(60));
        assert_eq!(refusal(false, None, &ok), None);
        assert_eq!(refusal(false, Some(Duration::from_secs(31)), &ok), None);
        assert!(refusal(true, None, &ok).unwrap().contains("over a game"));
        assert!(
            refusal(false, Some(Duration::from_secs(5)), &ok)
                .unwrap()
                .contains("moments ago")
        );
        assert!(
            refusal(false, None, &Ok(host(3)))
                .unwrap()
                .contains("only just started")
        );
        assert_eq!(
            refusal(false, None, &Err("no host".into())).as_deref(),
            Some("no host")
        );
    }

    /// A fake PC that records what was done to it.
    struct Fake {
        file: RefCell<String>,
        steps: RefCell<Vec<String>>,
        host: Result<Host, String>,
        game: bool,
        comes_back: bool,
        /// What RustyFiles writes when it restarts, if anything.
        rewrites_to: Option<String>,
        restart_fails: bool,
        guard_fails: bool,
        backups: RefCell<Vec<String>>,
        /// What starting the guard needs was got while the host was alive.
        prepared: std::cell::Cell<bool>,
        ended: std::cell::Cell<bool>,
    }

    impl Fake {
        fn new(file: &str) -> Self {
            Self {
                file: RefCell::new(file.into()),
                steps: RefCell::new(Vec::new()),
                host: Ok(host(60)),
                game: false,
                comes_back: true,
                rewrites_to: None,
                restart_fails: false,
                guard_fails: false,
                backups: RefCell::default(),
                prepared: std::cell::Cell::new(false),
                ended: std::cell::Cell::new(false),
            }
        }
        fn steps(&self) -> Vec<String> {
            self.steps.borrow().clone()
        }
    }

    impl Shell for Fake {
        fn game_in_front(&self) -> bool {
            self.game
        }
        fn host(&self) -> Result<Host, String> {
            self.host.clone()
        }
        fn read(&self) -> Result<String, String> {
            Ok(self.file.borrow().clone())
        }
        fn backup(&self, text: &str) -> Result<String, String> {
            self.steps
                .borrow_mut()
                .push(format!("backup {}", text.len()));
            self.backups.borrow_mut().push("copy".into());
            Ok("copy".into())
        }
        fn discard(&self, name: &str) {
            self.backups.borrow_mut().retain(|kept| kept != name);
        }
        fn write(&self, text: &str) -> Result<(), String> {
            self.steps.borrow_mut().push("write".into());
            *self.file.borrow_mut() = text.into();
            Ok(())
        }
        fn prepare_guard(&self, _host: &Host) {
            self.prepared.set(!self.ended.get());
        }
        fn restart(&self, host: &Host) -> Result<(), String> {
            self.steps
                .borrow_mut()
                .push(format!("end {} with {EXIT_RESTART}", host.id));
            if self.restart_fails {
                return Err("RustyFiles' desktop could not be restarted".into());
            }
            self.ended.set(true);
            if let Some(text) = &self.rewrites_to {
                *self.file.borrow_mut() = text.clone();
            }
            Ok(())
        }
        fn wait_for_new_host(&self, _old: &Host) -> bool {
            self.steps.borrow_mut().push("wait".into());
            self.comes_back
        }
        fn start_guard(&self, _old: &Host) -> Result<(), String> {
            self.steps.borrow_mut().push("start guard".into());
            if self.prepared.get() && !self.guard_fails {
                Ok(())
            } else {
                Err("no shell is running to start it from".into())
            }
        }
        fn settle(&self) {
            self.steps.borrow_mut().push("settle".into());
        }
    }

    fn run(
        fake: &Fake,
        read: &str,
        new: &str,
        since: Option<Duration>,
    ) -> (Result<Applied, String>, bool) {
        let wanted = Layout::parse(new).unwrap();
        let mut wrote = false;
        let result = apply(
            fake,
            read,
            new,
            since,
            &|now| cells_kept(&wanted, now, "A", "1000x500@100"),
            &mut || wrote = true,
        );
        (result, wrote)
    }

    fn tidied() -> String {
        let mut layout = Layout::parse(MADE).unwrap();
        layout.place("A", "1000x500@100", &[("u:game.lnk".into(), (0, 2))]);
        layout.text()
    }

    #[test]
    fn applying_backs_up_writes_restarts_waits_and_checks() {
        let fake = Fake::new(MADE);
        let new = tidied();
        let (result, wrote) = run(&fake, MADE, &new, None);
        assert_eq!(result, Ok(Applied::Done));
        assert!(wrote);
        assert_eq!(
            fake.steps(),
            [
                format!("backup {}", MADE.len()),
                "write".into(),
                "end 42 with 77".into(),
                "wait".into(),
                "settle".into()
            ]
        );
        assert_eq!(*fake.file.borrow(), new);
    }

    #[test]
    fn the_guard_is_started_when_no_host_comes_back() {
        let mut fake = Fake::new(MADE);
        fake.comes_back = false;
        let (result, _) = run(&fake, MADE, &tidied(), None);
        assert_eq!(result, Ok(Applied::DoneAfterStartingGuard));
        assert!(fake.steps().contains(&"start guard".to_owned()));
    }

    #[test]
    fn a_layout_rustyfiles_replaced_is_reported_and_left() {
        let mut fake = Fake::new(MADE);
        fake.rewrites_to = Some(MADE.into());
        let (result, _) = run(&fake, MADE, &tidied(), None);
        assert!(result.unwrap_err().contains("replaced"));
    }

    #[test]
    fn a_layout_that_could_not_be_applied_does_not_turn_up_later() {
        let mut fake = Fake::new(MADE);
        fake.restart_fails = true;
        let (result, _) = run(&fake, MADE, &tidied(), None);
        assert!(result.is_err());
        assert_eq!(*fake.file.borrow(), MADE);
        // A backup left here would be what the next Put back goes to.
        assert!(fake.backups.borrow().is_empty());
    }

    #[test]
    fn the_backup_stays_when_a_late_desktop_kept_the_new_layout() {
        let mut fake = Fake::new(MADE);
        (fake.comes_back, fake.guard_fails) = (false, true);
        fake.rewrites_to = Some(tidied() + " ");
        let (result, _) = run(&fake, MADE, &tidied(), None);
        assert!(result.is_err());
        assert_eq!(*fake.backups.borrow(), ["copy"]);
    }

    #[test]
    fn an_item_rustyfiles_dropped_does_not_make_the_tidy_layout_a_failure() {
        let new = tidied();
        let mut found: Value = serde_json::from_str(&new).unwrap();
        let items = &mut found["layouts"]["A"]["1000x500@100"]["items"];
        items.as_object_mut().unwrap().remove("u:gone.lnk").unwrap();
        let placed = |row| [("u:game.lnk".to_owned(), (0, row))];
        let kept = |row| placed_kept(&placed(row), &found.to_string(), "A", "1000x500@100");
        assert!(kept(2));
        assert!(!kept(1));
    }

    #[test]
    fn putting_back_changes_only_the_icons_of_this_display_and_mode() {
        let mut now: Value = serde_json::from_str(&tidied()).unwrap();
        now["icon_size"] = Value::from(64);
        now["layouts"]["B"]["1920x1080@100"]["items"]["u:game.lnk"]["col"] = Value::from(8);
        now["layouts"]["A"]["1280x720@125"]["items"]["u:game.lnk"]["col"] = Value::from(8);
        let items = now["layouts"]["A"]["1000x500@100"]["items"]
            .as_object_mut()
            .unwrap();
        items.remove("u:gone.lnk");
        items.insert(
            "u:new.txt".into(),
            serde_json::json!({"col": 5, "row": 1, "dx": 0, "dy": 0, "at": 12}),
        );
        let (text, cells) = put_back_text(&now.to_string(), MADE, "A", "1000x500@100").unwrap();
        let old: Value = serde_json::from_str(MADE).unwrap();
        // Only this one place differs from the file as it was before.
        now["layouts"]["A"]["1000x500@100"]["items"]["u:game.lnk"] =
            old["layouts"]["A"]["1000x500@100"]["items"]["u:game.lnk"].clone();
        assert_eq!(serde_json::from_str::<Value>(&text).unwrap(), now);
        assert!(cells.contains(&("u:game.lnk".to_owned(), (3, 1))));
        assert!(!cells.iter().any(|(key, _)| key == "u:gone.lnk"));
        assert!(placed_kept(&cells, &text, "A", "1000x500@100"));
    }

    #[test]
    fn an_earlier_layout_for_another_display_is_kept_for_it() {
        let now = tidied();
        // Tidied on display A, asked for on B, where nothing has changed.
        assert!(put_back_text(&now, MADE, "B", "1920x1080@100").is_err());
        assert!(put_back_text(&now, MADE, "C", "1920x1080@100").is_err());
        assert!(put_back_text(&now, MADE, "A", "1000x500@100").is_ok());
        // A tidy-up that moved nothing can still be undone and left behind.
        assert!(put_back_text(MADE, MADE, "A", "1000x500@100").is_ok());
        let arranged = now.replace("\"auto_arrange\": false", "\"auto_arrange\": true");
        assert!(put_back_text(&arranged, MADE, "A", "1000x500@100").is_err());
    }

    #[test]
    fn what_put_back_replaced_is_kept_but_never_put_back_itself() {
        let dir = tempfile::tempdir().unwrap();
        let folder = backup_folder(dir.path());
        std::fs::create_dir_all(&folder).unwrap();
        let write = |name: &str| std::fs::write(folder.join(name), name).unwrap();
        write("layout-1.json");
        write("layout-2.json");
        let chosen = newest_backup_in(dir.path()).unwrap();
        // It failed before a backup was taken: nothing changes.
        sort_backups(dir.path(), &chosen, false);
        assert_eq!(newest_backup_in(dir.path()), Some(chosen.clone()));
        // It failed after: the same one is tried again.
        write("layout-3.json");
        sort_backups(dir.path(), &chosen, false);
        assert_eq!(newest_backup_in(dir.path()), Some(chosen.clone()));
        write("layout-4.json");
        sort_backups(dir.path(), &chosen, true);
        assert_eq!(
            newest_backup_in(dir.path()),
            Some(folder.join("layout-1.json"))
        );
        let kept = std::fs::read_to_string(folder.join(BEFORE_PUT_BACK)).unwrap();
        assert_eq!(kept, "layout-4.json");
    }

    #[test]
    fn nothing_is_touched_when_a_check_fails() {
        let new = tidied();
        let mut game = Fake::new(MADE);
        game.game = true;
        let mut young = Fake::new(MADE);
        young.host = Ok(host(2));
        let mut missing = Fake::new(MADE);
        missing.host = Err("RustyFiles' desktop host could not be identified".into());
        let changed = Fake::new(&MADE.replace("\"clock\": 10", "\"clock\": 11"));
        for (fake, since) in [
            (&game, None),
            (&young, None),
            (&missing, None),
            (&changed, None),
            (&Fake::new(MADE), Some(Duration::from_secs(1))),
        ] {
            let (result, wrote) = run(fake, MADE, &new, since);
            assert!(result.is_err());
            assert!(!wrote);
            assert!(fake.steps().is_empty(), "{:?}", fake.steps());
            assert_eq!(*fake.file.borrow() == new, false);
        }
    }

    /// Plans a tidy-up of this PC's RustyFiles desktop, reading only.
    /// Run by hand with `--ignored` where RustyFiles is the shell.
    #[test]
    #[ignore]
    fn the_live_layout_can_be_planned() {
        assert!(find_host().is_ok(), "{:?}", find_host());
        let planned = plan(&group::GameIndex::default()).unwrap();
        println!("{:?}\n{}", planned.display, planned.summary());
        let cells = planned
            .layout
            .cells(&planned.display.key, &planned.display.mode);
        let unique: std::collections::HashSet<_> = cells.iter().map(|(_, cell)| *cell).collect();
        assert_eq!(unique.len(), cells.len());
        for icon in &planned.icons {
            println!("{:?}\t{:?}\t{}", icon.group, icon.cell, icon.key);
        }
    }

    #[test]
    fn the_planned_tidy_of_the_real_layout_moves_only_the_main_display() {
        let layout = Layout::parse(REAL).unwrap();
        let cells = layout.cells(MAIN, "1920x1440@100");
        // Every item as an app, with the Recycle Bin and one item unknown.
        let icons: Vec<Icon> = cells
            .iter()
            .map(|(key, cell)| {
                let group = match item(key) {
                    Item::Shell(_) => Some(Group::Other),
                    _ if key.contains("sample app 01") => None,
                    _ => Some(Group::Apps),
                };
                Icon {
                    key: key.clone(),
                    name: key.clone(),
                    group,
                    cell: Some(*cell),
                }
            })
            .collect();
        let grid = layout.grid(1920, 1392, 100);
        let arranged = arrange(&icons, grid);
        assert_eq!(arranged.len(), 42);
        let mut new = layout.clone();
        new.place(MAIN, "1920x1440@100", &arranged);
        let text = new.text();
        assert!(cells_kept(&new, &text, MAIN, "1920x1440@100"));
        assert!(!cells_kept(&new, REAL, MAIN, "1920x1440@100"));
        let after: Value = serde_json::from_str(&text).unwrap();
        let before: Value = serde_json::from_str(REAL).unwrap();
        assert_eq!(after["layouts"][SIDE], before["layouts"][SIDE]);
        let battle = |value: &Value| {
            value["layouts"][MAIN]["1920x1440@100"]["items"]["p:sample app 01.lnk"].clone()
        };
        assert_eq!(battle(&after), battle(&before));
    }
}
