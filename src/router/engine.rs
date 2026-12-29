//! The thread that mixes. It wakes when the cable wants more sound, takes
//! what every source has, mixes it and hands it over. It opens nothing,
//! waits for nobody and allocates nothing: sources come to it open, and go
//! back to the caller's side to be closed.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, Sender, SyncSender, channel, sync_channel};
use std::thread::JoinHandle;
use std::time::Instant;

use windows::Win32::Media::Audio::AUDCLNT_BUFFERFLAGS_SILENT;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW,
};
use windows::core::w;

use crate::diagnostics::{Kind, unexpected};

use super::MOST_MAKE_UP;
use super::dsp::{Frame, Glide, Limiter, Ring};
use super::open::{self, Input, Output};

/// How far ahead of the cable the mix is written: two of its steps, so one
/// late wake-up is not heard.
const AHEAD: u32 = 960;
/// The longest to wait for the cable's word, in ms. Steam's leaves out
/// about one in twelve.
const LOOK: u32 = 5;
/// A number shared between threads.
#[derive(Default)]
struct Shared(AtomicU32);

impl Shared {
    fn set(&self, value: f32) {
        self.0.store(value.to_bits(), Relaxed);
    }
    fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Relaxed))
    }
}

/// What can be changed about a source while it runs, and what it says.
#[derive(Default)]
struct Knobs {
    /// How loud others are to hear it, from 0 to 1.
    volume: Shared,
    /// What makes up for the volume it has here.
    raise: Shared,
    muted: AtomicBool,
    /// The loudest it was since last asked, as it goes into the mix.
    peak: Shared,
    /// The device behind it is gone.
    gone: AtomicBool,
}

impl Knobs {
    /// What its sound is multiplied by.
    fn gain(&self) -> f32 {
        if self.muted.load(Relaxed) {
            0.0
        } else {
            self.volume.get() * self.raise.get()
        }
    }
}

/// Lowers what makes up for a source's volume here, from any thread and
/// without waiting.
#[derive(Clone)]
pub struct Raise(Arc<Knobs>);

impl Raise {
    /// To no more than `most`. It never makes a source louder.
    pub fn limit(&self, most: f32) {
        // Numbers that are not negative sort as their bits do.
        let most = most.clamp(0.0, MOST_MAKE_UP).to_bits();
        self.0.raise.0.fetch_min(most, Relaxed);
    }
}

#[derive(Default)]
struct Common {
    muted: AtomicBool,
    peak: Shared,
    /// Why the thread ended by itself: the cable is gone.
    lost: AtomicBool,
    blocks: AtomicU64,
    /// Time spent on them in all, and on the longest, in microseconds.
    busy: AtomicU64,
    longest: AtomicU64,
    dry: AtomicU32,
    skipped: AtomicU32,
}

struct Source {
    id: u32,
    input: Input,
    ring: Ring,
    glide: Glide,
    knobs: Arc<Knobs>,
}

enum Order {
    Add(Box<Source>),
    Remove(u32),
    Stop,
}

/// How the thread has been doing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Health {
    pub blocks: u64,
    pub average_us: f64,
    pub longest_us: u64,
    /// Gaps because a source had nothing, and sound thrown away to catch up.
    pub dry: u32,
    pub skipped: u32,
}

/// Turns the whole mix silent, from any thread and without waiting.
#[derive(Clone, Default)]
pub struct MuteAll(Arc<Common>);

impl MuteAll {
    pub fn set(&self, muted: bool) {
        self.0.muted.store(muted, Relaxed);
    }
    pub fn flip(&self) {
        self.0.muted.fetch_xor(true, Relaxed);
    }
    pub fn is_on(&self) -> bool {
        self.0.muted.load(Relaxed)
    }
}

/// A mix being sent. Letting it go ends the thread and closes every device.
pub struct Router {
    orders: SyncSender<Order>,
    back: Receiver<Box<Source>>,
    thread: Option<JoinHandle<()>>,
    common: Arc<Common>,
    sources: Vec<(u32, Arc<Knobs>)>,
    next: u32,
}

