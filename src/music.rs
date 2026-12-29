//! What is playing on this PC, as Windows itself knows it from the player's
//! own report, and its three buttons. A thread listens while the pill is
//! under the pointer or the panel is on screen, and only then. Windows calls
//! it when something changes, so nothing is looked at on a clock. Nothing
//! is kept or sent anywhere.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use windows::Foundation::TypedEventHandler;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Storage::Streams::{Buffer, DataReader, InputStreamOptions};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};

use crate::diagnostics::{Kind, note, unexpected};

/// How long to wait after a change before reading: a player that moves on
/// to another song says so in several steps.
const GATHER: Duration = Duration::from_millis(40);
/// The longest wait for an answer from Windows or a player.
const PATIENCE: Duration = Duration::from_secs(2);
/// The largest cover read, in bytes, and the largest side of one, in pixels.
const COVER_BYTES: u64 = 8 * 1024 * 1024;
const COVER_SIDE: u32 = 4096;
/// The size a cover is kept at, in pixels: enough for the panel's top bar
/// on a display at 200 %.
const COVER: u32 = 72;

/// A button of the player's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    Previous,
    /// Play, or pause.
    Toggle,
    Next,
}

/// A song's cover: a square of `COVER` pixels.
#[derive(Debug, PartialEq, Eq)]
pub struct Cover {
    pub side: usize,
    pub rgba: Vec<u8>,
}

/// What is playing, or paused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Song {
    pub title: String,
    pub artist: String,
    pub cover: Option<Arc<Cover>>,
    pub playing: bool,
    pub can_go_back: bool,
    pub can_toggle: bool,
    pub can_skip: bool,
    /// The player is Spotifast, which can be asked for its window.
    pub spotifast: bool,
}

