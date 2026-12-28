//! The Sound tab's other half: a thread that reads this PC's outputs and
//! volumes, listens for changes to them and carries out new ones. It is
//! there only while the tab is on screen. Windows calls it when something
//! changes, so nothing is looked at on a clock.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::Endpoints::{
    IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl,
};
use windows::Win32::Media::Audio::{
    AUDIO_VOLUME_NOTIFICATION_DATA, AudioSessionDisconnectReason, AudioSessionState, DEVICE_STATE,
    EDataFlow, ERole, IAudioSessionControl, IAudioSessionEvents, IAudioSessionEvents_Impl,
    IAudioSessionManager2, IAudioSessionNotification, IAudioSessionNotification_Impl,
    IMMDeviceEnumerator, IMMNotificationClient, IMMNotificationClient_Impl, MMDeviceEnumerator,
    eCapture, eConsole, eMultimedia, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::core::{BOOL, GUID, PCWSTR, Ref, implement};

use crate::profiles::Output;
use crate::profiles::undo::ROLES;
use crate::sound::{self, Level};

/// How long to wait after a change before looking, so that a slider dragged
/// in another program is not read at every step.
const GATHER: Duration = Duration::from_millis(40);

/// Something with a volume.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Line {
    /// The output in use.
    Everything,
    /// A program, by its file name.
    App(String),
    Microphone,
}

/// This PC's sound at one moment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Mix {
    pub outputs: Vec<Output>,
    /// The output in use, for each of the uses Windows tells apart.
    pub in_use: [String; ROLES],
    /// Every volume there is, in the order it is listed.
    pub lines: Vec<(Line, Level)>,
}

impl Mix {
    fn read() -> Self {
        // What cannot be read is not there: a PC may have no microphone.
        let mut lines = Vec::new();
        lines.extend(sound::level().ok().map(|level| (Line::Everything, level)));
        let programs = sound::programs().unwrap_or_default().into_iter();
        lines.extend(programs.map(|(program, level)| (Line::App(program), level)));
        lines.extend(
            sound::microphone()
                .ok()
                .map(|level| (Line::Microphone, level)),
        );
        Self {
            outputs: sound::outputs().unwrap_or_default(),
            in_use: sound::defaults().unwrap_or_default(),
            lines,
        }
    }

    pub fn level(&self, line: &Line) -> Option<Level> {
        self.lines
            .iter()
            .find(|(known, _)| known == line)
            .map(|(_, level)| *level)
    }

