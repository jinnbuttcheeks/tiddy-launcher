//! What the "Others hear" page works with: a thread that opens what is sent,
//! keeps an eye on it and ends it when it must. The mixing itself has its
//! own thread, which this one never holds up.
//!
//! It is there only while the page is on screen or something is being sent.
//! Which apps are sent is never saved, and is forgotten when sending ends.

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Media::Audio::{eCapture, eRender};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_NOREPEAT, RegisterHotKey,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetMessageW, MSG, PostThreadMessageW, WM_HOTKEY, WM_QUIT,
};

use super::cable::{self, Cable, End};
use super::engine::{MuteAll, Raise, Router};
use super::open::{Input, Process};
use super::{make_up, may_send, objection, open, sources};
use crate::diagnostics::{Kind, note, unexpected};
use crate::mixer::{Line, Mix, Mixer, News, OnVolume};
use crate::sound::{self, Level};

/// How often the levels are read while they are on screen.
const METERS: Duration = Duration::from_millis(50);
/// How often to look whether everything is still there.
const LOOK: Duration = Duration::from_secs(2);
/// An app is first sent at half its volume, to stay below a voice.
const FIRST: Level = Level {
    percent: 50,
    muted: false,
};
const FULL: Level = Level {
    percent: 100,
    muted: false,
};

/// How it is with the virtual microphone.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Ready {
    #[default]
    Looking,
    Missing,
    /// Its two ends are set differently, which spoils the sound.
    Unmatched,
    Yes,
}

/// An app that is being sent.
#[derive(Debug, Clone, PartialEq)]
pub struct Sent {
    pub program: String,
    /// It is muted or at 0 in Windows, so there is nothing to send.
    pub silent_here: bool,
    pub peak: f32,
}

/// Everything the page and the pill show.
#[derive(Debug, Clone, PartialEq)]
pub struct State {
    pub ready: Ready,
    /// What other programs call the virtual microphone.
    pub cable: String,
    /// The format its microphone must have, in Windows' words.
    pub format: String,
    /// The real microphones, by identifier and name.
    pub microphones: Vec<(String, String)>,
    /// The one that is the voice, by identifier.
    pub voice: Option<String>,
    /// `voice` has been chosen, be it that there is none.
    pub voice_chosen: bool,
    /// It was chosen, but is not there now.
    pub voice_gone: bool,
    pub voice_level: Level,
    pub voice_peak: f32,
    pub on: bool,
    pub muted: bool,
    pub apps: Vec<Sent>,
    /// The volumes chosen so far, kept while an app is not sent.
    pub levels: Vec<(String, Level)>,
    /// The shortcut that mutes everything, if it could be had.
    pub shortcut: Option<String>,
    /// What last went wrong, and how many times something has.
    pub trouble: (u32, String),
}

impl Default for State {
    fn default() -> Self {
        Self {
            ready: Ready::Looking,
            cable: String::new(),
            format: String::new(),
            microphones: Vec::new(),
            voice: None,
            voice_chosen: false,
            voice_gone: false,
            voice_level: FULL,
            voice_peak: 0.0,
            on: false,
            muted: false,
            apps: Vec::new(),
            levels: Vec::new(),
            shortcut: None,
            trouble: (0, String::new()),
        }
    }
}

impl State {
    /// The choices worth keeping when the thread ends: the voice and the
    /// volumes, but nothing about what was sent.
    pub fn choices(&self) -> Self {
        Self {
            voice: self.voice.clone().filter(|_| self.voice_chosen),
            voice_chosen: self.voice_chosen,
            voice_level: self.voice_level,
            levels: self.levels.clone(),
            ..Self::default()
        }
    }

    /// How loud others hear `program`, or would.
    pub fn level(&self, program: &str) -> Level {
        self.levels
            .iter()
            .find(|(known, _)| known == program)
            .map_or(FIRST, |(_, level)| *level)
    }

    pub fn sent(&self, program: &str) -> Option<&Sent> {
        self.apps.iter().find(|app| app.program == program)
    }

    /// Whether others hear an app at this moment.
    pub fn apps_heard(&self) -> bool {
        self.on
            && !self.muted
            && self.apps.iter().any(|app| {
                let level = self.level(&app.program);
                !app.silent_here && !level.muted && level.percent > 0
            })
    }
}

enum Order {
    /// Something may have changed.
    Look,
    /// Whether the page is on screen.
    Watch(bool),
    Start,
    Stop,
    Mute,
    Voice(Option<String>),
    VoiceLevel(Level),
    Send(String),
    Unsend(String),
    Level(String, Level),
    /// Test hook: act as if the virtual microphone were set up.
    PretendReady,
    End,
}

/// The running thread. Letting this go ends it, and all sending with it.
pub struct Service {
    orders: Sender<Order>,
    state: Arc<Mutex<State>>,
}

impl Service {
    /// Starts the thread, which calls `wake` when there is something new to
    /// show, from the choices made `before`. With `pretend` it sends nothing
    /// and only acts as if it did.
    pub fn start(
        pretend: bool,
        shortcut: &str,
        before: &State,
        wake: impl Fn() + Send + 'static,
    ) -> Self {
        let (orders, taken) = channel();
        let choices = before.choices();
        let state = Arc::new(Mutex::new(choices.clone()));
        let mut worker = Worker {
            pc: Box::new(ThisPc),
            shown: state.clone(),
            state: choices,
            wake: Box::new(wake),
            bell: orders.clone(),
            shortcut: shortcut.to_owned(),
            pretend,
            pretend_ready: false,
            watched: true,
            cable: None,
            live: None,
        };
        crate::quiet::spawn("tiddy-sender", move || {
            // SAFETY: COM is started for this thread and, if that worked,
            // ended after everything opened here has been let go.
            let started = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
            worker.run(&taken);
            drop(worker);
            if started {
                // SAFETY: pairs with the start above.
                unsafe { CoUninitialize() };
            }
        });
        Self { orders, state }
    }