impl Song {
    pub fn can(&self, press: Press) -> bool {
        match press {
            Press::Previous => self.can_go_back,
            Press::Toggle => self.can_toggle,
            Press::Next => self.can_skip,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Order {
    Press(Press),
    /// It was paused or went on, or its buttons changed.
    State,
    /// Another song, or more is known about this one.
    Words,
    /// Another player is the one Windows means now.
    Player,
    Stop,
}

/// What the thread has to say.
pub enum News {
    Song(Option<Song>),
    /// The player did not do what a button asked.
    Refused,
}

/// The running thread. Letting this go ends it.
pub struct Player {
    orders: Sender<Order>,
    pub news: Receiver<News>,
}

impl Player {
    /// Starts the thread, which calls `wake` whenever it has news. With
    /// `pretend` it plays two made-up songs and leaves this PC's player be.
    pub fn start(pretend: bool, wake: impl Fn() + Send + 'static) -> Self {
        let (orders, taken) = channel();
        let (tell, news) = channel();
        let bell = orders.clone();
        crate::quiet::spawn("tiddy-music", move || {
            let say = |text: News| {
                let _ = tell.send(text);
                wake();
            };
            if pretend {
                rehearse(&taken, say);
            } else {
                run(&taken, &bell, say);
            }
        });
        Self { orders, news }
    }

    pub fn press(&self, press: Press) {
        let _ = self.orders.send(Order::Press(press));
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.orders.send(Order::Stop);
    }
}

/// Two made-up songs, for a test copy.
fn rehearse(orders: &Receiver<Order>, say: impl Fn(News)) {
    let made_up = |second: bool, playing: bool| {
        let (title, artist) = if second {
            (
                "A Very Long Song Title That Does Not Fit (Live)",
                "Someone feat. Someone Else",
            )
        } else {
            ("Harbour Lights", "Sample Artist")
        };
        let side = COVER as usize;
        let shade = if second { [74, 44, 64] } else { [31, 59, 77] };
        let rgba = (0..side * side).flat_map(|at| {
            let (x, y) = ((at % side) as f32, (at / side) as f32);
            let sun = (x - 45.0).hypot(y - 29.0) < 16.0;
            let [r, g, b] = if sun { [224, 164, 88] } else { shade };
            [r, g, b, 255]
        });
        let rgba = rgba.collect();
        Song {
            title: title.to_owned(),
            artist: artist.to_owned(),
            cover: Some(Arc::new(Cover { side, rgba })),
            playing,
            can_go_back: second,
            can_toggle: true,
            can_skip: !second,
            spotifast: !second,
        }
    };
    let (mut second, mut playing) = (false, true);
    say(News::Song(Some(made_up(second, playing))));
    while let Ok(order) = orders.recv() {
        match order {
            Order::Press(Press::Previous) => second = false,
            Order::Press(Press::Next) => second = true,
            Order::Press(Press::Toggle) => playing = !playing,
            Order::Stop => return,
            Order::State | Order::Words | Order::Player => {}
        }
        say(News::Song(Some(made_up(second, playing))));
    }
}

fn run(orders: &Receiver<Order>, bell: &Sender<Order>, say: impl Fn(News)) {
    // SAFETY: COM is started for this thread and, if that worked, ended
    // after everything made in `listen` has been let go.
    let started = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    listen(orders, bell, say);
    if started {
        // SAFETY: pairs with the start above.
        unsafe { CoUninitialize() };
    }
}

fn listen(orders: &Receiver<Order>, bell: &Sender<Order>, say: impl Fn(News)) {
    let asked = Manager::RequestAsync();
    let Some(manager) = asked.ok().and_then(|asked| {
        wait(|tell| {
            asked.when(move |answer| {
                let _ = tell.send(answer);
            })
        })
    }) else {
        unexpected(Kind::Sound, || {
            "Windows did not say what plays music".to_owned()
        });
        return;
    };
    let tell = bell.clone();
    let changed = manager.CurrentSessionChanged(&TypedEventHandler::new(move |_, _| {
        let _ = tell.send(Order::Player);
        Ok(())
    }));
    let mut ear = Ear::open(&manager, bell);
    let mut song = ear.as_ref().and_then(|ear| read(&ear.session, None));
    say(News::Song(song.clone()));
    while let Ok(first) = orders.recv() {
        if !matches!(first, Order::Press(_) | Order::Stop) {
            std::thread::sleep(GATHER);
        }
        let mut waiting = vec![first];
        waiting.extend(orders.try_iter());
        // A button pressed just before the panel closed still counts.
        for order in &waiting {
            if let (Order::Press(press), Some(ear)) = (order, &ear)
                && !carry_out(&ear.session, *press)
            {
                note(Kind::Sound, || {
                    format!("the music player refused {press:?}")
                });
                say(News::Refused);
            }
        }
        if waiting.contains(&Order::Stop) {
            break;
        }
        if waiting.contains(&Order::Player) {
            drop(ear);
            ear = Ear::open(&manager, bell);
        }
        // The words and the cover are read again only when they changed.
        let known = song
            .as_ref()
            .filter(|_| !waiting.contains(&Order::Player) && !waiting.contains(&Order::Words));
        let read = ear.as_ref().and_then(|ear| read(&ear.session, known));
        if read != song {
            song = read;
            say(News::Song(song.clone()));
        }
    }
    drop(ear);
    if let Ok(token) = changed {
        let _ = manager.RemoveCurrentSessionChanged(token);
    }
}

/// The answer to something asked of Windows, or `None` if it failed or
/// took too long. `ask` says where the answer goes.
fn wait<T>(
    ask: impl FnOnce(Sender<windows::core::Result<T>>) -> windows::core::Result<()>,
) -> Option<T> {
    let (tell, answer) = channel();
    ask(tell).ok()?;
    answer.recv_timeout(PATIENCE).ok()?.ok()
}

/// A player that is listened to. Letting it go stops the listening.
struct Ear {
    session: Session,
    state: Option<i64>,
    words: Option<i64>,
}

impl Ear {
    /// Listens to the player Windows takes for the current one, if any.
    fn open(manager: &Manager, bell: &Sender<Order>) -> Option<Self> {
        let session = manager.GetCurrentSession().ok()?;
        let tell = bell.clone();
        let state = session.PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| {
            let _ = tell.send(Order::State);
            Ok(())
        }));
        let tell = bell.clone();
        let words = session.MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| {
            let _ = tell.send(Order::Words);
            Ok(())
        }));
        Some(Self {
            session,
            state: state.ok(),
            words: words.ok(),
        })
    }
}