impl Router {
    /// Begins to play into the output with this identifier: silence, until
    /// a source is added. Call it, and everything below, from a thread that
    /// may wait and has started COM for many threads.
    pub fn start(output: &str) -> Result<Self, String> {
        let output = open::output(output).map_err(|error| {
            format!(
                "The virtual microphone could not be opened: {}",
                error.message()
            )
        })?;
        // Room is set aside now, so that sending an order does not allocate.
        let (orders, taken) = sync_channel(64);
        let (give, back) = channel();
        let common = Arc::new(Common::default());
        let shared = common.clone();
        let thread = std::thread::Builder::new()
            .name("tiddy-router".to_owned())
            .spawn(move || run(output, &taken, &give, &shared))
            .map_err(|error| format!("The sound could not be mixed: {error}"))?;
        Ok(Self {
            orders,
            back,
            thread: Some(thread),
            common,
            sources: Vec::new(),
            next: 0,
        })
    }

    /// Adds a source at `volume`, and returns the number to call it by.
    pub fn add(&mut self, input: Input, volume: f32) -> u32 {
        self.close_returned();
        self.next += 1;
        let knobs = Arc::new(Knobs::default());
        knobs.volume.set(volume.clamp(0.0, 1.0));
        knobs.raise.set(1.0);
        self.sources.push((self.next, knobs.clone()));
        let source = Source {
            id: self.next,
            input,
            ring: Ring::new(),
            glide: Glide::default(),
            knobs,
        };
        let _ = self.orders.send(Order::Add(Box::new(source)));
        self.next
    }

    pub fn remove(&mut self, id: u32) {
        self.sources.retain(|(known, _)| *known != id);
        let _ = self.orders.send(Order::Remove(id));
        self.close_returned();
    }

    /// Closes the devices of the sources that were removed and that the
    /// mixing thread has let go of since.
    pub fn close_returned(&self) {
        self.back.try_iter().for_each(drop);
    }

    fn knobs(&self, id: u32) -> Option<&Knobs> {
        self.sources
            .iter()
            .find(|(known, _)| *known == id)
            .map(|(_, knobs)| &**knobs)
    }

    pub fn set_volume(&self, id: u32, volume: f32) {
        if let Some(knobs) = self.knobs(id) {
            knobs.volume.set(volume.clamp(0.0, 1.0));
        }
    }

    /// Makes up for the volume a source has here.
    pub fn set_raise(&self, id: u32, raise: f32) {
        if let Some(knobs) = self.knobs(id) {
            knobs.raise.set(raise.clamp(0.0, MOST_MAKE_UP));
        }
    }

    /// A source without a device behind it.
    #[cfg(test)]
    pub fn pretend(&mut self) -> u32 {
        self.next += 1;
        self.sources.push((self.next, Default::default()));
        self.next
    }

    #[cfg(test)]
    pub fn raised(&self, id: u32) -> f32 {
        self.knobs(id).map_or(0.0, |knobs| knobs.raise.get())
    }

    pub fn raise(&self, id: u32) -> Option<Raise> {
        let known = self.sources.iter().find(|(known, _)| *known == id);
        known.map(|(_, knobs)| Raise(knobs.clone()))
    }

    pub fn mute(&self, id: u32, muted: bool) {
        if let Some(knobs) = self.knobs(id) {
            knobs.muted.store(muted, Relaxed);
        }
    }

    /// The switch that has others hear nothing. What is heard here stays.
    pub fn mute_all(&self) -> MuteAll {
        MuteAll(self.common.clone())
    }

    /// Whether the device behind a source went away, such as a microphone
    /// that was pulled out.
    pub fn is_gone(&self, id: u32) -> bool {
        self.knobs(id).is_none_or(|knobs| knobs.gone.load(Relaxed))
    }

    /// The loudest a source, or with `None` the mix, was since last asked.
    pub fn peak(&self, id: Option<u32>) -> f32 {
        let shared = match id {
            Some(id) => self.knobs(id).map(|knobs| &knobs.peak),
            None => Some(&self.common.peak),
        };
        shared.map_or(0.0, |peak| f32::from_bits(peak.0.swap(0, Relaxed)))
    }

    /// Whether the cable went away, which ended the mix.
    pub fn is_lost(&self) -> bool {
        self.common.lost.load(Relaxed)
    }

    pub fn health(&self) -> Health {
        let blocks = self.common.blocks.load(Relaxed);
        Health {
            blocks,
            average_us: self.common.busy.load(Relaxed) as f64 / blocks.max(1) as f64,
            longest_us: self.common.longest.load(Relaxed),
            dry: self.common.dry.load(Relaxed),
            skipped: self.common.skipped.load(Relaxed),
        }
    }
}

