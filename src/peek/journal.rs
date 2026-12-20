//! The record kept before Tiddy changes anything about the reference
//! window, so it can always be put back.
//!
//! Before the window is first moved, resized or made topmost, its original
//! placement, rectangle, styles and topmost state are written to
//! `peek-journal.json` and flushed to disk. The entry is removed once the
//! window has been put back. Whatever is left in the file when Tiddy starts
//! (a crash, a power cut after the write) is put back then, and Tiddy puts
//! everything back when it closes.
//!
//! An entry is only ever replayed onto the window it was written for: the
//! handle must still be a window of the same process and class, or the
//! entry is dropped without touching anything.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use super::window::{self, Rect};

/// The journal's file in the data folder.
pub const FILE: &str = "peek-journal.json";

/// Serialises every read and write of the journal file across threads.
static LOCK: Mutex<()> = Mutex::new(());

/// What `GetWindowPlacement` reports, kept as plain numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Placement {
    pub flags: u32,
    pub show_cmd: u32,
    pub min_pos: [i32; 2],
    pub max_pos: [i32; 2],
    pub normal: Rect,
}

/// Everything about a window that Tiddy may change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowState {
    pub placement: Placement,
    pub rect: Rect,
    pub style: u32,
    pub ex_style: u32,
    pub topmost: bool,
}

/// One window Tiddy has changed, and how it was before.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub window: isize,
    pub process: u32,
    pub class: String,
    pub original: WindowState,
}

/// The journal's contents.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Journal {
    pub entries: Vec<Entry>,
}

impl Journal {
    /// Records `entry` unless its window is already recorded: the first
    /// record holds the window's true original state, and a later change
    /// must not replace it with a state Tiddy itself made. Returns whether
    /// anything was added.
    pub fn record(&mut self, entry: Entry) -> bool {
        if self
            .entries
            .iter()
            .any(|known| known.window == entry.window)
        {
            return false;
        }
        self.entries.push(entry);
        true
    }

    /// Forgets the entry for `window`.
    pub fn forget(&mut self, window: isize) {
        self.entries.retain(|entry| entry.window != window);
    }