impl Drop for Ear {
    fn drop(&mut self) {
        if let Some(token) = self.state {
            let _ = self.session.RemovePlaybackInfoChanged(token);
        }
        if let Some(token) = self.words {
            let _ = self.session.RemoveMediaPropertiesChanged(token);
        }
    }
}

/// What `session` has on. With `known`, only whether it plays and which
/// buttons it takes is read; the rest is as it was.
fn read(session: &Session, known: Option<&Song>) -> Option<Song> {
    let info = session.GetPlaybackInfo().ok()?;
    let status = info.PlaybackStatus().ok()?;
    if status == Status::Closed || status == Status::Stopped {
        return None;
    }
    let controls = info.Controls().ok()?;
    let mut song = match known {
        Some(known) => known.clone(),
        None => words(session)?,
    };
    song.playing = status == Status::Playing;
    song.can_go_back = controls.IsPreviousEnabled().unwrap_or(false);
    song.can_toggle = controls.IsPlayPauseToggleEnabled().unwrap_or(false);
    song.can_skip = controls.IsNextEnabled().unwrap_or(false);
    Some(song)
}

/// The song's name, artist and cover. `None` if it has no name.
fn words(session: &Session) -> Option<Song> {
    let asked = session.TryGetMediaPropertiesAsync().ok()?;
    let told = wait(|tell| {
        asked.when(move |answer| {
            let _ = tell.send(answer);
        })
    })?;
    let title = one_line(&told.Title().ok()?.to_string_lossy());
    if title.is_empty() {
        return None;
    }
    let artist = told.Artist().unwrap_or_default();
    Some(Song {
        title,
        artist: one_line(&artist.to_string_lossy()),
        cover: cover_bytes(&told)
            .and_then(|bytes| cover(&bytes))
            .map(Arc::new),
        playing: false,
        can_go_back: false,
        can_toggle: false,
        can_skip: false,
        spotifast: session
            .SourceAppUserModelId()
            .is_ok_and(|id| crate::spotifast::is_player(&id.to_string_lossy())),
    })
}

/// A player's text as one line of a sensible length: a web page can put
/// anything there.
fn one_line(text: &str) -> String {
    let text = text
        .chars()
        .take(200)
        .map(|c| if c.is_control() { ' ' } else { c });
    text.collect::<String>().trim().to_owned()
}

/// The picture the player gave with the song, as it was given.
fn cover_bytes(
    told: &windows::Media::Control::GlobalSystemMediaTransportControlsSessionMediaProperties,
) -> Option<Vec<u8>> {
    let asked = told.Thumbnail().ok()?.OpenReadAsync().ok()?;
    wait(|tell| {
        asked.when(move |answer| {
            let _ = tell.send(answer.map(drop));
        })
    })?;
    let stream = asked.GetResults().ok()?;
    let size = stream.Size().ok()?;
    if size == 0 || size > COVER_BYTES {
        return None;
    }
    let size = u32::try_from(size).ok()?;
    let room = Buffer::Create(size).ok()?;
    let asked = stream
        .ReadAsync(&room, size, InputStreamOptions::None)
        .ok()?;
    wait(|tell| {
        asked.when(move |answer| {
            let _ = tell.send(answer.and_then(|filled| {
                let mut bytes = vec![0; filled.Length()? as usize];
                DataReader::FromBuffer(&filled)?.ReadBytes(&mut bytes)?;
                Ok(bytes)
            }));
        })
    })
}