    pub fn state(&self) -> State {
        self.state
            .lock()
            .map(|state| state.clone())
            .unwrap_or_default()
    }

    fn order(&self, order: Order) {
        let _ = self.orders.send(order);
    }
    /// Says whether the page is on screen, which has the levels read.
    pub fn watch(&self, watched: bool) {
        self.order(Order::Watch(watched));
    }
    /// Test hook: a service that pretends has a virtual microphone.
    pub fn pretend_ready(&self) {
        self.order(Order::PretendReady);
    }
    pub fn turn_on(&self) {
        self.order(Order::Start);
    }
    pub fn turn_off(&self) {
        self.order(Order::Stop);
    }
    /// Has others hear nothing, or hear again.
    pub fn mute(&self) {
        self.order(Order::Mute);
    }
    pub fn voice(&self, microphone: Option<String>) {
        self.order(Order::Voice(microphone));
    }
    pub fn voice_level(&self, to: Level) {
        self.order(Order::VoiceLevel(to));
    }
    pub fn send(&self, program: String) {
        self.order(Order::Send(program));
    }
    pub fn unsend(&self, program: String) {
        self.order(Order::Unsend(program));
    }
    pub fn level(&self, program: String, to: Level) {
        self.order(Order::Level(program, to));
    }
}

#[cfg(test)]
impl Service {
    /// One without a thread, which has only this to say.
    pub fn silent(state: State) -> Self {
        Self {
            orders: channel().0,
            state: Arc::new(Mutex::new(state)),
        }
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        self.order(Order::End);
    }
}

/// What the thread asks of this PC, so that its decisions can be tested
/// without any sound device.
trait Pc: Send {
    /// The outputs and the microphones that are on.
    fn ends(&self) -> windows::core::Result<(Vec<End>, Vec<End>)>;
    fn default_microphone(&self) -> Option<String>;
    fn microphone(&self, id: &str) -> windows::core::Result<Input>;
    fn processes(&self) -> Vec<Process>;
    /// The processes of `program` that have sound open.
    fn sounding(&self, program: &str) -> Result<Vec<u32>, String>;
    /// The sound of a process and all it started.
    fn sound_of(&self, process: u32) -> windows::core::Result<Input>;
}

struct ThisPc;

impl Pc for ThisPc {
    fn ends(&self) -> windows::core::Result<(Vec<End>, Vec<End>)> {
        Ok((open::ends(eRender)?, open::ends(eCapture)?))
    }
    fn default_microphone(&self) -> Option<String> {
        open::default_microphone()
    }
    fn microphone(&self, id: &str) -> windows::core::Result<Input> {
        open::microphone(id)
    }
    fn processes(&self) -> Vec<Process> {
        open::processes()
    }
    fn sounding(&self, program: &str) -> Result<Vec<u32>, String> {
        sound::processes_of(program)
    }
    fn sound_of(&self, process: u32) -> windows::core::Result<Input> {
        open::process(process)
    }
}

/// The apps sent, for the call from Windows that tells of a new volume.
type Raises = Arc<Mutex<Vec<Told>>>;

/// One of them.
struct Told {
    program: String,
    raise: Raise,
    /// The most that call said it may be raised, and when.
    most: Option<(f32, Instant)>,
}

/// How long that counts for more than the volumes as last read, which are
/// read again a moment after it.
const TOLD: Duration = Duration::from_secs(1);

/// What is open while something is sent.
struct Live {
    router: Router,
    /// The output that is played into.
    cable: String,
    /// Whether the cable was set up as it should be when this began.
    matched: bool,
    raises: Raises,
    mute: MuteAll,
    /// Tells of changes to this PC's volumes and devices.
    mixer: Mixer,
    /// The volumes in Windows, as last told.
    here: Vec<(String, Level)>,
    voice: Option<u32>,
    /// What every app sent is taken from: its name, a process and the source.
    /// Several apps of one name have one each.
    apps: Vec<(String, u32, u32)>,
    /// Whether the cable was not among the devices when last looked.
    missing: bool,
    _shortcut: Option<Shortcut>,
}

struct Worker {
    pc: Box<dyn Pc>,
    shown: Arc<Mutex<State>>,
    state: State,
    wake: Box<dyn Fn() + Send>,
    bell: Sender<Order>,
    shortcut: String,
    pretend: bool,
    pretend_ready: bool,
    watched: bool,
    cable: Option<Cable>,
    live: Option<Live>,
}

fn gain(level: Level) -> f32 {
    if level.muted {
        0.0
    } else {
        f32::from(level.percent.min(100)) / 100.0
    }
}