    pub fn get(&self, window: isize) -> Option<&Entry> {
        self.entries.iter().find(|entry| entry.window == window)
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// What a window handle is now, as far as the journal cares.
pub trait Windows {
    /// The process and class of `window`, or `None` if it is not a window.
    fn identity(&self, window: isize) -> Option<(u32, String)>;
    /// Puts `window` back as `state` describes. Returns whether it was done.
    fn put_back(&mut self, window: isize, state: &WindowState) -> bool;
}

/// What happened to one entry when the journal was replayed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Restored(isize),
    /// The window has closed, or the handle now belongs to another window:
    /// nothing was touched.
    Gone(isize),
    /// Putting it back failed; the entry is kept to be tried again.
    Failed(isize),
}

/// Puts back every window in `journal` that is still the window it was
/// written for, and removes the entries that are done with. Entries whose
/// restore failed are kept.
pub fn replay(journal: &mut Journal, windows: &mut impl Windows) -> Vec<Outcome> {
    let mut outcomes = Vec::new();
    journal.entries.retain(|entry| {
        let same = windows
            .identity(entry.window)
            .is_some_and(|(process, class)| process == entry.process && class == entry.class);
        if !same {
            outcomes.push(Outcome::Gone(entry.window));
            return false;
        }
        if windows.put_back(entry.window, &entry.original) {
            outcomes.push(Outcome::Restored(entry.window));
            false
        } else {
            outcomes.push(Outcome::Failed(entry.window));
            true
        }
    });
    outcomes
}

/// Where the journal is kept for `data_dir`.
pub fn path(data_dir: &Path) -> PathBuf {
    data_dir.join(FILE)
}

/// Reads the journal; a missing or unreadable file is an empty journal.
pub fn load(data_dir: &Path) -> Journal {
    std::fs::read_to_string(path(data_dir))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Writes the journal and flushes it to disk before returning, through a
/// temporary file so a half-written journal never replaces a whole one. An
/// empty journal removes the file.
pub fn store(data_dir: &Path, journal: &Journal) -> std::io::Result<()> {
    let file = path(data_dir);
    if journal.is_empty() {
        return match std::fs::remove_file(&file) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        };
    }
    std::fs::create_dir_all(data_dir)?;
    let temporary = file.with_extension("json.tmp");
    {
        let mut out = std::fs::File::create(&temporary)?;
        out.write_all(
            serde_json::to_string_pretty(journal)
                .map_err(std::io::Error::other)?
                .as_bytes(),
        )?;
        out.sync_all()?;
    }
    std::fs::rename(&temporary, &file)
}

/// Records `window`'s present state in the journal on disk, unless it is
/// already recorded. Must succeed before the window is changed: an error
/// means the window must be left alone.
pub fn remember(data_dir: &Path, window: isize) -> std::io::Result<()> {
    let _held = LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut journal = load(data_dir);
    if journal.get(window).is_some() {
        return Ok(());
    }
    let state = capture(window).ok_or_else(|| std::io::Error::other("window has gone"))?;
    journal.record(Entry {
        window,
        process: window::process_id(window),
        class: window::class_name(window),
        original: state,
    });
    store(data_dir, &journal)
}

/// Puts `window` back as the journal recorded it and removes its entry.
/// Returns whether it was put back.
pub fn restore(data_dir: &Path, window: isize) -> bool {
    let _held = LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut journal = load(data_dir);
    let Some(entry) = journal.get(window).cloned() else {
        return false;
    };
    let mut only = Journal {
        entries: vec![entry],
    };
    let outcomes = replay(&mut only, &mut Live);
    journal.forget(window);
    journal.entries.extend(only.entries);
    let _ = store(data_dir, &journal);
    matches!(outcomes.first(), Some(Outcome::Restored(_)))
}

/// Forgets `window` without touching it, for a window that has closed.
pub fn forget(data_dir: &Path, window: isize) {
    let _held = LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut journal = load(data_dir);
    journal.forget(window);
    let _ = store(data_dir, &journal);
}

/// Puts back everything the journal on disk holds. Called when Tiddy starts
/// and when it closes.
pub fn replay_file(data_dir: &Path) -> Vec<Outcome> {
    let _held = LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut journal = load(data_dir);
    if journal.is_empty() {
        return Vec::new();
    }
    let outcomes = replay(&mut journal, &mut Live);
    let _ = store(data_dir, &journal);
    outcomes
}

/// Reads a window's state now.
pub fn capture(window: isize) -> Option<WindowState> {
    use windows::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GWL_STYLE, GetWindowLongPtrW, GetWindowPlacement, WINDOWPLACEMENT,
    };
    if !window::exists(window) {
        return None;
    }
    let mut placement = WINDOWPLACEMENT {
        length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    // SAFETY: plain queries writing into locals.
    unsafe {
        GetWindowPlacement(window::handle(window), &mut placement).ok()?;
        let style = GetWindowLongPtrW(window::handle(window), GWL_STYLE) as u32;
        let ex_style = GetWindowLongPtrW(window::handle(window), GWL_EXSTYLE) as u32;
        Some(WindowState {
            placement: Placement {
                flags: placement.flags.0,
                show_cmd: placement.showCmd,
                min_pos: [placement.ptMinPosition.x, placement.ptMinPosition.y],
                max_pos: [placement.ptMaxPosition.x, placement.ptMaxPosition.y],
                normal: Rect::from_win32(placement.rcNormalPosition),
            },
            rect: window::rect(window)?,
            style,
            ex_style,
            topmost: ex_style & WS_EX_TOPMOST != 0,
        })
    }
}

const WS_EX_TOPMOST: u32 = 0x0000_0008;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_MINIMIZE: u32 = 0x2000_0000;
const WS_MAXIMIZE: u32 = 0x0100_0000;
const SW_SHOWNORMAL: u32 = 1;
const SW_SHOWMINIMIZED: u32 = 2;
const SW_SHOWMAXIMIZED: u32 = 3;
const SW_SHOWNOACTIVATE: u32 = 4;
const SW_SHOWMINNOACTIVE: u32 = 7;

/// The show command that puts a window back in the same state without
/// activating it.
pub fn quiet_show_command(show_cmd: u32) -> u32 {
    match show_cmd {
        SW_SHOWNORMAL => SW_SHOWNOACTIVATE,
        SW_SHOWMINIMIZED => SW_SHOWMINNOACTIVE,
        other => other,
    }
}

/// Puts a window back as `state` describes, without activating it.
pub fn apply(window: isize, state: &WindowState) -> bool {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GWL_STYLE, GetWindowLongPtrW, HWND_NOTOPMOST, HWND_TOPMOST, SWP_FRAMECHANGED,
        SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowLongPtrW,
        SetWindowPlacement, SetWindowPos, WINDOWPLACEMENT, WINDOWPLACEMENT_FLAGS,
        WPF_SETMINPOSITION,
    };
    if !window::exists(window) {
        return false;
    }
    let hwnd = window::handle(window);
    let placement = state.placement;
    // SAFETY: plain window management of a window the journal recorded and
    // whose identity the caller has checked.
    unsafe {
        let ex_now = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let ex_wanted = (state.ex_style & !WS_EX_TOPMOST) | (ex_now & WS_EX_TOPMOST);
        if ex_now != ex_wanted {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex_wanted as isize);
        }
        // Peek cuts the reference window down to its page while it shows in
        // the panel; a Brave window has no shape of its own to keep.
        windows::Win32::Graphics::Gdi::SetWindowRgn(hwnd, None, true);
        let after = if state.topmost {
            HWND_TOPMOST
        } else {
            HWND_NOTOPMOST
        };
        let _ = SetWindowPos(
            hwnd,
            Some(after),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
        let mut flags = placement.flags;
        if placement.min_pos != [-1, -1] {
            flags |= WPF_SETMINPOSITION.0;
        }
        let quiet = WINDOWPLACEMENT {
            length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
            flags: WINDOWPLACEMENT_FLAGS(flags),
            showCmd: quiet_show_command(placement.show_cmd),
            ptMinPosition: POINT {
                x: placement.min_pos[0],
                y: placement.min_pos[1],
            },
            ptMaxPosition: POINT {
                x: placement.max_pos[0],
                y: placement.max_pos[1],
            },
            rcNormalPosition: placement.normal.win32(),
        };
        let placed = SetWindowPlacement(hwnd, &quiet).is_ok();
        // A window that crossed to a display with another scale may come
        // back resized; the exact rectangle is set for a normal window.
        if placement.show_cmd == SW_SHOWNORMAL && window::rect(window) != Some(state.rect) {
            let r = state.rect;
            let _ = SetWindowPos(
                hwnd,
                None,
                r.left,
                r.top,
                r.width(),
                r.height(),
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        let mask = !(WS_VISIBLE | WS_MINIMIZE | WS_MAXIMIZE);
        let style_now = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
        if style_now & mask != state.style & mask {
            let fixed = (state.style & mask) | (style_now & !mask);
            SetWindowLongPtrW(hwnd, GWL_STYLE, fixed as isize);
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
        placed
    }
}

/// Differences that matter between two states of one window, ignoring the
/// minimised-icon position Windows keeps for a window once minimised and
/// does not accept back.
pub fn differs(a: &WindowState, b: &WindowState) -> bool {
    let tidy = |state: &WindowState| {
        let mut state = *state;
        if state.placement.show_cmd != SW_SHOWMINIMIZED
            && state.placement.min_pos == [-32000, -32000]
        {
            state.placement.min_pos = [-1, -1];
        }
        if state.placement.show_cmd == SW_SHOWMAXIMIZED {
            // The maximised rectangle is the display's, wherever it was.
            state.rect = Rect::default();
        }
        state
    };
    tidy(a) != tidy(b)
}

/// The real windows on this desktop.
struct Live;

impl Windows for Live {
    fn identity(&self, window: isize) -> Option<(u32, String)> {
        window::exists(window).then(|| (window::process_id(window), window::class_name(window)))
    }

    fn put_back(&mut self, window: isize, state: &WindowState) -> bool {
        apply(window, state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn state(left: i32) -> WindowState {
        WindowState {
            placement: Placement {
                flags: 0,
                show_cmd: SW_SHOWNORMAL,
                min_pos: [-1, -1],
                max_pos: [-1, -1],
                normal: Rect::from_size(left, 0, 900, 700),
            },
            rect: Rect::from_size(left, 0, 900, 700),
            style: 0x16CF_0000,
            ex_style: 0x100,
            topmost: false,
        }
    }

    fn entry(window: isize, left: i32) -> Entry {
        Entry {
            window,
            process: 77,
            class: "Chrome_WidgetWin_1".to_owned(),
            original: state(left),
        }
    }

    /// Windows that exist by handle, and what was put back onto them.
    #[derive(Default)]
    struct Fake {
        alive: HashMap<isize, (u32, String)>,
        refuse: Vec<isize>,
        put: Vec<(isize, WindowState)>,
    }

    impl Windows for Fake {
        fn identity(&self, window: isize) -> Option<(u32, String)> {
            self.alive.get(&window).cloned()
        }

        fn put_back(&mut self, window: isize, state: &WindowState) -> bool {
            if self.refuse.contains(&window) {
                return false;
            }
            self.put.push((window, *state));
            true
        }
    }

    #[test]
    fn the_first_record_of_a_window_is_kept() {
        let mut journal = Journal::default();
        assert!(journal.record(entry(1, 100)));
        // A second change must not overwrite the true original.
        assert!(!journal.record(entry(1, 5000)));
        assert_eq!(journal.get(1).unwrap().original.rect.left, 100);
        journal.forget(1);
        assert!(journal.is_empty());
    }

    #[test]
    fn replay_puts_back_only_the_same_window_and_keeps_failures() {
        let mut journal = Journal::default();
        journal.record(entry(1, 100));
        journal.record(entry(2, 200));
        journal.record(entry(3, 300));
        journal.record(entry(4, 400));
        let mut fake = Fake::default();
        fake.alive.insert(1, (77, "Chrome_WidgetWin_1".to_owned()));
        // Window 2 has closed; 3's handle was reused by another program.
        fake.alive.insert(3, (99, "Chrome_WidgetWin_1".to_owned()));
        fake.alive.insert(4, (77, "Chrome_WidgetWin_1".to_owned()));
        fake.refuse.push(4);
        let outcomes = replay(&mut journal, &mut fake);
        assert_eq!(
            outcomes,
            [
                Outcome::Restored(1),
                Outcome::Gone(2),
                Outcome::Gone(3),
                Outcome::Failed(4)
            ]
        );
        assert_eq!(fake.put, [(1, state(100))]);
        assert_eq!(journal.entries, [entry(4, 400)]);
    }

    #[test]
    fn the_file_round_trips_and_an_empty_journal_leaves_no_file() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load(dir.path()).is_empty());
        let mut journal = Journal::default();
        journal.record(entry(1, 100));
        store(dir.path(), &journal).unwrap();
        assert_eq!(load(dir.path()), journal);
        assert!(!dir.path().join("peek-journal.json.tmp").exists());
        store(dir.path(), &Journal::default()).unwrap();
        assert!(!path(dir.path()).exists());
        // Storing empty again is fine.
        store(dir.path(), &Journal::default()).unwrap();
    }

    #[test]
    fn a_damaged_or_older_file_is_read_as_far_as_it_goes() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(path(dir.path()), "{not json").unwrap();
        assert!(load(dir.path()).is_empty());
        std::fs::write(
            path(dir.path()),
            r#"{"entries":[{"window":5,"process":7,"class":"C","original":{"rect":{"left":1,"top":2,"right":3,"bottom":4}}}],"later":1}"#,
        )
        .unwrap();
        let journal = load(dir.path());
        assert_eq!(journal.entries.len(), 1);
        assert_eq!(journal.entries[0].original.rect, Rect::new(1, 2, 3, 4));
        assert_eq!(journal.entries[0].original.placement.show_cmd, 0);
    }

    #[test]
    fn restoring_never_activates_the_window() {
        assert_eq!(quiet_show_command(SW_SHOWNORMAL), SW_SHOWNOACTIVATE);
        assert_eq!(quiet_show_command(SW_SHOWMINIMIZED), SW_SHOWMINNOACTIVE);
        assert_eq!(quiet_show_command(SW_SHOWMAXIMIZED), SW_SHOWMAXIMIZED);
    }

    #[test]
    fn comparing_ignores_what_windows_will_not_take_back() {
        let a = state(100);
        let mut b = a;
        b.placement.min_pos = [-32000, -32000];
        assert!(!differs(&a, &b));
        b.rect.left += 1;
        assert!(differs(&a, &b));
        let mut max_a = a;
        max_a.placement.show_cmd = SW_SHOWMAXIMIZED;
        let mut max_b = max_a;
        max_b.rect = Rect::from_size(-8, -8, 1936, 1048);
        assert!(!differs(&max_a, &max_b));
    }
}