/// The middle of a picture, as a small square. `None` for what is no
/// picture or is too large to be a cover.
fn cover(bytes: &[u8]) -> Option<Cover> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(COVER_SIDE);
    limits.max_image_height = Some(COVER_SIDE);
    reader.limits(limits);
    let small =
        reader
            .decode()
            .ok()?
            .resize_to_fill(COVER, COVER, image::imageops::FilterType::Triangle);
    Some(Cover {
        side: COVER as usize,
        rgba: small.into_rgba8().into_raw(),
    })
}

/// Presses a button of `session`. False if the player did not take it.
fn carry_out(session: &Session, press: Press) -> bool {
    let asked = match press {
        Press::Previous => session.TrySkipPreviousAsync(),
        Press::Toggle => session.TryTogglePlayPauseAsync(),
        Press::Next => session.TrySkipNextAsync(),
    };
    asked
        .ok()
        .and_then(|asked| {
            wait(|tell| {
                asked.when(move |answer| {
                    let _ = tell.send(answer);
                })
            })
        })
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn next_song(player: &Player) -> Option<Song> {
        match player.news.recv_timeout(Duration::from_secs(8)) {
            Ok(News::Song(song)) => song,
            Ok(News::Refused) => panic!("the player refused"),
            Err(error) => panic!("no news: {error}"),
        }
    }

    #[test]
    fn made_up_songs_take_the_buttons() {
        let player = Player::start(true, || {});
        let first = next_song(&player).unwrap();
        assert!(first.playing && first.can(Press::Next) && !first.can(Press::Previous));
        player.press(Press::Toggle);
        assert!(!next_song(&player).unwrap().playing);
        player.press(Press::Next);
        let second = next_song(&player).unwrap();
        assert!(second.title != first.title && !second.playing);
    }

    #[test]
    fn a_cover_becomes_a_small_square_and_nonsense_none() {
        let wide = image::RgbImage::from_pixel(300, 100, image::Rgb([200, 10, 10]));
        let mut png = Vec::new();
        wide.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let small = cover(&png).unwrap();
        assert_eq!(small.rgba.len(), small.side * small.side * 4);
        assert_eq!(small.rgba[..4], [200, 10, 10, 255]);
        assert_eq!(cover(b"not a picture"), None);
        let vast = image::GrayImage::new(COVER_SIDE + 1, 1);
        let mut png = Vec::new();
        vast.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        assert_eq!(cover(&png), None);
    }

    #[test]
    fn a_players_text_is_one_line_of_sensible_length() {
        assert_eq!(one_line("  a\nb\u{7}  "), "a b");
        assert_eq!(one_line(&"x".repeat(5000)).len(), 200);
    }

    /// Needs the silent test player to be running (`silent-player.ps1` in
    /// the work folder), and touches no other: it stops if the player
    /// Windows means is not that one.
    #[test]
    #[ignore = "needs the silent test player"]
    fn the_silent_player_is_read_and_takes_the_buttons() {
        let player = Player::start(false, || {});
        let song = next_song(&player).expect("nothing is playing");
        assert!(song.title.starts_with("Tiddy test song"), "another player");
        println!(
            "read: {} by {}, playing={}, cover={}",
            song.title,
            song.artist,
            song.playing,
            song.cover.is_some()
        );
        assert!(song.playing && song.can(Press::Toggle));
        let until = |right: &dyn Fn(&Song) -> bool| {
            (0..20).any(|_| next_song(&player).is_some_and(|song| right(&song)))
        };
        player.press(Press::Toggle);
        assert!(until(&|song| !song.playing));
        println!("paused");
        player.press(Press::Toggle);
        assert!(until(&|song| song.playing));
        println!("playing again");
        if song.can(Press::Next) {
            player.press(Press::Next);
            assert!(until(&|now| now.title != song.title));
            println!("next song");
        }
    }
}