impl Worker {
    fn run(&mut self, orders: &Receiver<Order>) {
        self.look_at_devices();
        self.publish();
        let mut looked = Instant::now();
        loop {
            let meters = self.watched && self.state.on;
            let first = if self.watched || self.state.on {
                match orders.recv_timeout(if meters { METERS } else { LOOK }) {
                    Ok(order) => Some(order),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            } else {
                match orders.recv() {
                    Ok(order) => Some(order),
                    Err(_) => return,
                }
            };
            let mut check = false;
            for order in first.into_iter().chain(orders.try_iter()) {
                match order {
                    Order::End => return,
                    Order::Look => check = true,
                    order => self.carry_out(order),
                }
            }
            if check || looked.elapsed() >= LOOK {
                looked = Instant::now();
                self.check();
            }
            if meters {
                self.read_meters();
            }
            // Until then Windows shows a microphone that was let go as in use.
            if let Some(live) = &self.live {
                live.router.close_returned();
            }
            self.publish();
        }
    }

    fn publish(&mut self) {
        if let Some(live) = &self.live {
            self.state.muted = live.mute.is_on();
        }
        let Ok(mut shown) = self.shown.lock() else {
            return;
        };
        if *shown != self.state {
            shown.clone_from(&self.state);
            drop(shown);
            (self.wake)();
        }
    }

    fn complain(&mut self, text: impl Into<String>) {
        self.state.trouble = (self.state.trouble.0 + 1, text.into());
    }

    /// Finds the microphones and the virtual cable.
    fn look_at_devices(&mut self) {
        let before = (self.state.ready, self.state.microphones.len());
        let (outputs, microphones) = match self.pc.ends() {
            Ok(ends) => ends,
            Err(error) => {
                note(Kind::Sound, || {
                    format!(
                        "the sound devices could not be read: {:#010x}",
                        error.code().0
                    )
                });
                // No answer does not mean that what is in use went away.
                if self.live.is_some() {
                    return;
                }
                Default::default()
            }
        };
        // Another cable that turns up is not the one that is played into.
        let in_use = self.live.as_ref().map(|live| &live.cable);
        self.cable = cable::find(&outputs, &microphones)
            .into_iter()
            .find(|cable| in_use.is_none_or(|id| *id == cable.input.id));
        self.state.ready = match &self.cable {
            None => Ready::Missing,
            Some(cable) if !cable.is_ready() => Ready::Unmatched,
            Some(_) => Ready::Yes,
        };
        if self.pretend_ready {
            self.state.ready = Ready::Yes;
        }
        self.state.cable = self
            .cable
            .as_ref()
            .map(|cable| cable.microphone.name.clone())
            .unwrap_or_default();
        self.state.format = self
            .cable
            .as_ref()
            .map(|cable| cable.input.format())
            .unwrap_or_default();
        self.state.microphones = microphones
            .into_iter()
            .filter(|end| !cable::is_cable(&end.name))
            .map(|end| (end.id, end.name))
            .collect();
        if !self.state.voice_chosen && !self.state.on {
            let usual = self.pc.default_microphone();
            let real = &self.state.microphones;
            self.state.voice = real
                .iter()
                .find(|(id, _)| Some(id) == usual.as_ref())
                .or(real.first())
                .map(|(id, _)| id.clone());
        }
        self.state.voice_gone = self
            .state
            .voice
            .as_ref()
            .is_some_and(|voice| !self.state.microphones.iter().any(|(id, _)| id == voice));
        let after = (self.state.ready, self.state.microphones.len());
        if after != before {
            note(Kind::Sound, || {
                format!(
                    "virtual microphone {:?}, {} real microphones",
                    after.0, after.1
                )
            });
        }
    }

    fn carry_out(&mut self, order: Order) {
        match order {
            Order::Look | Order::End => {}
            Order::Watch(watched) => {
                self.watched = watched;
                if watched && !self.state.on {
                    self.look_at_devices();
                }
            }
            Order::PretendReady => {
                self.pretend_ready = self.pretend;
                self.look_at_devices();
            }
            Order::Start => {
                if !self.state.on
                    && let Err(error) = self.start()
                {
                    self.stop();
                    unexpected(Kind::Sound, || format!("sending did not start: {error}"));
                    self.complain(error);
                }
            }
            Order::Stop => {
                if self.state.on {
                    note(Kind::Sound, || "sending was turned off".to_owned());
                }
                self.stop();
            }
            Order::Mute if self.state.on => match &self.live {
                Some(live) => live.mute.flip(),
                None => self.state.muted = !self.state.muted,
            },
            Order::Mute => {}
            Order::Voice(voice) => {
                if self.state.voice == voice {
                    self.state.voice_chosen = true;
                    return;
                }
                self.state.voice = voice;
                self.state.voice_chosen = true;
                self.state.voice_gone = false;
                self.close_voice();
                self.begin_voice();
            }
            Order::VoiceLevel(to) => {
                self.state.voice_level = to;
                if let Some(live) = &self.live
                    && let Some(id) = live.voice
                {
                    live.router.set_volume(id, gain(to));
                }
            }
            Order::Send(program) => {
                if let Err(error) = self.send(&program) {
                    note(Kind::Sound, || format!("{program} is not sent: {error}"));
                    self.complain(error);
                }
            }
            Order::Unsend(program) => self.unsend(&program),
            Order::Level(program, to) => {
                match self
                    .state
                    .levels
                    .iter_mut()
                    .find(|(known, _)| *known == program)
                {
                    Some((_, level)) => *level = to,
                    None => self.state.levels.push((program, to)),
                }
                self.set_volumes();
            }
        }
    }

    fn start(&mut self) -> Result<(), String> {
        self.look_at_devices();
        let cable = match (&self.cable, self.state.ready) {
            (Some(cable), Ready::Yes) => cable.clone(),
            // The tests look at the sending, not at how it sounds.
            (Some(cable), _) if cfg!(test) => cable.clone(),
            (Some(_), _) => return Err("The virtual microphone has to be set up first".to_owned()),
            (None, _) => return Err("This PC has no virtual microphone".to_owned()),
        };
        self.state.trouble.1.clear();
        if self.pretend {
            self.state.on = true;
            self.state.shortcut = Some(self.shortcut.clone());
            return Ok(());
        }
        // Otherwise everything this PC plays would be sent, asked or not.
        if sound::defaults()?.contains(&cable.input.id) {
            return Err(LOOPED.to_owned());
        }
        let router = Router::start(&cable.input.id)?;
        let mute = router.mute_all();
        let bell = self.bell.clone();
        let shortcut = Shortcut::start(&self.shortcut, mute.clone(), self.bell.clone());
        self.state.shortcut = shortcut.is_some().then(|| self.shortcut.clone());
        let raises = Raises::default();
        self.begin(Live {
            router,
            cable: cable.input.id,
            matched: self.state.ready == Ready::Yes,
            mute,
            mixer: Mixer::listen(turned_up(&raises), move || {
                let _ = bell.send(Order::Look);
            }),
            raises,
            here: sound::programs().unwrap_or_default(),
            voice: None,
            apps: Vec::new(),
            missing: false,
            _shortcut: shortcut,
        });
        Ok(())
    }

    /// From here on `live` is what is sent. Apps are sent even while there
    /// is no voice to be had.
    fn begin(&mut self, live: Live) {
        note(Kind::Sound, || "sending was turned on".to_owned());
        self.live = Some(live);
        self.state.on = true;
        self.begin_voice();
    }

    fn begin_voice(&mut self) {
        if let Err(error) = self.open_voice() {
            unexpected(Kind::Sound, || error.clone());
            self.complain(error);
        }
    }

    /// Ends all sending, and forgets which apps were sent.
    fn stop(&mut self) {
        self.live = None;
        self.state.on = false;
        self.state.muted = false;
        self.state.apps.clear();
        self.state.voice_peak = 0.0;
        self.state.shortcut = None;
    }

    fn close_voice(&mut self) {
        if let Some(live) = &mut self.live
            && let Some(id) = live.voice.take()
        {
            live.router.remove(id);
        }
        self.state.voice_peak = 0.0;
    }

    fn open_voice(&mut self) -> Result<(), String> {
        let (Some(live), Some(voice)) = (&mut self.live, &self.state.voice) else {
            return Ok(());
        };
        if live.voice.is_some() {
            return Ok(());
        }
        match self.pc.microphone(voice) {
            Ok(input) => {
                live.voice = Some(live.router.add(input, gain(self.state.voice_level)));
                self.state.voice_gone = false;
                Ok(())
            }
            Err(error) => {
                self.state.voice_gone = true;
                Err(format!(
                    "Your microphone could not be opened: {}",
                    error.message()
                ))
            }
        }
    }

    fn send(&mut self, program: &str) -> Result<(), String> {
        let name = crate::profiles::program_title(program);
        if !self.state.on || self.state.sent(program).is_some() {
            return Ok(());
        }
        if !may_send(program) {
            return Err(format!("{name} is never sent to others"));
        }
        if let Some(live) = &mut self.live {
            let failed = |error| format!("The sound of {name} could not be had: {error}");
            let sounding = self.pc.sounding(program).map_err(failed)?;
            let all = self.pc.processes();
            let from = sources(&all, program, &sounding, std::process::id())
                .map_err(|why| format!("{name} {why}"))?;
            // All of them or none: half an app would pass for the whole.
            let mut inputs = Vec::new();
            for process in from {
                let input = self.pc.sound_of(process);
                inputs.push((process, input.map_err(|error| failed(error.message()))?));
            }
            for (process, input) in inputs {
                // Silent until its volume is set below.
                let id = live.router.add(input, 0.0);
                live.apps.push((program.to_owned(), process, id));
            }
        }
        note(Kind::Sound, || format!("{program} is sent"));
        self.state.apps.push(Sent {
            program: program.to_owned(),
            silent_here: false,
            peak: 0.0,
        });
        self.set_volumes();
        Ok(())
    }

    fn unsend(&mut self, program: &str) {
        self.state.apps.retain(|app| app.program != program);
        if let Some(live) = &mut self.live {
            for (_, _, id) in live.apps.extract_if(.., |(known, ..)| known == program) {
                live.router.remove(id);
            }
        }
    }

    /// Gives every app sent its volume, making up for the one it has here.
    fn set_volumes(&mut self) {
        let Some(live) = &self.live else { return };
        // Held to the end, so that Windows' call comes before or after it all.
        let mut raises = live.raises.lock().unwrap_or_else(PoisonError::into_inner);
        let before = std::mem::take(&mut *raises);
        for (program, _, id) in &live.apps {
            let told = before.iter().find(|told| told.program == *program);
            let most = told
                .and_then(|told| told.most)
                .filter(|(_, at)| at.elapsed() < TOLD);
            let here = live.here.iter().find(|(known, _)| known == program);
            let raise = make_up(here.map_or(FULL, |(_, level)| *level));
            let bounded = raise.map(|raise| most.map_or(raise, |(most, _)| raise.min(most)));
            live.router.set_raise(*id, bounded.unwrap_or(0.0));
            raises.extend(live.router.raise(*id).map(|raise| Told {
                program: program.clone(),
                raise,
                most,
            }));
            live.router.set_volume(*id, gain(self.state.level(program)));
            if let Some(app) = self
                .state
                .apps
                .iter_mut()
                .find(|app| app.program == *program)
            {
                app.silent_here = raise.is_none();
            }
        }
    }

    /// Looks whether everything that is sent may still be, and is there.
    fn check(&mut self) {
        let news = self.live.as_ref().and_then(|live| {
            let mixes = live.mixer.news.try_iter().filter_map(|told| match told {
                News::Mix(mix) => Some(mix),
                News::Failed(_) => None,
            });
            mixes.last()
        });
        if news.is_some() || (self.watched && (self.live.is_some() || !self.state.on)) {
            self.look_at_devices();
        }
        let Some(live) = &mut self.live else { return };
        // While devices change, Windows can leave one out for a moment. One
        // that is gone is noticed by what is played into it, too.
        let missing = self.state.ready == Ready::Missing;
        if missing && !std::mem::replace(&mut live.missing, missing) && !live.router.is_lost() {
            return;
        }
        live.missing = missing;
        if let Some(why) = must_stop(live, self.state.ready, news.as_ref()) {
            self.stop();
            unexpected(Kind::Sound, || format!("sending ended: {why}"));
            return self.complain(why);
        }
        if let Some(mix) = news {
            live.here = mix
                .lines
                .into_iter()
                .filter_map(|(line, level)| match line {
                    Line::App(program) => Some((program, level)),
                    _ => None,
                })
                .collect();
        }
        if !live.apps.is_empty() {
            let all = self.pc.processes();
            for (program, why) in no_longer(&mut live.apps, &all, |id| live.router.remove(id)) {
                self.unsend(&program);
                note(Kind::Sound, || format!("{program} {why}, no longer sent"));
                let name = crate::profiles::program_title(&program);
                self.complain(format!("{name} {why}, so it is no longer sent"));
            }
        }
        self.set_volumes();
        // A microphone that was pulled out is taken up again when it is back.
        let lost = self
            .live
            .as_ref()
            .is_some_and(|live| live.voice.is_some_and(|id| live.router.is_gone(id)));
        if lost {
            self.close_voice();
            self.state.voice_gone = true;
            note(Kind::Sound, || "the microphone in use went away".to_owned());
            self.complain("Your microphone went away. It is used again once it is back");
        }
        // It may be listed all the while, so only whether it is open counts.
        if !lost {
            let _ = self.open_voice();
        }
    }

    fn read_meters(&mut self) {
        let Some(live) = &self.live else {
            // Something to look at in a test copy.
            self.state.voice_peak = 0.4;
            self.state.apps.iter_mut().for_each(|app| app.peak = 0.1);
            return;
        };
        self.state.voice_peak = live.voice.map_or(0.0, |id| live.router.peak(Some(id)));
        for app in &mut self.state.apps {
            let own = live
                .apps
                .iter()
                .filter(|(program, ..)| *program == app.program);
            app.peak = own.fold(0.0, |peak, (_, _, id)| {
                peak.max(live.router.peak(Some(*id)))
            });
        }
    }
}

/// Why nothing may be sent any more, if so.
fn must_stop(live: &Live, ready: Ready, news: Option<&Mix>) -> Option<&'static str> {
    if news.is_some_and(|mix| mix.in_use.contains(&live.cable)) {
        return Some(LOOPED);
    }
    if live.router.is_lost() || ready == Ready::Missing {
        return Some("The virtual microphone went away, so nothing is sent any more");
    }
    (live.matched && ready != Ready::Yes).then_some(
        "The virtual microphone is not set up any more as it should be, so nothing is sent",
    )
}

