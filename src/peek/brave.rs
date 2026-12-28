//! Brave, as Peek uses it: where it is installed, whether it runs, opening
//! a reference as an app window in the owner's own profile, and finding
//! that window and only that window.
//!
//! Tiddy never reads Brave's profile, never closes a Brave window it did
//! not open and never ends Brave. A reference window is opened by asking
//! the desktop to run `brave.exe --app=<address>`, so it starts with the
//! owner's ordinary rights and joins the Brave that is already running.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::window::{self, Rect};

/// The class every Chromium top-level window has.
pub const CHROMIUM_CLASS: &str = "Chrome_WidgetWin_1";
/// The class of the child window Chromium draws a page in.
pub const PAGE_CLASS: &str = "Chrome_RenderWidgetHostHWND";
/// What an ordinary Brave window's title ends with. An app window's title
/// is the page's own.
const BROWSER_TITLE_END: &str = " - Brave";

/// Where Brave's program is, if it is installed for all users or for this
/// account.
pub fn program() -> Option<PathBuf> {
    let tail = Path::new(r"BraveSoftware\Brave-Browser\Application\brave.exe");
    ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"]
        .iter()
        .filter_map(std::env::var_os)
        .map(|base| PathBuf::from(base).join(tail))
        .find(|path| path.is_file())
}

/// The argument that opens `address` as an app window. The address must
/// have passed [`super::store::validate_address`], which rules out spaces,
/// quotes and a leading dash, so it stays one argument.
pub fn app_argument(address: &str) -> String {
    format!("--app={address}")
}

/// Starts Brave through the desktop, with an app window for `address`, or
/// plainly when `address` is `None`.
pub fn start(brave: &Path, address: Option<&str>) -> Result<(), String> {
    let arguments: Vec<String> = address.map(app_argument).into_iter().collect();
    let folder = brave.parent().unwrap_or(Path::new("C:\\"));
    crate::launch::start_program_as_user(brave, &arguments, folder)
}

/// A top-level window as far as finding the reference window is concerned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub window: isize,
    /// The owning program's file name, in lower case.
    pub program: String,
    pub class: String,
    pub title: String,
    pub visible: bool,
}

/// The result of looking for the window a launch made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Found {
    One(isize),
    /// Not there yet.
    None,
    /// More than one new app window appeared at once, so which one is ours
    /// cannot be told: none is taken.
    Several,
}

/// Every Brave top-level window now, by handle. Taken before a launch, so
/// that afterwards only a window that did not exist then can be taken.
pub fn windows_now() -> HashSet<isize> {
    window::top_level()
        .into_iter()
        .filter(|window| window::class_name(*window) == CHROMIUM_CLASS)
        .collect()
}

/// Describes the Chromium windows now on the desktop that were not there
/// `before`, for [`pick_new`].
pub fn candidates(before: &HashSet<isize>) -> Vec<Candidate> {
    window::top_level()
        .into_iter()
        .filter(|window| !before.contains(window))
        .filter(|window| window::class_name(*window) == CHROMIUM_CLASS)
        .map(|window| Candidate {
            window,
            program: window::file_name(&window::program_of(window::process_id(window))),
            class: CHROMIUM_CLASS.to_owned(),
            title: window::title(window),
            visible: window::is_visible(window),
        })
        .collect()
}

/// The reference window a launch made, from the windows `now` and the
/// handles that existed `before` the launch. It must be new, Brave's,
/// visible, Chromium's top-level class, titled, and not an ordinary
/// browser window. If several such windows appeared, none is taken: the
/// owner may have opened a window of their own at the same moment, and
/// Tiddy must never take one of theirs.
pub fn pick_new(before: &HashSet<isize>, now: &[Candidate]) -> Found {
    let mut new = now.iter().filter(|candidate| {
        !before.contains(&candidate.window)
            && candidate.program == "brave.exe"
            && candidate.class == CHROMIUM_CLASS
            && candidate.visible
            && !candidate.title.trim().is_empty()
            && !candidate.title.ends_with(BROWSER_TITLE_END)
    });
    match (new.next(), new.next()) {
        (Some(only), None) => Found::One(only.window),
        (None, _) => Found::None,
        (Some(_), Some(_)) => Found::Several,
    }
}

