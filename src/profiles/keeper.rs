//! Applies a game's profile when the game comes to the front and puts
//! everything back once it has closed.
//!
//! One thread does this, and it is made only when a profile changes
//! something or something is still to be put back. It sleeps until it is
//! told that another program came to the front, by the thread that already
//! watches for that; the end of the game is something Windows says, through
//! a wait on the game's process. Nothing is looked at on a timer, except
//! three times shortly after a game starts, for apps that open their sound
//! again on the new output.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use super::undo::{Sound, Undo};
use super::{Profile, Profiles, program_title};
use crate::peek::games::{GameMatch, game_for};
use crate::peek::window;

/// How long after the last of a game's processes ended the game counts as
/// closed. A game's launcher often ends just before the game itself shows.
const GRACE: Duration = Duration::from_secs(4);
/// When apps are looked at again after a game started.
const LOOKS: [Duration; 3] = [
    Duration::from_secs(2),
    Duration::from_secs(8),
    Duration::from_secs(30),
];
/// The least time between two tries at putting back the volume of an app
/// that was closed when the game ended.
const TRY_AGAIN: Duration = Duration::from_secs(10);
/// How long closing Tiddy waits for everything to be put back.
const CLOSING_WAIT: Duration = Duration::from_secs(2);

/// What the thread is told.
enum Message {
    /// This process now has the window in front.
    Front(u32),
    /// This process, which belongs to the running game, has ended.
    Ended(u32),
    /// The profiles or the Library changed.
    Setup(Profiles, Vec<GameMatch>),
    /// Tiddy is closing: put everything back and say when that is done.
    Closing(Sender<()>),
}

/// The thread's inbox, once it has been started.
static INBOX: Mutex<Option<Sender<Message>>> = Mutex::new(None);
/// Whether the thread wants to hear which program is in front.
static LISTENING: AtomicBool = AtomicBool::new(false);
/// The process last reported as in front.
static LAST_FRONT: AtomicU32 = AtomicU32::new(0);
/// The last thing that happened, for the profile page.
static NEWS: Mutex<Option<News>> = Mutex::new(None);

/// The last thing that happened to a game's profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct News {
    /// The game's Library identifier.
    pub game: String,
    pub text: String,
}

/// What last happened to `game`'s profile, if it was the last one used.
pub fn news(game: &str) -> Option<String> {
    let news = NEWS.lock().unwrap_or_else(PoisonError::into_inner);
    news.as_ref()
        .filter(|news| news.game == game)
        .map(|news| news.text.clone())
}

fn tell(message: Message) {
    let inbox = INBOX.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(inbox) = inbox.as_ref() {
        let _ = inbox.send(message);
    }
}

/// Puts back what a crash left changed, on a thread of its own. Called as
/// Tiddy starts; costs one failed file open when there is nothing to do.
pub fn start(data_dir: &Path) {
    let undo = Undo::load(data_dir);
    if !undo.is_empty() {
        run(data_dir, undo);
    }
}

/// Takes the profiles and the games they belong to, after either changed.
/// The thread is started the first time a profile changes something.
pub fn update(data_dir: &Path, profiles: &Profiles, games: &[crate::model::Game]) {
    let running = INBOX.lock().unwrap_or_else(PoisonError::into_inner).is_some();
    if !running {
        if !profiles.any_changes_sound() {
            return;
        }
        run(data_dir, Undo::default());
    }
    tell(Message::Setup(profiles.clone(), games.iter().map(GameMatch::of).collect()));
}

/// Reports the window in front. Called by the thread that watches it each
/// time it looks; costs one load while no profile is on.
pub fn note_front(front: isize) {
    if !LISTENING.load(Ordering::Relaxed) {
        return;
    }
    let process = window::process_id(front);
    if process == 0 || process == std::process::id() {
        return;
    }
    if LAST_FRONT.swap(process, Ordering::Relaxed) != process {
        tell(Message::Front(process));
    }
}

