//! Spotifast, a Spotify player by other hands
//! (<https://github.com/crmne/spotifast>), if it is on this PC. Its own
//! program takes commands such as `spotifast like` and passes them to the
//! copy that is running; Tiddy starts it with one and reads how it ended.
//! Tiddy never signs in to Spotify and knows nothing of the account: what
//! is typed after `play` goes to Spotifast, which searches for it.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::as_user;
use crate::model::App;

/// The name of Spotifast's program.
const PROGRAM: &str = "spotifast.exe";
/// How long an answer may take.
const PATIENCE: Duration = Duration::from_secs(8);

/// What a search looks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Song,
    Artist,
    Album,
    Playlist,
}

impl Kind {
    /// What comes before the name in "Play the artist ...".
    pub fn before_name(self) -> &'static str {
        match self {
            Self::Song => "",
            Self::Artist => "the artist ",
            Self::Album => "the album ",
            Self::Playlist => "the playlist ",
        }
    }
}

/// Something Spotifast is asked to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Order {
    /// Plays the best match for these words.
    Play(Kind, String),
    /// Likes the song that is on, or takes the like back.
    Like,
    Shuffle,
    Repeat,
    /// Brings its window forward.
    Show,
}

impl Order {
    /// The arguments for Spotifast's program.
    fn arguments(&self) -> Vec<&str> {
        match self {
            Self::Play(kind, words) => {
                let kind = match kind {
                    Kind::Song => "track",
                    Kind::Artist => "artist",
                    Kind::Album => "album",
                    Kind::Playlist => "playlist",
                };
                // After the two dashes nothing typed is taken for an option.
                vec!["play-search", "--kind", kind, "--", words]
            }
            Self::Like => vec!["like"],
            Self::Shuffle => vec!["shuffle"],
            Self::Repeat => vec!["repeat"],
            Self::Show => vec!["show"],
        }
    }

    /// What is said once Spotifast has taken the order. It does not say
    /// what came of it, so neither does this.
    fn taken(&self) -> String {
        match self {
            Self::Play(_, words) => format!("Asked Spotifast to play {words}"),
            Self::Like => "Changed the like in Spotifast".to_owned(),
            Self::Shuffle => "Changed shuffle in Spotifast".to_owned(),
            Self::Repeat => "Changed repeat in Spotifast".to_owned(),
            Self::Show => "Opened Spotifast".to_owned(),
        }
    }
}

/// Whether `app` is Spotifast, by the name its installer gives it.
pub fn is_it(app: &App) -> bool {
    app.name.eq_ignore_ascii_case("spotifast")
}

/// Whether a player that calls itself `id` to Windows is Spotifast.
pub fn is_player(id: &str) -> bool {
    id.to_ascii_lowercase().contains("spotifast")
}

/// Spotifast's program behind `shortcut`, which may be the program itself.
fn program_of(shortcut: &Path) -> Option<PathBuf> {
    let is_link = shortcut.extension().is_some_and(|kind| kind.eq_ignore_ascii_case("lnk"));
    let program = if is_link {
        crate::apps::link_target(shortcut)?
    } else {
        shortcut.to_path_buf()
    };
    let named = program.file_name().is_some_and(|name| name.eq_ignore_ascii_case(PROGRAM));
    (named && program.is_absolute() && program.is_file()).then_some(program)
}

/// Whether the program at `path` is Spotifast's.
pub fn is_program(path: &str) -> bool {
    crate::peek::window::file_name(path) == PROGRAM
}

/// Has a running Spotifast open its window, or starts it if it is not
/// running. Its window appears a while later.
pub fn bring_up(shortcut: &Path) -> Result<(), String> {
    let program = program_of(shortcut).ok_or("Spotifast's program was not found")?;
    match run(&program, &Order::Show.arguments(), true)? {
        Some(1) => {
            let folder = program.parent().unwrap_or(Path::new("C:\\"));
            crate::launch::start_program_as_user(&program, &[], folder)
        }
        code => outcome(code, &Order::Show).map(|_| ()),
    }
}

/// Has Spotifast carry out `order`, and says how that went. Waits for the
/// answer, so it is not for the thread that draws.
pub fn ask(shortcut: &Path, order: &Order) -> Result<String, String> {
    let program = program_of(shortcut).ok_or("Spotifast's program was not found")?;
    let code = run(&program, &order.arguments(), *order == Order::Show)?;
    outcome(code, order)
}