/// True when `window` is still the reference window Tiddy opened: a live
/// window of the same process and class.
pub fn is_same(window: isize, process: u32) -> bool {
    window::exists(window)
        && window::process_id(window) == process
        && window::class_name(window) == CHROMIUM_CLASS
}

/// The page area of a Chromium window, relative to its window rectangle,
/// as a thumbnail's source is given: the child window the page is drawn
/// in, or failing that the window without its frame.
pub fn page_area(window: isize) -> Option<Rect> {
    let outer = window::rect(window)?;
    let inner = window::child_of_class(window, PAGE_CLASS)
        .and_then(window::rect)
        .filter(|inner| !inner.is_empty())
        .unwrap_or_else(|| client_rect(window).unwrap_or(outer));
    let relative = inner.offset(-outer.left, -outer.top);
    let bounds = Rect::new(0, 0, outer.width(), outer.height());
    let area = relative.intersect(bounds);
    (!area.is_empty()).then_some(area)
}

/// The client area of `window` on the desktop.
fn client_rect(window: isize) -> Option<Rect> {
    use windows::Win32::Foundation::{POINT, RECT};
    use windows::Win32::Graphics::Gdi::ClientToScreen;
    use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
    let mut client = RECT::default();
    let mut origin = POINT::default();
    // SAFETY: locals the calls write to; the handle may be stale, which
    // makes the calls fail.
    unsafe {
        GetClientRect(window::handle(window), &mut client).ok()?;
        if !ClientToScreen(window::handle(window), &mut origin).as_bool() {
            return None;
        }
    }
    Some(Rect::from_size(
        origin.x,
        origin.y,
        client.right,
        client.bottom,
    ))
}

/// A display, as parking needs it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Display {
    pub rect: Rect,
    pub scale: f32,
    pub primary: bool,
}

/// All displays now.
pub fn displays() -> Vec<Display> {
    crate::monitors::all()
        .into_iter()
        .map(|monitor| Display {
            rect: Rect::new(monitor.left, monitor.top, monitor.right, monitor.bottom),
            scale: monitor.scale,
            primary: monitor.contains(0, 0),
        })
        .collect()
}

/// True when `window` belongs to Brave.
pub fn is_brave_window(window: isize) -> bool {
    window != 0
        && window::file_name(&window::program_of(window::process_id(window))) == "brave.exe"
}

/// How much of a parked window stays on screen on a display shared with
/// the game, in pixels: enough for Chromium to keep drawing it.
pub const SLIVER: i32 = 16;