/// Takes the processes that ended out of `apps`, with `remove` told of their
/// sources, and returns the apps that are to be sent no longer, with why:
/// those of which nothing is left and those that may not be sent any more.
fn no_longer(
    apps: &mut Vec<(String, u32, u32)>,
    all: &[Process],
    mut remove: impl FnMut(u32),
) -> Vec<(String, &'static str)> {
    let mut found: Vec<(String, &'static str)> = Vec::new();
    let mut ended = Vec::new();
    apps.retain(|(program, process, id)| {
        let name = program.to_lowercase();
        let there = all
            .iter()
            .any(|one| one.id == *process && one.program == name);
        if !there {
            remove(*id);
            ended.push(program.clone());
        } else if let Some(why) = objection(all, *process, std::process::id())
            && !found.iter().any(|(known, _)| known == program)
        {
            found.push((program.clone(), why));
        }
        there
    });
    for program in ended {
        let left = apps.iter().any(|(known, ..)| *known == program);
        if !left && !found.iter().any(|(known, _)| *known == program) {
            found.push((program, "closed"));
        }
    }
    found
}

/// Has an app that is turned up here raised less from that moment on. Until
/// its volume is read again, others would hear it that much too loud.
fn turned_up(raises: &Raises) -> OnVolume {
    let raises = raises.clone();
    Arc::new(move |program, level| {
        // One that is silent may have other sound that is not.
        let Some(most) = make_up(level) else { return };
        if let Ok(mut raises) = raises.lock() {
            for told in raises.iter_mut().filter(|told| told.program == program) {
                told.raise.limit(most);
                told.most = Some((most, Instant::now()));
            }
        }
    })
}

const LOOPED: &str =
    "This PC plays its sound into the virtual microphone. Choose another output first";

/// The shortcut that mutes everything sent, on a thread of its own so that
/// it works whatever the rest is waiting for.
struct Shortcut(u32);

impl Shortcut {
    fn start(text: &str, mute: MuteAll, bell: Sender<Order>) -> Option<Self> {
        let (modifiers, key) = crate::hotkeys::parse(text)?;
        let (tell, told) = channel();
        crate::quiet::spawn("tiddy-mute-key", move || {
            // SAFETY: the shortcut belongs to this thread, needs no window,
            // and is given back by Windows when the thread ends. The message
            // is a local.
            unsafe {
                let ours =
                    RegisterHotKey(None, 1, HOT_KEY_MODIFIERS(modifiers) | MOD_NOREPEAT, key)
                        .is_ok();
                let _ = tell.send(ours.then(|| GetCurrentThreadId()));
                let mut message = MSG::default();
                while ours && GetMessageW(&mut message, None, 0, 0).as_bool() {
                    if message.message == WM_HOTKEY {
                        mute.flip();
                        let _ = bell.send(Order::Look);
                    }
                }
            }
        });
        told.recv().ok().flatten().map(Self)
    }
}

impl Drop for Shortcut {
    fn drop(&mut self) {
        // SAFETY: a message without pointers, to a thread that ends on it.
        let _ =
            unsafe { PostThreadMessageW(self.0, WM_QUIT, Default::default(), Default::default()) };
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    /// A PC with a virtual microphone and a real one that never opens.
    #[derive(Default)]
    struct Fake {
        /// The format of the virtual microphone, unless it is as it should be.
        rate: Option<u32>,
        /// Whether Windows leaves the virtual microphone out.
        left_out: bool,
        /// How often the real microphone was asked for.
        asked: Arc<AtomicU32>,
        running: Vec<Process>,
        sounding: Vec<u32>,
        /// The processes whose sound was asked for.
        taken: Arc<Mutex<Vec<u32>>>,
    }

    fn end(id: &str, name: &str, rate: u32) -> End {
        End {
            id: id.to_owned(),
            name: name.to_owned(),
            rate,
            channels: 2,
            bits: 32,
        }
    }

    impl Pc for Fake {
        fn ends(&self) -> windows::core::Result<(Vec<End>, Vec<End>)> {
            let steam = "Steam Streaming Microphone";
            let rate = self.rate.unwrap_or(48_000);
            if self.left_out {
                return Ok(Default::default());
            }
            Ok((
                vec![
                    end("other", "CABLE Input (VB-Audio Virtual Cable)", 48_000),
                    end("cable", &format!("Speakers ({steam})"), 48_000),
                ],
                vec![
                    end("other", "CABLE Output (VB-Audio Virtual Cable)", 48_000),
                    end("virtual", &format!("Microphone ({steam})"), rate),
                    end("real", "Microphone (Yeti Classic)", 48_000),
                ],
            ))
        }
        fn default_microphone(&self) -> Option<String> {
            Some("real".to_owned())
        }
        fn microphone(&self, _: &str) -> windows::core::Result<Input> {
            self.asked.fetch_add(1, Ordering::Relaxed);
            Err(windows::Win32::Foundation::E_FAIL.into())
        }
        fn processes(&self) -> Vec<Process> {
            self.running.clone()
        }
        fn sounding(&self, _: &str) -> Result<Vec<u32>, String> {
            Ok(self.sounding.clone())
        }
        fn sound_of(&self, process: u32) -> windows::core::Result<Input> {
            self.taken.lock().unwrap().push(process);
            Err(windows::Win32::Foundation::E_FAIL.into())
        }
    }

    fn process(id: u32, parent: u32, program: &str) -> Process {
        Process {
            id,
            parent,
            program: program.to_owned(),
            born: 0,
        }
    }

    /// Sending into the virtual microphone of a [`Fake`], with no device
    /// behind it.
    fn live() -> Live {
        let router = Router::silent();
        Live {
            mute: router.mute_all(),
            router,
            cable: "cable".to_owned(),
            matched: true,
            raises: Raises::default(),
            mixer: Mixer::silent(),
            here: Vec::new(),
            voice: None,
            apps: Vec::new(),
            missing: false,
            _shortcut: None,
        }
    }

    fn sending(pc: Fake) -> Worker {
        let mut worker = worker();
        worker.pc = Box::new(pc);
        worker.pretend = false;
        worker.watched = true;
        worker.look_at_devices();
        worker.begin(live());
        worker
    }

    #[test]
    fn sending_goes_on_without_a_microphone_and_asks_for_it_again() {
        let pc = Fake::default();
        let asked = pc.asked.clone();
        let mut worker = sending(pc);
        assert!(worker.state.on && worker.state.voice_gone);
        assert_eq!(worker.state.voice.as_deref(), Some("real"));
        assert!(worker.state.trouble.1.contains("could not be opened"));
        // It is listed all the while, and the page is on screen.
        for times in 2..5 {
            worker.check();
            assert_eq!(asked.load(Ordering::Relaxed), times);
            assert!(worker.state.on && worker.state.voice_gone);
        }
        worker.carry_out(Order::Voice(None));
        worker.check();
        assert_eq!(asked.load(Ordering::Relaxed), 4);
        assert!(!worker.state.voice_gone);
    }

    #[test]
    fn a_virtual_microphone_left_out_once_does_not_end_the_sending() {
        let left_out = || {
            Box::new(Fake {
                left_out: true,
                ..Fake::default()
            })
        };
        let mut worker = sending(Fake::default());
        for _ in 0..3 {
            worker.pc = left_out();
            worker.check();
            assert!(worker.state.on);
            worker.pc = Box::new(Fake::default());
            worker.check();
            assert!(worker.state.on);
        }
        worker.pc = left_out();
        worker.check();
        worker.check();
        assert!(!worker.state.on);
        assert!(worker.state.trouble.1.contains("went away"));
    }

    #[test]
    fn an_app_just_turned_up_is_not_raised_again_by_an_older_reading() {
        let mut worker = sending(Fake::default());
        let quiet = Level {
            percent: 20,
            muted: false,
        };
        let live = worker.live.as_mut().unwrap();
        let id = live.router.pretend();
        live.apps.push(("game.exe".to_owned(), 1, id));
        live.here = vec![("game.exe".to_owned(), quiet)];
        worker.set_volumes();
        let live = worker.live.as_ref().unwrap();
        assert_eq!(live.router.raised(id), 5.0);
        turned_up(&live.raises)("game.exe", FULL);
        assert_eq!(live.router.raised(id), 1.0);
        // Such as when the shortcut that mutes is pressed at that moment.
        worker.set_volumes();
        assert_eq!(worker.live.as_ref().unwrap().router.raised(id), 1.0);
    }

    #[test]
    fn a_virtual_microphone_that_is_set_differently_ends_the_sending() {
        let mut worker = sending(Fake::default());
        worker.check();
        assert!(worker.state.on);
        assert_eq!(worker.cable.as_ref().unwrap().input.id, "cable");
        worker.pc = Box::new(Fake {
            rate: Some(44_100),
            ..Fake::default()
        });
        worker.check();
        assert!(!worker.state.on && worker.live.is_none());
        assert!(worker.state.trouble.1.contains("not set up"));
    }

    #[test]
    fn what_others_hear_is_never_played_back_into_it() {
        let live = live();
        let mix = |id: &str| Mix {
            in_use: std::array::from_fn(|_| id.to_owned()),
            ..Mix::default()
        };
        let why = |id| must_stop(&live, Ready::Yes, Some(&mix(id)));
        assert_eq!(why("speakers"), None);
        assert_eq!(why("cable"), Some(LOOPED));
    }

    #[test]
    fn the_app_that_has_sound_open_is_the_one_that_is_taken() {
        let pc = Fake {
            running: vec![process(1, 0, "javaw.exe"), process(2, 0, "javaw.exe")],
            sounding: vec![2],
            ..Fake::default()
        };
        let taken = pc.taken.clone();
        let mut worker = sending(pc);
        worker.carry_out(Order::Send("javaw.exe".to_owned()));
        assert_eq!(*taken.lock().unwrap(), [2]);
        // It could not be had, so it does not show as sent.
        assert!(worker.state.apps.is_empty());
        assert!(worker.state.trouble.1.contains("could not be had"));
    }

    #[test]
    fn nothing_that_may_not_be_sent_is_even_opened() {
        let running = vec![
            process(1, 0, "ms-teams.exe"),
            process(2, 1, "webview.exe"),
            process(3, 0, "terminal.exe"),
            process(std::process::id(), 3, "tests.exe"),
        ];
        for (id, program, why) in [
            (2, "webview.exe", "voice chat"),
            (3, "terminal.exe", "Tiddy"),
        ] {
            let pc = Fake {
                running: running.clone(),
                sounding: vec![id],
                ..Fake::default()
            };
            let taken = pc.taken.clone();
            let mut worker = sending(pc);
            worker.carry_out(Order::Send(program.to_owned()));
            assert!(taken.lock().unwrap().is_empty());
            assert!(worker.state.apps.is_empty());
            assert!(worker.state.trouble.1.contains(why), "{program}");
        }
    }

    #[test]
    fn an_app_is_sent_until_the_last_of_its_name_closes_or_one_starts_a_chat() {
        let app = |process, id| ("app.exe".to_owned(), process, id);
        let mut apps = vec![app(1, 10), app(2, 20)];
        let mut all = vec![process(2, 0, "app.exe")];
        let mut removed = Vec::new();
        assert_eq!(no_longer(&mut apps, &all, |id| removed.push(id)), []);
        assert_eq!((&removed[..], &apps[..]), (&[10][..], &[app(2, 20)][..]));
        all.push(process(3, 2, "discord.exe"));
        let gone = no_longer(&mut apps, &all, |_| {});
        assert_eq!(gone, [("app.exe".to_owned(), "started a voice chat")]);
        let gone = no_longer(&mut apps, &[], |_| {});
        assert_eq!(gone, [("app.exe".to_owned(), "closed")]);
        assert!(apps.is_empty());
    }

    fn worker() -> Worker {
        Worker {
            pc: Box::new(Fake::default()),
            shown: Arc::default(),
            state: State::default(),
            wake: Box::new(|| {}),
            bell: channel().0,
            shortcut: "Ctrl+Alt+M".to_owned(),
            pretend: true,
            pretend_ready: false,
            watched: false,
            cable: None,
            live: None,
        }
    }

    #[test]
    fn nothing_is_sent_until_it_is_turned_on_and_chosen() {
        let mut worker = worker();
        assert!(!worker.state.on && !worker.state.apps_heard());
        worker.carry_out(Order::Send("spotifast.exe".to_owned()));
        assert!(worker.state.apps.is_empty());
        worker.state.on = true;
        assert!(!worker.state.apps_heard());
        worker.carry_out(Order::Send("spotifast.exe".to_owned()));
        assert!(worker.state.apps_heard());
        worker.carry_out(Order::Mute);
        assert!(worker.state.on && !worker.state.apps_heard());
    }

    #[test]
    fn voice_chat_is_refused_with_a_reason() {
        let mut worker = worker();
        worker.state.on = true;
        worker.carry_out(Order::Send("discord.exe".to_owned()));
        assert!(worker.state.apps.is_empty());
        assert_eq!(worker.state.trouble.0, 1);
        assert!(worker.state.trouble.1.contains("never sent"));
    }

    #[test]
    fn turning_it_off_forgets_the_apps_but_not_how_loud_they_were() {
        let mut worker = worker();
        worker.state.on = true;
        let quiet = Level {
            percent: 20,
            muted: false,
        };
        worker.carry_out(Order::Send("spotifast.exe".to_owned()));
        assert_eq!(worker.state.level("spotifast.exe"), FIRST);
        worker.carry_out(Order::Level("spotifast.exe".to_owned(), quiet));
        worker.carry_out(Order::Mute);
        worker.carry_out(Order::Stop);
        assert!(!worker.state.on && !worker.state.muted);
        assert!(worker.state.apps.is_empty());
        assert_eq!(worker.state.level("spotifast.exe"), quiet);
    }

    #[test]
    fn choices_outlive_the_thread_but_what_was_sent_does_not() {
        let mut worker = worker();
        worker.state.voice = Some("usual".to_owned());
        assert_eq!(worker.state.choices().voice, None);
        worker.carry_out(Order::Voice(None));
        worker.state.on = true;
        worker.carry_out(Order::Send("spotifast.exe".to_owned()));
        let kept = worker.state.choices();
        assert!(kept.voice.is_none() && kept.voice_chosen);
        assert!(!kept.on && kept.apps.is_empty());
    }

    #[test]
    fn the_shortcut_mutes_at_once_and_tells_the_service() {
        let (bell, told) = channel();
        let mute = MuteAll::default();
        let text = "Ctrl+Alt+Shift+Win+F23";
        let shortcut = Shortcut::start(text, mute.clone(), bell).unwrap();
        // Only one can have it.
        assert!(Shortcut::start(text, mute.clone(), channel().0).is_none());
        // SAFETY: what Windows sends when the keys are pressed.
        unsafe {
            PostThreadMessageW(
                shortcut.0,
                WM_HOTKEY,
                Default::default(),
                Default::default(),
            )
        }
        .unwrap();
        assert!(matches!(
            told.recv_timeout(Duration::from_secs(5)),
            Ok(Order::Look)
        ));
        assert!(mute.is_on());
        // Let go, its thread ends, and with it the other end of the bell.
        drop(shortcut);
        assert!(matches!(
            told.recv_timeout(Duration::from_secs(5)),
            Err(RecvTimeoutError::Disconnected)
        ));
    }

    #[test]
    fn an_app_that_is_silent_here_or_turned_down_is_not_heard() {
        let mut worker = worker();
        worker.state.on = true;
        worker.carry_out(Order::Send("spotifast.exe".to_owned()));
        worker.state.apps[0].silent_here = true;
        assert!(!worker.state.apps_heard());
        worker.state.apps[0].silent_here = false;
        let off = Level {
            percent: 0,
            muted: false,
        };
        worker.carry_out(Order::Level("spotifast.exe".to_owned(), off));
        assert!(!worker.state.apps_heard());
    }

    /// Sends `SEND_PROGRAM` for real, with no voice, and checks that the
    /// level arrives, that muting silences it and that it ends. The script
    /// that runs it makes sure nobody listens to the virtual microphone.
    #[test]
    #[ignore = "needs Steam's virtual microphone, and is driven by a script"]
    fn an_app_is_sent_muted_and_let_go() {
        let program = std::env::var("SEND_PROGRAM").unwrap();
        let wait = |service: &Service, what: &str, until: &dyn Fn(&State) -> bool| {
            let began = Instant::now();
            while !until(&service.state()) {
                assert!(
                    began.elapsed() < Duration::from_secs(5),
                    "{what}: {:?}",
                    service.state()
                );
                std::thread::sleep(Duration::from_millis(10));
            }
            println!("{what} after {} ms", began.elapsed().as_millis());
        };
        let service = Service::start(false, "Ctrl+Alt+Shift+F11", &State::default(), || {});
        wait(&service, "devices known", &|state| {
            state.ready != Ready::Looking
        });
        println!("{:?}", service.state());
        service.voice(None);
        service.turn_on();
        wait(&service, "on", &|state| state.on);
        assert!(service.state().apps.is_empty());
        service.send(program.clone());
        wait(&service, "app sent", &|state| {
            state.sent(&program).is_some()
        });
        wait(&service, "app heard", &|state| {
            state.sent(&program).is_some_and(|app| app.peak > 0.001)
        });
        service.mute();
        wait(&service, "muted", &|state| state.muted);
        service.mute();
        if std::env::var("SEND_UNTIL_CLOSED").is_ok() {
            println!("waiting for the app to close");
            let began = Instant::now();
            while service.state().sent(&program).is_some() {
                assert!(began.elapsed() < Duration::from_secs(20));
                std::thread::sleep(Duration::from_millis(10));
            }
            println!("gone: {:?}", service.state().trouble);
            assert!(service.state().on);
        }
        service.turn_off();
        wait(&service, "off", &|state| !state.on && state.apps.is_empty());
    }
}