/// What the exit code of Spotifast's program means.
fn outcome(code: Option<u32>, order: &Order) -> Result<String, String> {
    match code {
        Some(0) => Ok(order.taken()),
        Some(1) => Err("Spotifast is not running. Open it first.".to_owned()),
        Some(2) => Err("This version of Spotifast does not know that command".to_owned()),
        Some(code) => Err(format!("Spotifast could not do that (code {code})")),
        None => Err("Spotifast did not answer".to_owned()),
    }
}

/// Runs `program` without a window and without administrator rights,
/// whatever rights Tiddy has, and returns its exit code, or `None` if it is
/// still running after a while. With `to_front` it may bring a window to
/// the front.
fn run(program: &Path, arguments: &[&str], to_front: bool) -> Result<Option<u32>, String> {
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    if to_front {
        // The window belongs to the copy that is running, not to the one
        // started here. Windows takes this back at the next key or click.
        // SAFETY: the call takes a number and fails harmlessly.
        unsafe {
            let _ = AllowSetForegroundWindow(ASFW_ANY);
        }
    }
    let failed = |error: String| format!("Spotifast could not be asked: {error}");
    if crate::trimmer::windows::is_elevated() {
        let token = as_user::checked_shell_token().map_err(failed)?;
        let line = as_user::command_line(&program.to_string_lossy(), arguments)
            .ok_or("Spotifast's path could not be used")?;
        let started = as_user::start_with_token(token.0, program, &line).map_err(failed)?;
        as_user::check_and_resume(&started).map_err(failed)?;
        return Ok(as_user::exit_code(started.process.0, PATIENCE));
    }
    let line: Vec<String> = arguments.iter().map(|argument| as_user::quote(argument)).collect();
    let child = std::process::Command::new(program)
        .raw_arg(line.join(" "))
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|error| failed(error.to_string()))?;
    Ok(as_user::exit_code(HANDLE(child.as_raw_handle()), PATIENCE))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_typed_is_never_taken_for_an_option() {
        let order = Order::Play(Kind::Artist, "--raw \"x\"".to_owned());
        assert_eq!(order.arguments(), ["play-search", "--kind", "artist", "--", "--raw \"x\""]);
        assert_eq!(Order::Like.arguments(), ["like"]);
    }

    #[test]
    fn the_exit_code_is_put_into_words() {
        assert_eq!(outcome(Some(0), &Order::Show).unwrap(), "Opened Spotifast");
        assert!(outcome(Some(1), &Order::Like).unwrap_err().contains("not running"));
        assert!(outcome(Some(2), &Order::Like).unwrap_err().contains("version"));
        assert!(outcome(None, &Order::Like).is_err());
    }

    #[test]
    fn the_player_is_known_by_its_id() {
        assert!(is_player("spotifast") && is_player(r"C:\Apps\Spotifast.exe"));
        assert!(!is_player("Spotify.exe") && !is_player(""));
        assert!(is_program(r"C:\Apps\Spotifast.exe") && !is_program(r"C:\spotifast.exe\other.exe"));
    }

    #[test]
    fn only_spotifasts_own_program_is_run() {
        let dir = tempfile::tempdir().unwrap();
        let (own, other) = (dir.path().join("Spotifast.exe"), dir.path().join("other.exe"));
        std::fs::write(&own, "").unwrap();
        std::fs::write(&other, "").unwrap();
        assert_eq!(program_of(&own), Some(own));
        assert_eq!(program_of(&other), None);
        assert_eq!(program_of(&dir.path().join("gone").join(PROGRAM)), None);
    }

    #[test]
    #[ignore = "needs Spotifast installed and running, and brings its window forward"]
    fn the_real_spotifast_is_found_and_answers() {
        let apps = crate::apps::scan(&crate::apps::start_menu_dirs());
        let app = apps.iter().find(|app| is_it(app)).expect("Spotifast in the Start menu");
        assert_eq!(ask(&app.shortcut, &Order::Show).unwrap(), "Opened Spotifast");
    }

    /// Needs a shell with ordinary rights around it, as `run` does.
    #[test]
    fn the_exit_code_comes_back() {
        let windows = std::env::var_os("SystemRoot").unwrap();
        let cmd = Path::new(&windows).join("System32").join("cmd.exe");
        match run(&cmd, &["/c", "exit", "3"], false) {
            Ok(code) => assert_eq!(code, Some(3)),
            Err(error) => assert!(crate::trimmer::windows::is_elevated(), "{error}"),
        }
    }
}