/// Puts everything back. Called on every way out of Tiddy. If it takes too
/// long, what is left is on disk and is put back at the next start.
pub fn on_exit() {
    let (done, wait) = channel();
    {
        let inbox = INBOX.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(inbox) = inbox.as_ref() else { return };
        if inbox.send(Message::Closing(done)).is_err() {
            return;
        }
    }
    let _ = wait.recv_timeout(CLOSING_WAIT);
}

fn run(data_dir: &Path, undo: Undo) {
    let (inbox, messages) = channel();
    *INBOX.lock().unwrap_or_else(PoisonError::into_inner) = Some(inbox);
    let data_dir = data_dir.to_path_buf();
    crate::quiet::spawn("tiddy-profiles", move || {
        crate::quiet::background_thread();
        let mut keeper = Keeper::new(ThisPc, data_dir, undo);
        keeper.put_back();
        follow(&mut keeper, &messages);
    });
}

fn follow(keeper: &mut Keeper<ThisPc>, messages: &Receiver<Message>) {
    loop {
        let listen = keeper.wants_front();
        if LISTENING.swap(listen, Ordering::Relaxed) != listen && listen {
            // Whatever is in front now counts as new.
            LAST_FRONT.store(0, Ordering::Relaxed);
            crate::quiet::ring();
        }
        *NEWS.lock().unwrap_or_else(PoisonError::into_inner) = keeper.news.clone();
        let message = match keeper.next_wait(Instant::now()) {
            Some(wait) => match messages.recv_timeout(wait) {
                Ok(message) => Some(message),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            },
            None => match messages.recv() {
                Ok(message) => Some(message),
                Err(_) => return,
            },
        };
        let now = Instant::now();
        match message {
            Some(Message::Front(process)) => keeper.front(process, now),
            Some(Message::Ended(process)) => keeper.ended(process, now),
            Some(Message::Setup(profiles, games)) => keeper.setup(profiles, games, now),
            Some(Message::Closing(done)) => {
                keeper.put_back();
                LISTENING.store(false, Ordering::Relaxed);
                let _ = done.send(());
                return;
            }
            None => {}
        }
        keeper.tick(now);
    }
}

/// The processes and the sound of a PC.
trait Pc: Sound {
    /// The full path of a process's program, or nothing.
    fn program_of(&mut self, process: u32) -> String;
    /// Has [`Message::Ended`] sent when the process ends. False if Windows
    /// does not let Tiddy wait for it.
    fn watch(&mut self, process: u32) -> bool;
}

/// The game whose profile is on.
struct Playing {
    game: String,
    name: String,
    profile: Profile,
    /// The game's processes that have had a window in front and still run.
    running: BTreeSet<u32>,
    /// When the last of them ended.
    ended: Option<Instant>,
    /// When to look for apps to turn down again.
    looks: Vec<Instant>,
}

struct Keeper<P> {
    pc: P,
    data_dir: PathBuf,
    profiles: Profiles,
    games: Vec<GameMatch>,
    undo: Undo,
    playing: Option<Playing>,
    /// The process in front.
    front: u32,
    tried: Option<Instant>,
    news: Option<News>,
}

impl<P: Pc> Keeper<P> {
    fn new(pc: P, data_dir: PathBuf, undo: Undo) -> Self {
        Self {
            pc,
            data_dir,
            profiles: Profiles::default(),
            games: Vec::new(),
            undo,
            playing: None,
            front: 0,
            tried: None,
            news: None,
        }
    }

    /// Whether it matters which program is in front.
    fn wants_front(&self) -> bool {
        self.playing.is_some() || !self.undo.is_empty() || self.profiles.any_changes_sound()
    }

    /// How long until something has to be done unasked, or `None`.
    fn next_wait(&self, now: Instant) -> Option<Duration> {
        let playing = self.playing.as_ref()?;
        let over = playing.ended.map(|ended| ended + GRACE);
        over.into_iter()
            .chain(playing.looks.first().copied())
            .min()
            .map(|at| at.saturating_duration_since(now))
    }