#[cfg(test)]
impl Router {
    /// One without a device or a thread: what it is told goes nowhere.
    pub fn silent() -> Self {
        Self {
            orders: sync_channel(1).0,
            back: channel().1,
            thread: None,
            common: Arc::default(),
            sources: Vec::new(),
            next: 0,
        }
    }
}

impl Drop for Router {
    fn drop(&mut self) {
        let _ = self.orders.send(Order::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run(output: Output, orders: &Receiver<Order>, back: &Sender<Box<Source>>, common: &Common) {
    // SAFETY: COM is started for this thread and ended after its devices
    // have been let go; the thread's class is given back the same way.
    unsafe {
        let started = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let mut index = 0;
        // Windows' own way to have sound in time. It is not real-time
        // priority, and it ends with the thread.
        let class = AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut index);
        if let Err(error) = mix(output, orders, back, common) {
            unexpected(Kind::Sound, || {
                format!("the mix for others ended: {:#010x}", error.code().0)
            });
            common.lost.store(true, Relaxed);
        }
        if let Ok(class) = class {
            let _ = AvRevertMmThreadCharacteristics(class);
        }
        if started {
            CoUninitialize();
        }
    }
}

fn mix(
    output: Output,
    orders: &Receiver<Order>,
    back: &Sender<Box<Source>>,
    common: &Common,
) -> windows::core::Result<()> {
    let mut sources: Vec<Box<Source>> = Vec::with_capacity(32);
    let mut limiter = Limiter::new();
    let mut whole = Glide::default();
    let ahead = AHEAD.min(output.room);
    // SAFETY: calls on live interfaces that only this thread uses.
    unsafe { output.client.Start()? };
    loop {
        output.timer.wait_for(&output.wants, LOOK);
        let began = Instant::now();
        while let Ok(order) = orders.try_recv() {
            match order {
                Order::Add(source) => sources.push(source),
                Order::Remove(id) => {
                    if let Some(at) = sources.iter().position(|source| source.id == id) {
                        let _ = back.send(sources.swap_remove(at));
                    }
                }
                Order::Stop => return Ok(()),
            }
        }
        for source in &mut sources {
            take(source);
        }
        // SAFETY: as above; the buffer is `count` frames of two 32-bit
        // floats, as asked for when the output was opened.
        unsafe {
            let count = ahead.saturating_sub(output.client.GetCurrentPadding()?);
            if count == 0 {
                continue;
            }
            let start = output.render.GetBuffer(count)?;
            let buffer = std::slice::from_raw_parts_mut(start.cast::<Frame>(), count as usize);
            fill(buffer, &mut sources, &mut limiter, &mut whole, common);
            output.render.ReleaseBuffer(count, 0)?;
        }
        let took = began.elapsed().as_micros() as u64;
        common.blocks.fetch_add(1, Relaxed);
        common.busy.fetch_add(took, Relaxed);
        common.longest.fetch_max(took, Relaxed);
    }
}

/// Moves what Windows holds for a source into its ring. A source that is
/// gone, such as a microphone pulled out, just has nothing more to give.
fn take(source: &mut Source) {
    let capture = &source.input.capture;
    // SAFETY: calls on a live interface; the buffer is read only between
    // getting and releasing it, and has the format asked for.
    unsafe {
        loop {
            match capture.GetNextPacketSize() {
                Ok(0) => return,
                Ok(_) => {}
                Err(_) => return source.knobs.gone.store(true, Relaxed),
            }
            let (mut start, mut count, mut flags) = (std::ptr::null_mut(), 0, 0);
            if capture
                .GetBuffer(&mut start, &mut count, &mut flags, None, None)
                .is_err()
                || count == 0
            {
                return;
            }
            if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || start.is_null() {
                (0..count).for_each(|_| source.ring.push([0.0; 2]));
            } else {
                let frames = std::slice::from_raw_parts(start.cast::<Frame>(), count as usize);
                frames.iter().for_each(|frame| source.ring.push(*frame));
            }
            if capture.ReleaseBuffer(count).is_err() {
                return;
            }
        }
    }
}

fn fill(
    buffer: &mut [Frame],
    sources: &mut [Box<Source>],
    limiter: &mut Limiter,
    whole: &mut Glide,
    common: &Common,
) {
    buffer.fill([0.0; 2]);
    for source in sources {
        let Source {
            ring, glide, knobs, ..
        } = &mut **source;
        let to = knobs.gain();
        let (dry, skipped) = (ring.dry, ring.skipped);
        let mut peak = 0.0_f32;
        // A muted one is read all the same, so that it comes back at once
        // and with no old sound.
        ring.read(buffer.len(), |index, [left, right]| {
            let volume = glide.next(to);
            let (left, right) = (left * volume, right * volume);
            buffer[index][0] += left;
            buffer[index][1] += right;
            peak = peak.max(left.abs()).max(right.abs());
        });
        knobs.peak.set(knobs.peak.get().max(peak));
        common.dry.fetch_add(ring.dry - dry, Relaxed);
        common.skipped.fetch_add(ring.skipped - skipped, Relaxed);
    }
    let to = if common.muted.load(Relaxed) { 0.0 } else { 1.0 };
    let mut peak = 0.0_f32;
    for frame in buffer {
        let volume = whole.next(to);
        *frame = limiter.next(*frame).map(|side| side * volume);
        peak = peak.max(frame[0].abs()).max(frame[1].abs());
    }
    common.peak.set(common.peak.get().max(peak));
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn what_makes_up_for_a_volume_is_lowered_at_once_and_bounded() {
        let mut router = Router::silent();
        let knobs = Arc::new(Knobs::default());
        router.sources.push((1, knobs.clone()));
        router.set_volume(1, 0.5);
        router.set_raise(1, 1_000.0);
        assert_eq!(knobs.gain(), 0.5 * MOST_MAKE_UP);
        let raise = router.raise(1).unwrap();
        raise.limit(1.0);
        assert_eq!(knobs.gain(), 0.5);
        raise.limit(4.0);
        assert_eq!(knobs.gain(), 0.5);
        router.mute(1, true);
        assert_eq!(knobs.gain(), 0.0);
        assert!(router.raise(2).is_none());
    }

    fn setting(name: &str) -> Option<String> {
        std::env::var(name).ok().filter(|text| !text.is_empty())
    }

    /// Mixes into Steam's virtual microphone for `ROUTE_SECONDS`: the sound
    /// of the process `ROUTE_PROCESS`, if set, and that of the microphone
    /// whose name holds `ROUTE_MICROPHONE`, if set. Nothing is kept. The
    /// script that runs it makes sure nobody listens to that microphone.
    #[test]
    #[ignore = "needs Steam's virtual microphone, and is driven by a script"]
    fn a_mix_reaches_the_cable() {
        use windows::Win32::Media::Audio::{eCapture, eRender};
        // SAFETY: COM stays started for as long as this test's thread runs.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
            .ok()
            .unwrap();
        let microphones = open::ends(eCapture).unwrap();
        let cables = super::super::cable::find(&open::ends(eRender).unwrap(), &microphones);
        let cable = cables
            .iter()
            .find(|cable| cable.input.name.contains("Steam"))
            .unwrap();
        println!("ready: {}", cable.is_ready());
        let mut router = Router::start(&cable.input.id).unwrap();
        let mut ids = Vec::new();
        if let Some(process) = setting("ROUTE_PROCESS") {
            ids.push(router.add(open::process(process.parse().unwrap()).unwrap(), 1.0));
        }
        if let Some(name) = setting("ROUTE_MICROPHONE") {
            let found = microphones
                .iter()
                .find(|end| end.name.contains(&name))
                .unwrap();
            assert!(!super::super::cable::is_cable(&found.name));
            ids.push(router.add(open::microphone(&found.id).unwrap(), 1.0));
        }
        let seconds = setting("ROUTE_SECONDS").map_or(3.0, |text| text.parse().unwrap());
        std::thread::sleep(Duration::from_secs_f64(seconds));
        println!("{:?}", router.health());
        for id in &ids {
            println!("source {id} peak {:.4}", router.peak(Some(*id)));
        }
        println!("mix peak {:.4}", router.peak(None));
        assert!(!router.is_lost());
        // Nothing is sent from here on, though the sources go on.
        router.mute_all().set(true);
        std::thread::sleep(Duration::from_millis(300));
        router.peak(None);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(router.peak(None), 0.0);
        ids.into_iter().for_each(|id| router.remove(id));
        std::thread::sleep(Duration::from_millis(100));
        let began = Instant::now();
        drop(router);
        println!("stopped in {} ms", began.elapsed().as_millis());
    }
}