/// Where the reference window waits while it is pinned and not in Tiddy's
/// panel, at `size` pixels (cut down to fit): on a display other than the
/// primary one, where nothing covers it from a game in front, if there is
/// one; otherwise past the primary display's outer edge with a [`SLIVER`]
/// left on screen, so Chromium still draws it for the pinned panel.
pub fn park_rect(displays: &[Display], size: (i32, i32)) -> Option<Rect> {
    let primary = displays
        .iter()
        .find(|display| display.primary)
        .or_else(|| displays.first())?;
    let size = |display: &Display| {
        (
            size.0.min(display.rect.width()),
            size.1.min(display.rect.height()),
        )
    };
    let others: Vec<&Display> = displays.iter().filter(|display| !display.primary).collect();
    if let Some(other) = others.first() {
        // On the side of that display away from the primary one, inset a
        // little so its frame is clear of the edge.
        let (width, height) = size(other);
        let inset = (24.0 * other.scale).round() as i32;
        let left = if other.rect.left < primary.rect.left {
            other.rect.left + inset
        } else {
            other.rect.right - inset - width
        };
        let left = left.max(other.rect.left);
        let top = (other.rect.top + inset).min(other.rect.bottom - height);
        return Some(Rect::from_size(left, top, width, height));
    }
    let (width, height) = size(primary);
    let top = primary.rect.top + (primary.rect.height() - height) / 2;
    Some(Rect::from_size(
        primary.rect.right - SLIVER,
        top,
        width,
        height,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn brave(window: isize, title: &str) -> Candidate {
        Candidate {
            window,
            program: "brave.exe".to_owned(),
            class: CHROMIUM_CLASS.to_owned(),
            title: title.to_owned(),
            visible: true,
        }
    }

    #[test]
    fn only_a_new_brave_app_window_is_taken() {
        let before: HashSet<isize> = [1, 2].into();
        let mine = brave(3, "Chapter 3: The Cellar");
        // The owner's existing windows are never candidates.
        let now = vec![
            brave(1, "Mail - Brave"),
            brave(2, "Other app"),
            mine.clone(),
        ];
        assert_eq!(pick_new(&before, &now), Found::One(3));
        // An ordinary browser window that appears is not an app window.
        let now = vec![brave(1, "x - Brave"), brave(4, "New Tab - Brave")];
        assert_eq!(pick_new(&before, &now), Found::None);
        // Another program's Chromium window, a hidden or untitled one.
        let mut chrome = brave(5, "Docs");
        chrome.program = "chrome.exe".to_owned();
        let mut hidden = brave(6, "Guide");
        hidden.visible = false;
        let untitled = brave(7, " ");
        assert_eq!(pick_new(&before, &[chrome, hidden, untitled]), Found::None);
    }

    #[test]
    fn two_new_app_windows_at_once_are_refused() {
        let before = HashSet::new();
        let now = vec![brave(3, "Guide"), brave(4, "Someone else's app")];
        assert_eq!(pick_new(&before, &now), Found::Several);
    }

    #[test]
    fn the_address_is_one_argument() {
        assert_eq!(
            app_argument("https://x.com/a?b=c#d"),
            "--app=https://x.com/a?b=c#d"
        );
        let line = crate::launch::command_line(&[app_argument("file:///D:/p/guide.html")]);
        assert_eq!(line, "--app=file:///D:/p/guide.html");
    }

    fn display(left: i32, top: i32, width: i32, height: i32, primary: bool) -> Display {
        Display {
            rect: Rect::from_size(left, top, width, height),
            scale: 1.0,
            primary,
        }
    }

    #[test]
    fn a_second_display_takes_the_window_whole() {
        // As on the owner's PC: the second display to the left.
        let displays = [
            display(0, 0, 1920, 1440, true),
            display(-1920, 0, 1920, 1080, false),
        ];
        let parked = park_rect(&displays, (960, 720)).unwrap();
        assert_eq!(parked, Rect::from_size(-1896, 24, 960, 720));
        assert!(parked.intersect(displays[1].rect) == parked);
        // A second display to the right: parked on its far side.
        let displays = [
            display(0, 0, 1920, 1080, true),
            display(1920, 0, 2560, 1440, false),
        ];
        let parked = park_rect(&displays, (960, 720)).unwrap();
        assert_eq!(parked.right, 1920 + 2560 - 24);
        assert!(parked.intersect(displays[1].rect) == parked);
    }

    #[test]
    fn alone_it_leaves_a_sliver_at_the_outer_edge() {
        let displays = [display(0, 0, 1920, 1080, true)];
        let parked = park_rect(&displays, (1300, 800)).unwrap();
        let shown = parked.intersect(displays[0].rect);
        assert_eq!(shown.width(), SLIVER);
        assert_eq!(shown.height(), 800);
        assert_eq!(park_rect(&[], (1, 1)), None);
    }

    #[test]
    fn the_window_keeps_its_size_unless_the_display_is_smaller() {
        let small = display(0, 0, 800, 600, true);
        let parked = park_rect(&[small], (1300, 800)).unwrap();
        assert_eq!((parked.width(), parked.height()), (800, 600));
        let parked = park_rect(&[display(0, 0, 1920, 1080, true)], (1300, 800)).unwrap();
        assert_eq!((parked.width(), parked.height()), (1300, 800));
    }
}