    fn setup(&mut self, profiles: Profiles, games: Vec<GameMatch>, now: Instant) {
        self.profiles = profiles;
        self.games = games;
        let changed = self.playing.as_ref().is_some_and(|playing| {
            let profile = self.profiles.get(&playing.game).cloned().unwrap_or_default();
            profile.output != playing.profile.output || profile.quieter != playing.profile.quieter
        });
        if changed && let Some(mut playing) = self.playing.take() {
            // Changed while the game runs: from the old setup to the new.
            self.put_back();
            playing.profile = self.profiles.get(&playing.game).cloned().unwrap_or_default();
            if playing.profile.changes_sound() {
                self.apply(playing, now);
                return;
            }
            self.news = None;
        }
        if self.playing.is_none() {
            self.front(self.front, now);
        }
    }

    fn front(&mut self, process: u32, now: Instant) {
        self.front = process;
        if process == 0 {
            return;
        }
        let program = self.pc.program_of(process);
        let game = game_for(&self.games, &program).map(|game| (game.id.clone(), game.name.clone()));
        if let Some(playing) = &mut self.playing {
            // Another game waits its turn; the one that is running first
            // has the sound until it closes.
            if game.is_some_and(|(id, _)| id == playing.game) {
                if !playing.running.contains(&process) && self.pc.watch(process) {
                    playing.running.insert(process);
                }
                if !playing.running.is_empty() {
                    playing.ended = None;
                }
                // Discord may have been opened since.
                playing.looks.insert(0, now);
            }
            return;
        }
        if !self.undo.is_empty()
            && self.tried.is_none_or(|tried| now.saturating_duration_since(tried) >= TRY_AGAIN)
        {
            self.tried = Some(now);
            self.put_back();
        }
        let Some((id, name)) = game else { return };
        let Some(profile) = self.profiles.get(&id).filter(|profile| profile.changes_sound()) else {
            return;
        };
        let profile = profile.clone();
        if !self.pc.watch(process) {
            // Without knowing when it ends nothing could be put back.
            self.news = Some(News {
                game: id,
                text: "Windows does not say when this game closes, so its setup was left off".to_owned(),
            });
            return;
        }
        let playing = Playing {
            game: id,
            name,
            profile,
            running: BTreeSet::from([process]),
            ended: None,
            looks: Vec::new(),
        };
        self.apply(playing, now);
    }

    /// Turns the setup of `playing` on.
    fn apply(&mut self, mut playing: Playing, now: Instant) {
        playing.looks = LOOKS.iter().map(|after| now + *after).collect();
        let mut problems = Vec::new();
        if let Some(output) = &playing.profile.output
            && let Err(error) = self.undo.use_output(&mut self.pc, &self.data_dir, output)
        {
            problems.push(error);
        }
        if let Err(error) = self.turn_down(&playing.profile) {
            problems.push(error);
        }
        let text = if problems.is_empty() {
            format!("On now, until {} closes", playing.name)
        } else {
            problems.join(". ")
        };
        self.news = Some(News { game: playing.game.clone(), text });
        self.playing = Some(playing);
    }

    fn turn_down(&mut self, profile: &Profile) -> Result<(), String> {
        let Some(app) = &profile.quieter else {
            return Ok(());
        };
        self.undo
            .turn_down(&mut self.pc, &self.data_dir, app)
            .map(|_| ())
            .map_err(|error| format!("{} could not be turned down: {error}", program_title(&app.program)))
    }

    fn ended(&mut self, process: u32, now: Instant) {
        // Other programs can keep an ended process known to Windows, so it
        // would still pass for the game: it must not count as in front.
        if self.front == process {
            self.front = 0;
        }
        if let Some(playing) = &mut self.playing
            && playing.running.remove(&process)
            && playing.running.is_empty()
        {
            playing.ended = Some(now);
        }
    }

