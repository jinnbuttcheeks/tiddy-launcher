//! Tiddy's side of Peek's browser: starting the process that holds the page
//! (see [`super::host`]), finding its window and telling it what to do.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, PostMessageW, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_APP, WM_CLOSE, WM_COPYDATA,
};
use windows::core::{HSTRING, PCWSTR};

use super::dock::Display;
use super::window::{self, Rect};

/// The flag that makes Tiddy run as Peek's browser and nothing else.
pub const FLAG: &str = "--peek-browser";
/// Shows the window where Tiddy has placed it, and wakes the page.
pub const SHOW: u32 = WM_APP + 1;
/// Hides the window and pauses the page.
pub const HIDE: u32 = WM_APP + 2;
/// Lets Tiddy choose the window in front, which only the program in front
/// may allow.
pub const YIELD: u32 = WM_APP + 3;
/// Marks a `WM_COPYDATA` that carries an address to go to.
pub const ADDRESS: usize = 0x5469_6464;
/// The folder in Tiddy's data folder that holds the pages' cookies and
/// cache.
const FOLDER: &str = "peek-browser";
const CLASS_START: &str = "TiddyPeekBrowser-";
/// The longest Tiddy waits for the browser to take a request, in
/// milliseconds.
const ANSWER_MS: u32 = 500;

/// What the browser is told when it starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Start {
    /// The class of the window it makes: new for every start, so Tiddy can
    /// only ever find the window it asked for.
    pub class: String,
    /// Tiddy's window and process.
    pub owner: isize,
    pub process: u32,
    pub folder: PathBuf,
}

pub fn arguments(start: &Start) -> Vec<String> {
    vec![
        FLAG.to_owned(),
        start.class.clone(),
        start.owner.to_string(),
        start.process.to_string(),
        start.folder.to_string_lossy().into_owned(),
    ]
}

/// Reads what [`arguments`] made, after the flag.
pub fn read_arguments(arguments: &[OsString]) -> Option<Start> {
    let [class, owner, process, folder] = arguments else {
        return None;
    };
    let class = class.to_str()?;
    if !class.starts_with(CLASS_START) || folder.is_empty() {
        return None;
    }
    Some(Start {
        class: class.to_owned(),
        owner: owner.to_str()?.parse().ok()?,
        process: process.to_str()?.parse().ok()?,
        folder: PathBuf::from(folder),
    })
}

/// Whether Windows has the web engine pages need.
pub fn available() -> bool {
    super::web::version().is_some()
}

/// Starts the browser with the owner's ordinary rights and returns the class
/// its window will have.
pub fn start(own: isize, data_dir: &Path) -> Result<String, String> {
    static STARTS: AtomicU32 = AtomicU32::new(0);
    let program = std::env::current_exe()
        .map_err(|error| format!("Tiddy's own program could not be found: {error}"))?;
    let process = std::process::id();
    let start = Start {
        class: format!(
            "{CLASS_START}{process}-{}",
            STARTS.fetch_add(1, Ordering::Relaxed)
        ),
        owner: own,
        process,
        folder: data_dir.join(FOLDER),
    };
    let folder = program.parent().unwrap_or(Path::new("C:\\"));
    crate::launch::start_program_as_user(&program, &arguments(&start), folder)?;
    Ok(start.class)
}

/// The browser's window, once it has made it.
pub fn find(class: &str) -> Option<isize> {
    let class = HSTRING::from(class);
    // SAFETY: the string outlives the call.
    unsafe { FindWindowW(&class, PCWSTR::null()) }
        .ok()
        .map(window::raw)
}

/// True while `target` is the window of the browser with this class and
/// process.
pub fn is_same(target: isize, process: u32, class: &str) -> bool {
    window::exists(target)
        && window::process_id(target) == process
        && window::class_name(target) == class
}

fn ask(target: isize, message: u32, long: LPARAM) -> bool {
    // SAFETY: anything `long` points to is a local of the caller and lives
    // until this returns; Windows copies it for the other process.
    unsafe {
        SendMessageTimeoutW(
            window::handle(target),
            message,
            WPARAM(0),
            long,
            SMTO_ABORTIFHUNG,
            ANSWER_MS,
            None,
        )
    }
    .0 != 0
}

/// Sends the browser to a checked address.
pub fn go(target: isize, address: &str) -> bool {
    let units: Vec<u16> = address.encode_utf16().collect();
    let data = COPYDATASTRUCT {
        dwData: ADDRESS,
        cbData: std::mem::size_of_val(units.as_slice()) as u32,
        lpData: units.as_ptr().cast_mut().cast(),
    };
    ask(
        target,
        WM_COPYDATA,
        LPARAM(std::ptr::from_ref(&data) as isize),
    )
}

/// Shows the window and its page, or hides the window and pauses the page.
pub fn show(target: isize, shown: bool) -> bool {
    ask(target, if shown { SHOW } else { HIDE }, LPARAM(0))
}

/// Asks the browser, while its page has the keyboard, to let Tiddy hand the
/// keyboard back.
pub fn ask_to_yield(target: isize) -> bool {
    ask(target, YIELD, LPARAM(0))
}

/// Ends the browser. It also ends by itself when Tiddy does.
pub fn close(target: isize) {
    // SAFETY: an ordinary close request.
    unsafe {
        let _ = PostMessageW(Some(window::handle(target)), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_browser_reads_back_what_it_was_told() {
        let start = Start {
            class: format!("{CLASS_START}12-3"),
            owner: 0x5_0A2C,
            process: 12,
            folder: PathBuf::from(r"C:\Users\Some One\AppData\Local\Tiddy\peek-browser"),
        };
        let given: Vec<OsString> = arguments(&start).into_iter().map(Into::into).collect();
        assert_eq!(given[0], FLAG);
        assert_eq!(read_arguments(&given[1..]), Some(start));
        assert_eq!(read_arguments(&given), None);
        assert_eq!(read_arguments(&given[1..4]), None);
        let mut other = given.clone();
        other[1] = "Notepad".into();
        assert_eq!(read_arguments(&other[1..]), None);
    }
}
