//! What happened lately, for bugs that show themselves once in a week.
//!
//! The last [`KEPT`] events are held in memory, which costs next to nothing:
//! they are things such as a change of displays, never anything that happens
//! every frame. They are written to a file only when something unexpected
//! happened, when Tiddy crashes, when the owner asks for them, or as they
//! happen while the owner has the diagnostic log switched on.
//!
//! The file stays on this PC, in Tiddy's own data folder, and is small: at
//! [`LARGEST`] it becomes the old one, of which there is one. It names no
//! windows' titles, no web addresses and nothing typed, and the path of the
//! owner's folder is taken out of whatever is noted.

use std::collections::VecDeque;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// How many events are held in memory.
const KEPT: usize = 400;
/// The longest an event may be, in characters.
const LONGEST: usize = 400;
/// The size at which the file is put aside and a new one begun, in bytes.
const LARGEST: u64 = 256 * 1024;
/// The least time between two times the events are written because of
/// something unexpected.
const APART: Duration = Duration::from_secs(10);
const FOLDER: &str = "diagnostics";
const FILE: &str = "events.txt";
const OLD_FILE: &str = "events-old.txt";

/// What an event is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Tiddy started or ended.
    Life,
    /// The displays, and where the pill's window is on them.
    Place,
    /// Spotifast's window.
    Spotifast,
    /// The pill hid or showed itself, or lost its place on top.
    Window,
    /// The sound devices.
    Sound,
    /// A thread or a helper that stopped or failed.
    Worker,
    /// Something that could not be done.
    Error,
}

struct Event {
    at: String,
    kind: Kind,
    what: String,
    times: u32,
}

impl Event {
    fn line(&self) -> String {
        let times = if self.times > 1 {
            format!(" (x{})", self.times)
        } else {
            String::new()
        };
        format!("{} {:?}: {}{times}\n", self.at, self.kind, self.what)
    }
}

/// The events, and what of them is in the file already.
#[derive(Default)]
struct Ring {
    events: VecDeque<Event>,
    /// How many of the events, from the oldest on, have been written.
    written: usize,
    folder: Option<PathBuf>,
    saved: Option<Instant>,
}

impl Ring {
    fn add(&mut self, at: String, kind: Kind, what: String) {
        // The same again is counted, so that it cannot push out the rest.
        let unwritten = self.written < self.events.len();
        if let Some(last) = self.events.back_mut().filter(|_| unwritten)
            && last.kind == kind
            && last.what == what
        {
            last.at = at;
            last.times = last.times.saturating_add(1);
            return;
        }
        if self.events.len() == KEPT {
            self.events.pop_front();
            self.written = self.written.saturating_sub(1);
        }
        self.events.push_back(Event {
            at,
            kind,
            what,
            times: 1,
        });
    }

    /// The lines that are not in the file yet. They count as written.
    fn take_new(&mut self) -> String {
        let new = self
            .events
            .iter()
            .skip(self.written)
            .map(Event::line)
            .collect();
        self.written = self.events.len();
        new
    }
}

static RING: Mutex<Ring> = Mutex::new(Ring {
    events: VecDeque::new(),
    written: 0,
    folder: None,
    saved: None,
});
/// Whether every event is written as it happens.
static LOGGING: AtomicBool = AtomicBool::new(false);
/// Held while the file is written, so that lines never mix.
static WRITING: Mutex<()> = Mutex::new(());

/// Begins, for a Tiddy whose data is in `data_dir`. A crash writes the
/// events from here on.
pub fn start(data_dir: &Path, logging: bool) {
    if let Ok(mut ring) = RING.lock() {
        ring.folder = Some(data_dir.join(FOLDER));
    }
    set_logging(logging);
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        let thread = std::thread::current();
        // The threads that may fail without harm say so themselves.
        note(Kind::Error, || {
            format!("{} failed: {panic}", thread.name().unwrap_or("a thread"))
        });
        write_new();
        crate::taskbar::restore_after_panic();
        before(panic);
        crate::graphics_reset::after_panic(panic);
    }));
    note(Kind::Life, || {
        let why = if crate::graphics_reset::follows_one() {
            " again, after the graphics card was reset"
        } else {
            ""
        };
        format!("Tiddy {} started{why}", env!("CARGO_PKG_VERSION"))
    });
}

pub fn set_logging(on: bool) {
    LOGGING.store(on, Ordering::Relaxed);
}

/// Notes an event. `what` runs at once and must not note anything itself.
pub fn note(kind: Kind, what: impl FnOnce() -> String) {
    let what = tidy(&what(), std::env::var("USERPROFILE").ok().as_deref());
    // Never waited for long, and never a reason to fail: after a panic
    // that held it, the lock is still good.
    let mut ring = match RING.lock() {
        Ok(ring) => ring,
        Err(poisoned) => poisoned.into_inner(),
    };
    ring.add(now(), kind, what);
    drop(ring);
    if LOGGING.load(Ordering::Relaxed) {
        write_later();
    }
}