    /// Does what has become due.
    fn tick(&mut self, now: Instant) {
        let Some(playing) = &mut self.playing else {
            return;
        };
        if playing.ended.is_some_and(|ended| now.saturating_duration_since(ended) >= GRACE) {
            self.finish(now);
            return;
        }
        let due = playing.looks.iter().any(|at| *at <= now);
        if due {
            playing.looks.retain(|at| *at > now);
            let profile = playing.profile.clone();
            // A failure here was already told when the game started, or is
            // an app closing at this moment.
            let _ = self.turn_down(&profile);
        }
    }

    /// The game has closed.
    fn finish(&mut self, now: Instant) {
        let Some(playing) = self.playing.take() else {
            return;
        };
        self.tried = Some(now);
        self.put_back();
        let text = if self.undo.is_empty() {
            "Everything is back as it was".to_owned()
        } else {
            "The rest goes back when the app is opened again".to_owned()
        };
        self.news = Some(News { game: playing.game, text });
        // Another game may have been in front all along.
        self.front(self.front, now);
    }

    fn put_back(&mut self) {
        // What fails stays on record and is tried again.
        let _ = self.undo.put_back(&mut self.pc, &self.data_dir);
    }
}

/// The PC Tiddy runs on.
struct ThisPc;

impl Sound for ThisPc {
    fn outputs(&mut self) -> Result<Vec<super::Output>, String> {
        crate::sound::outputs()
    }
    fn defaults(&mut self) -> Result<[String; super::undo::ROLES], String> {
        crate::sound::defaults()
    }
    fn set_default(&mut self, role: usize, output: &str) -> Result<(), String> {
        crate::sound::set_default(role, output)
    }
    fn volumes(&mut self) -> Result<Vec<super::undo::AppVolume>, String> {
        crate::sound::volumes()
    }
    fn set_volume(&mut self, device: &str, session: &str, volume: f32) -> Result<(), String> {
        crate::sound::set_volume(device, session, volume)
    }
}

impl Pc for ThisPc {
    fn program_of(&mut self, process: u32) -> String {
        window::program_of(process)
    }