    /// What `order` would leave, for a test copy, which changes nothing.
    fn pretend(&mut self, order: &Order) {
        match order {
            Order::Set(line, to) => {
                if let Some((_, level)) = self.lines.iter_mut().find(|(known, _)| known == line) {
                    *level = *to;
                }
            }
            Order::Use(output) => self.in_use = std::array::from_fn(|_| output.clone()),
            Order::Look | Order::Listen | Order::Stop => {}
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Order {
    Set(Line, Level),
    /// Send all sound to this output.
    Use(String),
    /// Something changed: read again.
    Look,
    /// Something came or went: listen to what is there now, and read again.
    Listen,
    Stop,
}

/// What the thread has to say.
pub enum News {
    Mix(Mix),
    Failed(String),
}

/// The running thread. Letting this go ends it.
pub struct Mixer {
    orders: Sender<Order>,
    pub news: Receiver<News>,
}

impl Mixer {
    /// Starts the thread, which calls `wake` whenever it has news. With
    /// `pretend` it reads this PC's sound once and changes only its own copy.
    pub fn start(pretend: bool, wake: impl Fn() + Send + 'static) -> Self {
        let (orders, taken) = channel();
        let (tell, news) = channel();
        let bell = orders.clone();
        crate::quiet::spawn("tiddy-mixer", move || {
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

    pub fn set(&self, line: Line, to: Level) {
        let _ = self.orders.send(Order::Set(line, to));
    }

    pub fn use_output(&self, id: String) {
        let _ = self.orders.send(Order::Use(id));
    }
}

impl Drop for Mixer {
    fn drop(&mut self) {
        let _ = self.orders.send(Order::Stop);
    }
}

fn rehearse(orders: &Receiver<Order>, say: impl Fn(News)) {
    let mut mix = Mix::read();
    say(News::Mix(mix.clone()));
    while let Ok(order) = orders.recv() {
        if order == Order::Stop {
            return;
        }
        mix.pretend(&order);
        say(News::Mix(mix.clone()));
    }
}

fn run(orders: &Receiver<Order>, bell: &Sender<Order>, say: impl Fn(News)) {
    // SAFETY: COM is started for this thread and, if that worked, ended
    // after everything made here has been let go.
    let started = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    let mut ear = Ear::open(bell);
    say(News::Mix(Mix::read()));
    while let Ok(first) = orders.recv() {
        let mut waiting = vec![first];
        if matches!(waiting[0], Order::Look | Order::Listen) {
            std::thread::sleep(GATHER);
        }
        waiting.extend(orders.try_iter());
        if waiting.contains(&Order::Stop) {
            // A volume chosen just before the tab was left still counts.
            for order in worth_doing(waiting) {
                let _ = carry_out(order);
            }
            break;
        }
        if waiting.contains(&Order::Listen) {
            drop(ear);
            ear = Ear::open(bell);
        }
        for order in worth_doing(waiting) {
            if let Err(error) = carry_out(order) {
                say(News::Failed(error));
            }
        }
        say(News::Mix(Mix::read()));
    }
    drop(ear);
    if started {
        // SAFETY: pairs with the start above.
        unsafe { CoUninitialize() };
    }
}

/// The changes among `orders`, in order, without the volumes that a later
/// one for the same line replaces.
fn worth_doing(orders: Vec<Order>) -> Vec<Order> {
    let mut kept: Vec<Order> = Vec::new();
    for order in orders {
        if let Order::Set(line, _) = &order {
            kept.retain(|old| !matches!(old, Order::Set(known, _) if known == line));
        }
        if matches!(order, Order::Set(..) | Order::Use(_)) {
            kept.push(order);
        }
    }
    kept
}

fn carry_out(order: Order) -> Result<(), String> {
    match order {
        Order::Set(Line::Everything, to) => sound::set_level(to),
        Order::Set(Line::App(program), to) => sound::set_program(&program, to),
        Order::Set(Line::Microphone, to) => sound::set_microphone(to),
        Order::Use(output) => sound::use_everywhere(&output),
        Order::Look | Order::Listen | Order::Stop => Ok(()),
    }
}

/// What Windows calls when sound changes. It only passes the word on: a
/// call from Windows must not wait, nor use the interfaces it is about.
#[implement(
    IAudioEndpointVolumeCallback,
    IAudioSessionEvents,
    IAudioSessionNotification,
    IMMNotificationClient
)]
struct Bell(Sender<Order>);

impl Bell {
    fn ring(&self, order: Order) -> windows::core::Result<()> {
        let _ = self.0.send(order);
        Ok(())
    }
}

impl IAudioEndpointVolumeCallback_Impl for Bell_Impl {
    fn OnNotify(&self, _: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> windows::core::Result<()> {
        self.ring(Order::Look)
    }
}

impl IAudioSessionNotification_Impl for Bell_Impl {
    fn OnSessionCreated(&self, _: Ref<IAudioSessionControl>) -> windows::core::Result<()> {
        self.ring(Order::Listen)
    }
}

impl IAudioSessionEvents_Impl for Bell_Impl {
    fn OnDisplayNameChanged(&self, _: &PCWSTR, _: *const GUID) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnIconPathChanged(&self, _: &PCWSTR, _: *const GUID) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnSimpleVolumeChanged(&self, _: f32, _: BOOL, _: *const GUID) -> windows::core::Result<()> {
        self.ring(Order::Look)
    }
    fn OnChannelVolumeChanged(
        &self,
        _: u32,
        _: *const f32,
        _: u32,
        _: *const GUID,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnGroupingParamChanged(&self, _: *const GUID, _: *const GUID) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnStateChanged(&self, _: AudioSessionState) -> windows::core::Result<()> {
        self.ring(Order::Look)
    }
    fn OnSessionDisconnected(&self, _: AudioSessionDisconnectReason) -> windows::core::Result<()> {
        self.ring(Order::Listen)
    }
}

impl IMMNotificationClient_Impl for Bell_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> windows::core::Result<()> {
        self.ring(Order::Listen)
    }
    fn OnDeviceAdded(&self, _: &PCWSTR) -> windows::core::Result<()> {
        self.ring(Order::Listen)
    }
    fn OnDeviceRemoved(&self, _: &PCWSTR) -> windows::core::Result<()> {
        self.ring(Order::Listen)
    }
    fn OnDefaultDeviceChanged(
        &self,
        _: EDataFlow,
        _: ERole,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        self.ring(Order::Listen)
    }
    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> windows::core::Result<()> {
        Ok(())
    }
}

/// Everything that is listened to. Letting it go stops the listening.
#[derive(Default)]
struct Ear {
    devices: Option<(IMMDeviceEnumerator, IMMNotificationClient)>,
    ends: Vec<(IAudioEndpointVolume, IAudioEndpointVolumeCallback)>,
    managers: Vec<(IAudioSessionManager2, IAudioSessionNotification)>,
    sessions: Vec<(IAudioSessionControl, IAudioSessionEvents)>,
}

impl Ear {
    /// Listens to what there is. What does not let itself be listened to is
    /// left out: the tab then shows how it was when the tab was opened.
    fn open(bell: &Sender<Order>) -> Self {
        let mut ear = Self::default();
        // SAFETY: calls on live interfaces; each callback is kept until it
        // has been taken back in `drop`.
        unsafe {
            let Ok(devices) =
                CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
            else {
                return ear;
            };
            let client: IMMNotificationClient = Bell(bell.clone()).into();
            for (flow, role) in [(eRender, eMultimedia), (eCapture, eConsole)] {
                let end = devices
                    .GetDefaultAudioEndpoint(flow, role)
                    .and_then(|device| device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None));
                let call: IAudioEndpointVolumeCallback = Bell(bell.clone()).into();
                if let Ok(end) = end
                    && end.RegisterControlChangeNotify(&call).is_ok()
                {
                    ear.ends.push((end, call));
                }
            }
            for device in sound::active(&devices).unwrap_or_default() {
                let Ok(manager) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else {
                    continue;
                };
                let call: IAudioSessionNotification = Bell(bell.clone()).into();
                if manager.RegisterSessionNotification(&call).is_ok() {
                    ear.managers.push((manager.clone(), call));
                }
                // Asking for the sessions is also what has Windows start to
                // tell of new ones.
                let Ok(sessions) = manager.GetSessionEnumerator() else {
                    continue;
                };
                for index in 0..sessions.GetCount().unwrap_or(0) {
                    let call: IAudioSessionEvents = Bell(bell.clone()).into();
                    if let Ok(session) = sessions.GetSession(index)
                        && session.RegisterAudioSessionNotification(&call).is_ok()
                    {
                        ear.sessions.push((session, call));
                    }
                }
            }
            if devices
                .RegisterEndpointNotificationCallback(&client)
                .is_ok()
            {
                ear.devices = Some((devices, client));
            }
        }
        ear
    }
}

impl Drop for Ear {
    fn drop(&mut self) {
        // SAFETY: takes back what `open` gave, on the thread that gave it.
        unsafe {
            for (session, call) in self.sessions.drain(..) {
                let _ = session.UnregisterAudioSessionNotification(&call);
            }
            for (manager, call) in self.managers.drain(..) {
                let _ = manager.UnregisterSessionNotification(&call);
            }
            for (end, call) in self.ends.drain(..) {
                let _ = end.UnregisterControlChangeNotify(&call);
            }
            if let Some((devices, client)) = self.devices.take() {
                let _ = devices.UnregisterEndpointNotificationCallback(&client);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(percent: u8) -> Level {
        Level {
            percent,
            muted: false,
        }
    }

    #[test]
    fn a_dragged_slider_is_carried_out_once_at_its_last_place() {
        let discord = || Line::App("discord.exe".to_owned());
        let orders = vec![
            Order::Set(discord(), at(40)),
            Order::Look,
            Order::Set(Line::Everything, at(10)),
            Order::Use("a".to_owned()),
            Order::Set(discord(), at(45)),
            Order::Listen,
        ];
        assert_eq!(
            worth_doing(orders),
            [
                Order::Set(Line::Everything, at(10)),
                Order::Use("a".to_owned()),
                Order::Set(discord(), at(45)),
            ]
        );
    }

    #[test]
    fn a_test_copy_changes_only_its_own_picture_of_the_sound() {
        let mut mix = Mix {
            lines: vec![(Line::Everything, at(50)), (Line::Microphone, at(70))],
            ..Mix::default()
        };
        mix.pretend(&Order::Set(
            Line::Microphone,
            Level {
                percent: 70,
                muted: true,
            },
        ));
        mix.pretend(&Order::Set(Line::App("gone.exe".to_owned()), at(5)));
        mix.pretend(&Order::Use("b".to_owned()));
        assert_eq!(mix.level(&Line::Everything), Some(at(50)));
        assert!(mix.level(&Line::Microphone).unwrap().muted);
        assert_eq!(mix.lines.len(), 2);
        assert!(mix.in_use.iter().all(|id| id == "b"));
    }

    /// Listens to this PC's sound while this test program, and nothing else,
    /// opens sound without playing any and has its volume changed.
    #[test]
    #[ignore = "needs a PC with a sound output"]
    fn a_change_made_elsewhere_is_heard_and_the_thread_ends() {
        use windows::Win32::Media::Audio::{
            AUDCLNT_SHAREMODE_SHARED, IAudioClient, ISimpleAudioVolume,
        };
        use windows::Win32::System::Com::CoTaskMemFree;
        use windows::core::Interface;

        let (orders, taken) = channel();
        let (tell, news) = channel();
        let bell = orders.clone();
        let thread = std::thread::spawn(move || {
            run(&taken, &bell, |text| {
                let _ = tell.send(text);
            });
        });
        let heard = || news.recv_timeout(Duration::from_secs(3)).is_ok();
        assert!(heard(), "no first reading");
        while news.recv_timeout(Duration::from_millis(300)).is_ok() {}
        // SAFETY: calls on live interfaces; the format is the one Windows
        // returned, and is freed after its last use.
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
            let devices: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).unwrap();
            let device = devices
                .GetDefaultAudioEndpoint(eRender, eMultimedia)
                .unwrap();
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None).unwrap();
            let format = client.GetMixFormat().unwrap();
            let opened =
                client.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 10_000_000, 0, format, None);
            CoTaskMemFree(Some(format.cast()));
            opened.unwrap();
            assert!(heard(), "a program that opened sound was not heard");
            while news.recv_timeout(Duration::from_millis(300)).is_ok() {}
            let volume: ISimpleAudioVolume = client.GetService().unwrap();
            assert!(volume.cast::<windows::core::IUnknown>().is_ok());
            volume.SetMasterVolume(0.5, std::ptr::null()).unwrap();
            let changed = heard();
            volume.SetMasterVolume(1.0, std::ptr::null()).unwrap();
            assert!(changed, "a changed volume was not heard");
        }
        orders.send(Order::Stop).unwrap();
        thread.join().unwrap();
    }
}