/// Notes something that should not have happened, and writes it to the file
/// together with what led up to it.
pub fn unexpected(kind: Kind, what: impl FnOnce() -> String) {
    note(kind, what);
    let due = RING.lock().is_ok_and(|mut ring| {
        let due = ring.saved.is_none_or(|saved| saved.elapsed() >= APART);
        if due {
            ring.saved = Some(Instant::now());
        }
        due
    });
    if due {
        write_later();
    }
}

/// Writes what is not in the file yet, and returns the folder it is in.
pub fn save() -> Option<PathBuf> {
    write_new();
    RING.lock()
        .ok()?
        .folder
        .clone()
        .filter(|folder| folder.join(FILE).is_file())
}

/// As [`write_new`], away from the thread that noted something: that may be
/// the one that draws.
fn write_later() {
    static WAITING: AtomicBool = AtomicBool::new(false);
    if WAITING.swap(true, Ordering::AcqRel) {
        return;
    }
    let started = std::thread::Builder::new()
        .name("tiddy-diagnostics".to_owned())
        .spawn(|| {
            // What comes in the same moment goes with it.
            std::thread::sleep(Duration::from_millis(200));
            WAITING.store(false, Ordering::Release);
            write_new();
        });
    if started.is_err() {
        WAITING.store(false, Ordering::Release);
    }
}

fn write_new() {
    let _one = WRITING.lock();
    let (folder, new) = match RING.lock() {
        Ok(mut ring) => (ring.folder.clone(), ring.take_new()),
        Err(poisoned) => {
            let mut ring = poisoned.into_inner();
            (ring.folder.clone(), ring.take_new())
        }
    };
    if let Some(folder) = folder {
        let _ = append(&folder, &new);
    }
}

/// Adds `lines` to the file in `folder`, which is put aside first once it
/// is large.
fn append(folder: &Path, lines: &str) -> std::io::Result<()> {
    if lines.is_empty() {
        return Ok(());
    }
    std::fs::create_dir_all(folder)?;
    let file = folder.join(FILE);
    if std::fs::metadata(&file).is_ok_and(|about| about.len() >= LARGEST) {
        std::fs::rename(&file, folder.join(OLD_FILE))?;
    }
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)?
        .write_all(lines.as_bytes())
}

/// `what` on one line, not too long, and without the owner's folder.
fn tidy(what: &str, home: Option<&str>) -> String {
    let mut line = what.replace(['\r', '\n'], " ");
    if let Some(home) = home.filter(|home| !home.is_empty()) {
        line = line
            .replace(home, "~")
            .replace(&home.replace('\\', "/"), "~");
        // As Rust writes a path between quotes.
        line = line.replace(&home.replace('\\', "\\\\"), "~");
    }
    line.chars().take(LONGEST).collect()
}

fn now() -> String {
    // SAFETY: takes no arguments and returns a plain structure.
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_latest_events_are_held_and_a_repeated_one_is_counted() {
        let mut ring = Ring::default();
        for number in 0..KEPT + 50 {
            ring.add(String::new(), Kind::Place, number.to_string());
        }
        for _ in 0..1000 {
            ring.add("later".to_owned(), Kind::Window, "again".to_owned());
        }
        assert_eq!(ring.events.len(), KEPT);
        assert_eq!(ring.events[0].what, "51");
        assert_eq!(
            ring.events.back().unwrap().line(),
            "later Window: again (x1000)\n"
        );
    }

    #[test]
    fn every_event_is_written_once() {
        let mut ring = Ring::default();
        ring.add("1".to_owned(), Kind::Life, "a".to_owned());
        assert_eq!(ring.take_new(), "1 Life: a\n");
        assert_eq!(ring.take_new(), "");
        // The same again after it was written is a line of its own.
        ring.add("2".to_owned(), Kind::Life, "a".to_owned());
        assert_eq!(ring.take_new(), "2 Life: a\n");
        for number in 0..KEPT * 2 {
            ring.add(String::new(), Kind::Life, number.to_string());
        }
        assert_eq!(ring.take_new().lines().count(), KEPT);
        assert_eq!(ring.take_new(), "");
    }

    #[test]
    fn the_file_never_grows_without_end() {
        let dir = tempfile::tempdir().unwrap();
        let line = format!("{}\n", "x".repeat(999));
        for _ in 0..1000 {
            append(dir.path(), &line).unwrap();
        }
        let sizes: Vec<u64> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|file| file.unwrap().metadata().unwrap().len())
            .collect();
        assert_eq!(sizes.len(), 2);
        assert!(
            sizes.iter().all(|size| *size <= LARGEST + 1000),
            "{sizes:?}"
        );
    }

    #[test]
    fn the_owners_folder_is_not_noted() {
        let home = Some(r"C:\Users\someone");
        assert_eq!(tidy("C:\\Users\\someone\\x\nfailed", home), "~\\x failed");
        assert_eq!(tidy(r#""C:\\Users\\someone\\x""#, home), r#""~\\x""#);
        assert_eq!(tidy("C:/Users/someone/x", home), "~/x");
        assert_eq!(tidy(&"y".repeat(5000), None).len(), LONGEST);
    }
}