    fn watch(&mut self, process: u32) -> bool {
        use windows::Win32::Foundation::{CloseHandle, HANDLE};
        use windows::Win32::System::Threading::{
            INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
        };
        // The right to wait for the process to end, and nothing else.
        // SAFETY: plain values; the handle is checked before use.
        let Ok(opened) = (unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, process) }) else {
            return false;
        };
        let opened = opened.0 as isize;
        crate::quiet::spawn("tiddy-game-end", move || {
            let opened = HANDLE(opened as *mut _);
            // SAFETY: the handle belongs to this thread, which closes it.
            unsafe {
                WaitForSingleObject(opened, INFINITE);
                let _ = CloseHandle(opened);
            }
            tell(Message::Ended(process));
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::super::Output;
    use super::super::undo::tests::{FakeSound, discord, output, volume};
    use super::super::undo::{AppVolume, ROLES};
    use super::*;

    const LAUNCHER: u32 = 10;
    const GAME: u32 = 11;
    const DESKTOP: u32 = 12;
    const LOCKED: u32 = 13;
    const OTHER: u32 = 14;

    #[derive(Default)]
    struct FakePc {
        sound: FakeSound,
        watched: Vec<u32>,
    }

    impl Sound for FakePc {
        fn outputs(&mut self) -> Result<Vec<Output>, String> {
            self.sound.outputs()
        }
        fn defaults(&mut self) -> Result<[String; ROLES], String> {
            self.sound.defaults()
        }
        fn set_default(&mut self, role: usize, output: &str) -> Result<(), String> {
            self.sound.set_default(role, output)
        }
        fn volumes(&mut self) -> Result<Vec<AppVolume>, String> {
            self.sound.volumes()
        }
        fn set_volume(&mut self, device: &str, session: &str, volume: f32) -> Result<(), String> {
            self.sound.set_volume(device, session, volume)
        }
    }

    impl Pc for FakePc {
        fn program_of(&mut self, process: u32) -> String {
            match process {
                LAUNCHER => "D:\\Games\\Ghosts\\launcher.exe",
                GAME | LOCKED => "D:\\Games\\Ghosts\\bin\\ghosts.exe",
                OTHER => "D:\\Games\\Racing\\racing.exe",
                _ => "C:\\Windows\\explorer.exe",
            }
            .to_owned()
        }
        fn watch(&mut self, process: u32) -> bool {
            self.watched.push(process);
            process != LOCKED
        }
    }

    fn game(id: &str, folder: &str) -> GameMatch {
        GameMatch {
            id: id.into(),
            name: id.into(),
            folder: Some(folder.into()),
            program: None,
            process: None,
        }
    }

    fn headset_and_quiet_discord() -> Profiles {
        let mut profiles = Profiles::default();
        profiles.change("ghosts", |profile| {
            profile.output = Some(output("headset"));
            profile.quieter = Some(discord(45));
        });
        profiles
    }

    fn keeper(dir: &Path, now: Instant) -> Keeper<FakePc> {
        let mut keeper = Keeper::new(FakePc::default(), dir.to_path_buf(), Undo::default());
        let games = vec![game("ghosts", "d:\\games\\ghosts"), game("racing", "d:\\games\\racing")];
        keeper.setup(headset_and_quiet_discord(), games, now);
        keeper
    }

    fn untouched(keeper: &Keeper<FakePc>) -> bool {
        let before = FakeSound::default();
        keeper.pc.sound.defaults == before.defaults && keeper.pc.sound.volumes == before.volumes
    }

    #[test]
    fn windows_says_when_a_real_process_ends() {
        let (inbox, messages) = channel();
        *INBOX.lock().unwrap() = Some(inbox);
        let mut child = std::process::Command::new("cmd")
            .args(["/c", "pause"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        assert!(ThisPc.program_of(child.id()).to_lowercase().ends_with("cmd.exe"));
        assert!(ThisPc.watch(child.id()));
        assert!(messages.recv_timeout(Duration::from_millis(100)).is_err());
        child.kill().unwrap();
        let ended = messages.recv_timeout(Duration::from_secs(5));
        assert!(matches!(ended, Ok(Message::Ended(process)) if process == child.id()));
        child.wait().unwrap();
        *INBOX.lock().unwrap() = None;
    }

    #[test]
    fn a_setup_starts_with_its_game_and_ends_after_it() {
        let dir = tempfile::tempdir().unwrap();
        let start = Instant::now();
        let mut keeper = keeper(dir.path(), start);
        keeper.front(DESKTOP, start);
        assert!(untouched(&keeper));
        assert_eq!(keeper.next_wait(start), None);
        keeper.front(GAME, start);
        assert_eq!(keeper.pc.sound.defaults[0], "headset");
        assert_eq!(keeper.pc.sound.volumes[0].volume, 0.45);
        // Going to the desktop during the game changes nothing.
        keeper.front(DESKTOP, start);
        assert_eq!(keeper.pc.sound.defaults[0], "headset");
        // After the last look there is nothing to wake up for.
        let later = start + Duration::from_secs(60);
        keeper.tick(later);
        assert_eq!(keeper.next_wait(later), None);
        keeper.ended(GAME, later);
        keeper.tick(later);
        assert_eq!(keeper.next_wait(later), Some(GRACE));
        assert_eq!(keeper.pc.sound.defaults[0], "headset");
        keeper.tick(later + GRACE);
        assert!(untouched(&keeper));
        assert!(keeper.playing.is_none());
    }

    #[test]
    fn a_launcher_that_hands_over_does_not_end_the_setup() {
        let dir = tempfile::tempdir().unwrap();
        let start = Instant::now();
        let mut keeper = keeper(dir.path(), start);
        keeper.front(LAUNCHER, start);
        keeper.ended(LAUNCHER, start);
        let second = start + Duration::from_secs(1);
        keeper.front(GAME, second);
        keeper.tick(second + GRACE);
        assert!(keeper.playing.is_some());
        keeper.ended(GAME, second + GRACE);
        keeper.tick(second + GRACE * 2);
        assert!(untouched(&keeper));
        assert_eq!(keeper.pc.watched, [LAUNCHER, GAME]);
    }

    #[test]
    fn an_app_opened_during_the_game_is_turned_down_too() {
        let dir = tempfile::tempdir().unwrap();
        let start = Instant::now();
        let mut keeper = keeper(dir.path(), start);
        keeper.front(GAME, start);
        keeper.pc.sound.volumes.push(volume("headset", "discord.exe", 0.8));
        keeper.tick(start + LOOKS[0]);
        assert_eq!(keeper.pc.sound.volumes[2].volume, 0.45);
        let end = start + LOOKS[0];
        keeper.ended(GAME, end);
        keeper.tick(end + GRACE);
        assert_eq!(keeper.pc.sound.volumes[2].volume, 0.8);
    }

    #[test]
    fn a_game_tiddy_cannot_wait_for_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let start = Instant::now();
        let mut keeper = keeper(dir.path(), start);
        keeper.front(LOCKED, start);
        assert!(untouched(&keeper));
        assert!(keeper.playing.is_none());
        assert!(keeper.news.is_some());
    }

    #[test]
    fn a_change_during_the_game_takes_the_place_of_the_old_setup() {
        let dir = tempfile::tempdir().unwrap();
        let start = Instant::now();
        let mut keeper = keeper(dir.path(), start);
        keeper.front(GAME, start);
        let mut profiles = headset_and_quiet_discord();
        profiles.change("ghosts", |profile| profile.output = None);
        let games = keeper.games.clone();
        keeper.setup(profiles, games.clone(), start);
        assert_eq!(keeper.pc.sound.defaults, FakeSound::default().defaults);
        assert_eq!(keeper.pc.sound.volumes[0].volume, 0.45);
        keeper.setup(Profiles::default(), games, start);
        assert!(untouched(&keeper));
        assert!(!keeper.wants_front());
    }

    #[test]
    fn the_second_of_two_games_gets_its_setup_when_the_first_closes() {
        let dir = tempfile::tempdir().unwrap();
        let start = Instant::now();
        let mut keeper = keeper(dir.path(), start);
        let mut profiles = headset_and_quiet_discord();
        profiles.change("racing", |profile| {
            profile.quieter = Some(super::super::Quieter { program: "brave.exe".into(), percent: 20 });
        });
        let games = keeper.games.clone();
        keeper.setup(profiles, games, start);
        keeper.front(GAME, start);
        keeper.front(OTHER, start);
        assert_eq!(keeper.pc.sound.volumes[1].volume, 1.0);
        keeper.ended(GAME, start);
        keeper.tick(start + GRACE);
        assert_eq!(keeper.pc.sound.defaults, FakeSound::default().defaults);
        assert_eq!(keeper.pc.sound.volumes[0].volume, 0.9);
        assert_eq!(keeper.pc.sound.volumes[1].volume, 0.2);
    }

    #[test]
    fn a_volume_left_over_is_tried_again_but_not_on_every_change() {
        let dir = tempfile::tempdir().unwrap();
        let start = Instant::now();
        let mut keeper = keeper(dir.path(), start);
        keeper.front(GAME, start);
        let closed = keeper.pc.sound.volumes.remove(0);
        keeper.ended(GAME, start);
        let end = start + GRACE;
        keeper.tick(end);
        assert!(keeper.wants_front());
        keeper.pc.sound.volumes.push(closed);
        keeper.front(DESKTOP, end);
        assert_eq!(keeper.pc.sound.volumes[1].volume, 0.45);
        keeper.front(DESKTOP, end + TRY_AGAIN);
        assert_eq!(keeper.pc.sound.volumes[1].volume, 0.9);
    }
}
