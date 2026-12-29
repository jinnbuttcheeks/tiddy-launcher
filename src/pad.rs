//! Controller input through XInput.
//!
//! One background thread polls up to four controllers. While the launcher is
//! in front it turns the stick, D-pad and buttons into navigation. At all
//! times it watches for the Home chord (View + Menu held), which brings the
//! launcher to the front from inside a game or another app.

use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use crate::win::Win;

/// A step or action from a controller (or the keyboard).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nav {
    Up,
    Down,
    Left,
    Right,
    /// A: open the focused item.
    Accept,
    /// B: go back.
    Back,
    /// Y: search.
    Search,
    /// Menu: options for the focused item.
    Menu,
    /// X: hide the focused item, or show it again.
    Hide,
    /// Left stick click: move the focused item between Apps and Library.
    Move,
    /// Right stick click: change the focused game's cover.
    Cover,
    /// Left bumper: previous section.
    Prev,
    /// Right bumper: next section.
    Next,
    /// Right trigger: start the focused item as administrator, once.
    Admin,
    /// Left trigger: always start the focused item as administrator, or
    /// stop doing so.
    AlwaysAdmin,
    /// F6 on the keyboard: the focused game's own page. On Home the Y
    /// button opens it too.
    Setup,
    /// Right stick left and right: the song before, and the next one.
    SongBack,
    SongNext,
    /// Right stick down: play or pause.
    SongToggle,
}

pub const DPAD_UP: u16 = 0x0001;
pub const DPAD_DOWN: u16 = 0x0002;
pub const DPAD_LEFT: u16 = 0x0004;
pub const DPAD_RIGHT: u16 = 0x0008;
/// The Menu button (called Start on older controllers).
pub const MENU: u16 = 0x0010;
/// The View button (called Back on older controllers).
pub const VIEW: u16 = 0x0020;
pub const LEFT_BUMPER: u16 = 0x0100;
pub const RIGHT_BUMPER: u16 = 0x0200;
pub const A: u16 = 0x1000;
pub const B: u16 = 0x2000;
pub const Y: u16 = 0x8000;
pub const X: u16 = 0x4000;
/// Pressing the left stick in.
pub const LEFT_STICK: u16 = 0x0040;
pub const RIGHT_STICK: u16 = 0x0080;
/// The left trigger pulled past halfway. XInput leaves this bit of the
/// buttons unused; Tiddy sets it from the trigger's reading, so a pull acts
/// once like a button press.
pub const LEFT_TRIGGER: u16 = 0x0400;
/// The right trigger pulled past halfway, like [`LEFT_TRIGGER`].
pub const RIGHT_TRIGGER: u16 = 0x0800;
/// How far a trigger must be pulled (out of 255) to count as pressed.
const TRIGGER_THRESHOLD: u8 = 128;

/// The trigger bits for the triggers' readings.
pub fn trigger_buttons(left: u8, right: u8) -> u16 {
    let mut buttons = 0;
    if left >= TRIGGER_THRESHOLD {
        buttons |= LEFT_TRIGGER;
    }
    if right >= TRIGGER_THRESHOLD {
        buttons |= RIGHT_TRIGGER;
    }
    buttons
}

/// View + Menu together: the Home chord.
pub const CHORD: u16 = VIEW | MENU;

/// How far the stick must be pushed (out of 32767) to count as a direction.
const STICK_THRESHOLD: i32 = 16384;
/// Milliseconds a direction is held before it starts repeating.
const REPEAT_DELAY_MS: u64 = 400;
/// Milliseconds between repeats after that.
const REPEAT_EVERY_MS: u64 = 120;

/// Detects the Home chord being held for long enough.
#[derive(Debug, Clone)]
pub struct ChordTracker {
    hold_ms: u64,
    held_since: Option<u64>,
    fired: bool,
}

impl ChordTracker {
    pub fn new(hold_ms: u64) -> Self {
        Self {
            hold_ms,
            held_since: None,
            fired: false,
        }
    }

    /// Feeds one reading. Returns true once per completed hold: the chord
    /// must be released before it can fire again. A disconnect or an early
    /// release starts the hold over.
    pub fn update(&mut self, connected: bool, buttons: u16, now_ms: u64) -> bool {
        if !connected || buttons & CHORD != CHORD {
            self.held_since = None;
            self.fired = false;
            return false;
        }
        let since = *self.held_since.get_or_insert(now_ms);
        if !self.fired && now_ms.saturating_sub(since) >= self.hold_ms {
            self.fired = true;
            return true;
        }
        false
    }
}

/// Turns a held direction into steps: one at once, one after a pause, then a
/// steady run.
#[derive(Debug, Clone, Default)]
pub struct NavRepeat {
    held: Option<Nav>,
    next_at: u64,
}

impl NavRepeat {
    /// Feeds the direction currently held, if any. Returns a step to take now.
    pub fn update(&mut self, direction: Option<Nav>, now_ms: u64) -> Option<Nav> {
        let Some(direction) = direction else {
            self.held = None;
            return None;
        };
        if self.held != Some(direction) {
            self.held = Some(direction);
            self.next_at = now_ms + REPEAT_DELAY_MS;
            return Some(direction);
        }
        if now_ms >= self.next_at {
            self.next_at = now_ms + REPEAT_EVERY_MS;
            return Some(direction);
        }
        None
    }
}

/// The direction held on the D-pad or the left stick. The D-pad wins; on the
/// stick, the axis pushed further wins.
pub fn direction(buttons: u16, stick_x: i16, stick_y: i16) -> Option<Nav> {
    if buttons & DPAD_UP != 0 {
        return Some(Nav::Up);
    }
    if buttons & DPAD_DOWN != 0 {
        return Some(Nav::Down);
    }
    if buttons & DPAD_LEFT != 0 {
        return Some(Nav::Left);
    }
    if buttons & DPAD_RIGHT != 0 {
        return Some(Nav::Right);
    }
    let (x, y) = (i32::from(stick_x), i32::from(stick_y));
    if x.abs().max(y.abs()) < STICK_THRESHOLD {
        return None;
    }
    Some(if x.abs() >= y.abs() {
        if x > 0 { Nav::Right } else { Nav::Left }
    } else if y > 0 {
        // XInput reports up as positive.
        Nav::Up
    } else {
        Nav::Down
    })
}

/// How far the stick has to come back before a direction it is held in ends,
/// and by how many quarters another direction has to be the stronger one to
/// take over. A stick is never quite still: without these, one held near
/// halfway or along a diagonal would step with every reading.
const STICK_RELEASE: i32 = STICK_THRESHOLD * 3 / 4;
const STICK_TURN_QUARTERS: i32 = 5;

/// The direction held on the D-pad or the left stick, when `before` was held
/// at the reading before.
fn steady_direction(before: Option<Nav>, buttons: u16, stick_x: i16, stick_y: i16) -> Option<Nav> {
    const DPAD: u16 = DPAD_UP | DPAD_DOWN | DPAD_LEFT | DPAD_RIGHT;
    let (x, y) = (i32::from(stick_x), i32::from(stick_y));
    let along = match before {
        Some(Nav::Right) => x,
        Some(Nav::Left) => -x,
        Some(Nav::Up) => y,
        Some(Nav::Down) => -y,
        _ => 0,
    };
    let across = if matches!(before, Some(Nav::Left | Nav::Right)) { y.abs() } else { x.abs() };
    if buttons & DPAD == 0 && along >= STICK_RELEASE && across * 4 <= along * STICK_TURN_QUARTERS {
        return before;
    }
    direction(buttons, stick_x, stick_y)
}

/// The Menu button. It acts when it is let go, and only if View was not
/// pressed with it: the two together are the Home chord, and one of them is
/// always down first.
#[derive(Debug, Clone, Default)]
struct MenuButton {
    alone: bool,
}

impl MenuButton {
    /// Feeds one reading; `pressed` says that Menu went down with it. Returns
    /// whether Menu was pressed and let go on its own.
    fn update(&mut self, pressed: bool, buttons: u16) -> bool {
        if pressed {
            self.alone = true;
        }
        if buttons & VIEW != 0 {
            self.alone = false;
        }
        buttons & MENU == 0 && std::mem::take(&mut self.alone)
    }
}

/// The right stick, whose pushes are the music's buttons. One push is one
/// press: the stick has to come back towards the middle before the next.
#[derive(Debug, Clone, Default)]
struct SongStick {
    pushed: bool,
}

impl SongStick {
    fn update(&mut self, x: i16, y: i16) -> Option<Nav> {
        let (x, y) = (i32::from(x), i32::from(y));
        let far = x.abs().max(y.abs());
        if self.pushed {
            self.pushed = far >= STICK_THRESHOLD / 2;
            return None;
        }
        if far < STICK_THRESHOLD {
            return None;
        }
        self.pushed = true;
        if x.abs() >= y.abs() {
            Some(if x > 0 { Nav::SongNext } else { Nav::SongBack })
        } else {
            // XInput reports up as positive. Up does nothing.
            (y < 0).then_some(Nav::SongToggle)
        }
    }
}

/// The actions for buttons that went down between two readings. Holding a
/// button produces nothing more. Menu is ignored while View is held, so the
/// Home chord does not also open a menu.
pub fn map_buttons(previous: u16, now: u16) -> Vec<Nav> {
    let pressed = now & !previous;
    let mut actions = Vec::new();
    for (bit, nav) in [
        (A, Nav::Accept),
        (B, Nav::Back),
        (Y, Nav::Search),
        (X, Nav::Hide),
        (LEFT_STICK, Nav::Move),
        (RIGHT_STICK, Nav::Cover),
        (LEFT_BUMPER, Nav::Prev),
        (RIGHT_BUMPER, Nav::Next),
        (RIGHT_TRIGGER, Nav::Admin),
        (LEFT_TRIGGER, Nav::AlwaysAdmin),
    ] {
        if pressed & bit != 0 {
            actions.push(nav);
        }
    }
    if pressed & MENU != 0 && now & VIEW == 0 {
        actions.push(Nav::Menu);
    }
    actions
}

/// One controller's reading.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Reading {
    pub connected: bool,
    pub buttons: u16,
    pub stick_x: i16,
    pub stick_y: i16,
    pub right_x: i16,
    pub right_y: i16,
}

/// Everything remembered about one controller between readings.
#[derive(Debug, Clone)]
pub struct PadState {
    previous_buttons: u16,
    repeat: NavRepeat,
    menu: MenuButton,
    songs: SongStick,
    chord: ChordTracker,
    /// True until the first reading after connecting, so buttons already held
    /// when the launcher gains the focus do not act.
    fresh: bool,
}

/// What one reading asks for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outcome {
    /// Steps and actions for the launcher. Empty unless it is in front.
    pub navigation: Vec<Nav>,
    /// True when the Home chord completed.
    pub home: bool,
}

impl PadState {
    pub fn new(hold_ms: u64) -> Self {
        Self {
            previous_buttons: 0,
            repeat: NavRepeat::default(),
            menu: MenuButton::default(),
            songs: SongStick::default(),
            chord: ChordTracker::new(hold_ms),
            fresh: true,
        }
    }

    /// Feeds one reading. `in_front` says whether the launcher has the focus;
    /// navigation is produced only then, but the chord is always watched.
    pub fn update(&mut self, reading: Reading, in_front: bool, now_ms: u64) -> Outcome {
        let home = self
            .chord
            .update(reading.connected, reading.buttons, now_ms);
        let mut navigation = Vec::new();
        if !reading.connected || !in_front {
            // Forget held state so nothing fires the moment the launcher
            // comes to the front with a button still down.
            self.fresh = true;
            self.repeat = NavRepeat::default();
            self.menu = MenuButton::default();
        } else if self.fresh {
            self.fresh = false;
            // Treat whatever is held right now as already handled.
            let held = direction(reading.buttons, reading.stick_x, reading.stick_y);
            self.repeat.update(held, now_ms);
            self.songs.update(reading.right_x, reading.right_y);
        } else {
            let held =
                steady_direction(self.repeat.held, reading.buttons, reading.stick_x, reading.stick_y);
            navigation.extend(self.repeat.update(held, now_ms));
            let mut pressed = map_buttons(self.previous_buttons, reading.buttons);
            let went_down = pressed.contains(&Nav::Menu);
            pressed.retain(|&nav| nav != Nav::Menu);
            navigation.extend(pressed);
            if self.menu.update(went_down, reading.buttons) {
                navigation.push(Nav::Menu);
            }
            navigation.extend(self.songs.update(reading.right_x, reading.right_y));
        }
        self.previous_buttons = reading.buttons;
        Outcome { navigation, home }
    }
}

/// Reads controller `index` (0 to 3).
pub fn read(index: u32) -> Reading {
    use windows::Win32::UI::Input::XboxController::{XINPUT_STATE, XInputGetState};

    let mut state = XINPUT_STATE::default();
    // SAFETY: `state` is a valid, writable XINPUT_STATE.
    let status = unsafe { XInputGetState(index, &mut state) };
    if status != 0 {
        return Reading::default();
    }
    Reading {
        connected: true,
        buttons: (state.Gamepad.wButtons.0 & !(LEFT_TRIGGER | RIGHT_TRIGGER))
            | trigger_buttons(state.Gamepad.bLeftTrigger, state.Gamepad.bRightTrigger),
        stick_x: state.Gamepad.sThumbLX,
        stick_y: state.Gamepad.sThumbLY,
        right_x: state.Gamepad.sThumbRX,
        right_y: state.Gamepad.sThumbRY,
    }
}

/// How often controllers are read while the launcher is in front.
const POLL_FRONT: Duration = Duration::from_millis(16);
/// How often they are read while a button of the Home chord is held and
/// the launcher is not in front, so the hold is timed closely.
const POLL_CHORD: Duration = Duration::from_millis(33);
/// How often they are read otherwise, when only the start of the Home
/// chord matters.
const POLL_BACK: Duration = Duration::from_millis(250);
/// How often an empty controller slot is checked again in case Windows'
/// word that a device arrived was missed. Asking about an empty slot is
/// slow, and a controller that is plugged in or switched on is normally
/// looked for as soon as Windows says a device arrived.
const RECHECK_EMPTY_MS: u64 = 30_000;
/// After Windows says a device arrived or left, the empty slots are checked
/// at once and again this long after, since a controller can take a moment
/// to show up in XInput.
const ARRIVAL_LOOKS_MS: [u64; 2] = [1000, 3000];

/// How long the controller thread waits before its next reading: often
/// while the launcher is in front, closely while a button of the Home chord
/// is held, and otherwise only as often as the chord needs. With no
/// controller connected it waits for Windows to say a device arrived
/// (`None`), apart from the rare check of the empty slots.
pub fn next_poll(any_connected: bool, in_front: bool, chord_button_held: bool) -> Option<Duration> {
    if !any_connected {
        None
    } else if in_front {
        Some(POLL_FRONT)
    } else if chord_button_held {
        Some(POLL_CHORD)
    } else {
        Some(POLL_BACK)
    }
}

thread_local! {
    /// Set when Windows says a device arrived or left.
    static DEVICES_CHANGED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

unsafe extern "system" fn device_procedure(
    window: windows::Win32::Foundation::HWND,
    message: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::UI::WindowsAndMessaging::{
        DBT_DEVICEARRIVAL, DBT_DEVICEREMOVECOMPLETE, DefWindowProcW, WM_DEVICECHANGE,
    };
    if message == WM_DEVICECHANGE
        && matches!(wparam.0 as u32, DBT_DEVICEARRIVAL | DBT_DEVICEREMOVECOMPLETE)
    {
        DEVICES_CHANGED.with(|changed| changed.set(true));
    }
    // SAFETY: the arguments are passed on exactly as Windows gave them.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

/// Asks Windows to tell this thread whenever a device arrives or leaves,
/// through a message-only window of its own.
fn listen_for_devices() {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DBT_DEVTYP_DEVICEINTERFACE, DEV_BROADCAST_DEVICEINTERFACE_W,
        DEVICE_NOTIFY_ALL_INTERFACE_CLASSES, DEVICE_NOTIFY_WINDOW_HANDLE, HWND_MESSAGE,
        RegisterClassW, RegisterDeviceNotificationW, WINDOW_EX_STYLE, WINDOW_STYLE, WNDCLASSW,
    };
    use windows::core::w;
    // SAFETY: the class and window are this thread's own, with static
    // strings and a procedure that lives for the whole program; the filter
    // is passed with its exact size.
    unsafe {
        let instance = windows::Win32::System::LibraryLoader::GetModuleHandleW(None)
            .unwrap_or_default()
            .into();
        let class = WNDCLASSW {
            lpfnWndProc: Some(device_procedure),
            hInstance: instance,
            lpszClassName: w!("TiddyPadDevices"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let Ok(window) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("TiddyPadDevices"),
            w!(""),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(instance),
            None,
        ) else {
            return;
        };
        let filter = DEV_BROADCAST_DEVICEINTERFACE_W {
            dbcc_size: std::mem::size_of::<DEV_BROADCAST_DEVICEINTERFACE_W>() as u32,
            dbcc_devicetype: DBT_DEVTYP_DEVICEINTERFACE.0,
            ..Default::default()
        };
        let _ = RegisterDeviceNotificationW(
            HANDLE(window.0),
            (&raw const filter).cast(),
            DEVICE_NOTIFY_WINDOW_HANDLE | DEVICE_NOTIFY_ALL_INTERFACE_CLASSES,
        );
    }
}

/// Starts the polling thread. Navigation goes to `navigation` while the
/// launcher is in front; the Home chord brings it to the front from anywhere.
pub fn spawn(win: Win, navigation: Sender<Nav>, hold_ms: u64) {
    crate::quiet::spawn("tiddy-pad", move || {
        use windows::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, MSG, MsgWaitForMultipleObjects, PM_REMOVE, PeekMessageW,
            QS_ALLINPUT, TranslateMessage,
        };
        let started = Instant::now();
        let doorbell = crate::quiet::Doorbell::new();
        listen_for_devices();
        let mut pads: Vec<PadState> = (0..4).map(|_| PadState::new(hold_ms)).collect();
        let mut connected = [false; 4];
        // Every slot is checked at the start.
        let mut check_empty_at = [0_u64; 4];
        let mut arrival_looks: Vec<u64> = Vec::new();
        let mut background: Option<bool> = None;
        loop {
            crate::quiet::count(crate::quiet::Source::PadPoll);
            let now_ms = started.elapsed().as_millis() as u64;
            let in_front = win.is_in_front();
            // Only navigation in front of the owner is urgent; the chord can
            // wait for a free processor.
            if background != Some(!in_front) {
                background = Some(!in_front);
                if in_front {
                    crate::quiet::foreground_thread();
                } else {
                    crate::quiet::background_thread();
                }
            }
            if arrival_looks.first().is_some_and(|at| *at <= now_ms) {
                arrival_looks.remove(0);
                check_empty_at = [now_ms; 4];
            }
            let mut woke = false;
            let mut chord_button_held = false;
            for (index, pad) in pads.iter_mut().enumerate() {
                if !connected[index] && now_ms < check_empty_at[index] {
                    continue;
                }
                let reading = read(index as u32);
                connected[index] = reading.connected;
                if !reading.connected {
                    check_empty_at[index] = now_ms + RECHECK_EMPTY_MS;
                }
                chord_button_held |= reading.connected && reading.buttons & CHORD != 0;
                let outcome = pad.update(reading, in_front, now_ms);
                for nav in outcome.navigation {
                    if navigation.send(nav).is_err() {
                        // The interface has gone away.
                        return;
                    }
                    woke = true;
                }
                if outcome.home {
                    win.come_home();
                }
            }
            if woke {
                win.request_repaint();
            }

            // Never sleep past the next check of an empty slot.
            let next_empty = (0..4)
                .filter(|slot| !connected[*slot])
                .map(|slot| check_empty_at[slot])
                .chain(arrival_looks.first().copied())
                .min()
                .map(|at| Duration::from_millis(at.saturating_sub(now_ms)));
            let wait = match (next_poll(connected.contains(&true), in_front, chord_button_held), next_empty) {
                (Some(poll), Some(empty)) => Some(poll.min(empty)),
                (poll, empty) => poll.or(empty),
            };
            let millis = wait.map_or(windows::Win32::System::Threading::INFINITE, |wait| {
                u32::try_from(wait.as_millis()).unwrap_or(u32::MAX - 1)
            });
            // SAFETY: the doorbell's handle stays valid; the message is a
            // local that Windows fills.
            unsafe {
                MsgWaitForMultipleObjects(Some(&[doorbell.handle()]), false, millis, QS_ALLINPUT);
                let mut message = MSG::default();
                while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
            if DEVICES_CHANGED.with(|changed| changed.replace(false)) {
                let now_ms = started.elapsed().as_millis() as u64;
                check_empty_at = [now_ms; 4];
                arrival_looks = ARRIVAL_LOOKS_MS.iter().map(|after| now_ms + after).collect();
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held(buttons: u16) -> Reading {
        Reading {
            connected: true,
            buttons,
            ..Reading::default()
        }
    }

    #[test]
    fn controllers_are_read_only_as_often_as_what_they_can_do_needs() {
        // In front: every frame or so, for navigation.
        assert_eq!(next_poll(true, true, false), Some(POLL_FRONT));
        // Behind a game: a quarter second until a chord button goes down,
        // then closely, so the hold is timed well.
        assert_eq!(next_poll(true, false, false), Some(Duration::from_millis(250)));
        assert_eq!(next_poll(true, false, true), Some(POLL_CHORD));
        // Nothing connected: wait for a device to arrive.
        assert_eq!(next_poll(false, false, false), None);
        assert_eq!(next_poll(false, true, false), None);
    }

    #[test]
    fn chord_fires_after_full_hold() {
        let mut chord = ChordTracker::new(1000);
        assert!(!chord.update(true, 0x0030, 0));
        assert!(!chord.update(true, 0x0030, 999));
        assert!(chord.update(true, 0x0030, 1000));
    }

    #[test]
    fn chord_fires_only_once_per_hold() {
        let mut chord = ChordTracker::new(1000);
        chord.update(true, 0x0030, 0);
        assert!(chord.update(true, 0x0030, 1000));
        assert!(!chord.update(true, 0x0030, 1500));
        assert!(!chord.update(true, 0x0030, 5000));
    }

    #[test]
    fn chord_fires_again_after_release() {
        let mut chord = ChordTracker::new(1000);
        chord.update(true, 0x0030, 0);
        assert!(chord.update(true, 0x0030, 1000));
        assert!(!chord.update(true, 0, 1100));
        assert!(!chord.update(true, 0x0030, 1200));
        assert!(chord.update(true, 0x0030, 2200));
    }

    #[test]
    fn chord_early_release_does_not_fire() {
        let mut chord = ChordTracker::new(1000);
        chord.update(true, 0x0030, 0);
        assert!(!chord.update(true, 0, 900));
        assert!(!chord.update(true, 0x0030, 950));
        assert!(!chord.update(true, 0x0030, 1500));
    }

    #[test]
    fn chord_disconnect_resets_hold() {
        let mut chord = ChordTracker::new(1000);
        assert!(!chord.update(true, 0x0030, 0));
        assert!(!chord.update(false, 0, 500));
        assert!(!chord.update(true, 0x0030, 600));
        assert!(!chord.update(true, 0x0030, 1100));
        assert!(chord.update(true, 0x0030, 1600));
    }

    #[test]
    fn chord_counts_with_extra_buttons_but_not_with_one_of_two() {
        let mut chord = ChordTracker::new(1000);
        chord.update(true, CHORD | A, 0);
        assert!(chord.update(true, CHORD | A, 1000));
        let mut half = ChordTracker::new(1000);
        half.update(true, VIEW, 0);
        assert!(!half.update(true, VIEW, 5000));
        let mut other_half = ChordTracker::new(1000);
        other_half.update(true, MENU, 0);
        assert!(!other_half.update(true, MENU, 5000));
    }

    #[test]
    fn repeat_steps_at_once_then_after_a_pause_then_steadily() {
        let mut repeat = NavRepeat::default();
        assert_eq!(repeat.update(Some(Nav::Left), 0), Some(Nav::Left));
        assert_eq!(repeat.update(Some(Nav::Left), 200), None);
        assert_eq!(repeat.update(Some(Nav::Left), 400), Some(Nav::Left));
        assert_eq!(repeat.update(Some(Nav::Left), 500), None);
        assert_eq!(repeat.update(Some(Nav::Left), 520), Some(Nav::Left));
        assert_eq!(repeat.update(Some(Nav::Left), 640), Some(Nav::Left));
    }

    #[test]
    fn repeat_restarts_on_release_or_a_new_direction() {
        let mut repeat = NavRepeat::default();
        repeat.update(Some(Nav::Left), 0);
        assert_eq!(repeat.update(None, 50), None);
        assert_eq!(repeat.update(Some(Nav::Left), 60), Some(Nav::Left));
        assert_eq!(repeat.update(Some(Nav::Down), 70), Some(Nav::Down));
        assert_eq!(repeat.update(Some(Nav::Down), 100), None);
    }

    #[test]
    fn direction_reads_dpad_and_stick() {
        assert_eq!(direction(DPAD_LEFT, 0, 0), Some(Nav::Left));
        assert_eq!(direction(DPAD_UP, 32767, 0), Some(Nav::Up));
        assert_eq!(direction(0, 30000, 5000), Some(Nav::Right));
        assert_eq!(direction(0, -30000, 5000), Some(Nav::Left));
        assert_eq!(direction(0, 4000, 30000), Some(Nav::Up));
        assert_eq!(direction(0, 4000, -32768), Some(Nav::Down));
    }

    #[test]
    fn direction_ignores_a_stick_near_the_centre() {
        assert_eq!(direction(0, 0, 0), None);
        assert_eq!(direction(0, 16000, -16000), None);
        assert_eq!(direction(A | B, 100, 100), None);
    }

    #[test]
    fn buttons_act_once_when_pressed() {
        assert_eq!(map_buttons(0, A), [Nav::Accept]);
        assert_eq!(map_buttons(A, A), []);
        assert_eq!(map_buttons(A, 0), []);
        assert_eq!(map_buttons(0, B), [Nav::Back]);
        assert_eq!(map_buttons(0, Y), [Nav::Search]);
        assert_eq!(map_buttons(0, LEFT_BUMPER), [Nav::Prev]);
        assert_eq!(map_buttons(0, RIGHT_BUMPER), [Nav::Next]);
        assert_eq!(map_buttons(0, MENU), [Nav::Menu]);
    }

    #[test]
    fn triggers_act_once_when_pulled_past_halfway() {
        assert_eq!(trigger_buttons(0, 0), 0);
        assert_eq!(trigger_buttons(127, 127), 0);
        assert_eq!(trigger_buttons(128, 0), LEFT_TRIGGER);
        assert_eq!(trigger_buttons(0, 255), RIGHT_TRIGGER);
        assert_eq!(map_buttons(0, RIGHT_TRIGGER), [Nav::Admin]);
        assert_eq!(map_buttons(0, LEFT_TRIGGER), [Nav::AlwaysAdmin]);
        // Held, it does nothing more.
        assert_eq!(map_buttons(RIGHT_TRIGGER, RIGHT_TRIGGER), []);
        // The triggers are no part of the Home chord.
        let mut chord = ChordTracker::new(1000);
        chord.update(true, LEFT_TRIGGER | RIGHT_TRIGGER, 0);
        assert!(!chord.update(true, LEFT_TRIGGER | RIGHT_TRIGGER, 5000));
    }

    #[test]
    fn menu_is_ignored_while_view_is_held() {
        assert_eq!(map_buttons(VIEW, VIEW | MENU), []);
        assert_eq!(map_buttons(0, VIEW | MENU), []);
    }

    #[test]
    fn pad_navigates_only_while_the_launcher_is_in_front() {
        let mut pad = PadState::new(1000);
        // The first reading in front only records what is already held.
        assert_eq!(pad.update(held(0), true, 0), Outcome::default());
        assert_eq!(pad.update(held(A), true, 16).navigation, [Nav::Accept]);
        assert_eq!(pad.update(held(0), true, 32).navigation, []);
        // Behind another window, nothing navigates.
        assert_eq!(pad.update(held(A), false, 48).navigation, []);
        assert_eq!(pad.update(held(DPAD_LEFT), false, 64).navigation, []);
    }

    #[test]
    fn a_button_held_while_coming_to_the_front_does_not_act() {
        let mut pad = PadState::new(1000);
        pad.update(held(A | DPAD_RIGHT), false, 0);
        // Coming to the front with A and right still held: nothing happens.
        assert_eq!(pad.update(held(A | DPAD_RIGHT), true, 16).navigation, []);
        assert_eq!(pad.update(held(A | DPAD_RIGHT), true, 32).navigation, []);
        // Releasing and pressing again works normally.
        assert_eq!(pad.update(held(0), true, 48).navigation, []);
        assert_eq!(pad.update(held(A), true, 64).navigation, [Nav::Accept]);
    }

    #[test]
    fn pad_reports_the_home_chord_even_behind_another_window() {
        let mut pad = PadState::new(1000);
        assert!(!pad.update(held(CHORD), false, 0).home);
        let outcome = pad.update(held(CHORD), false, 1000);
        assert!(outcome.home);
        assert_eq!(outcome.navigation, []);
    }

    #[test]
    fn pad_disconnecting_mid_hold_resets_the_chord() {
        let mut pad = PadState::new(1000);
        pad.update(held(CHORD), true, 0);
        pad.update(Reading::default(), true, 500);
        assert!(!pad.update(held(CHORD), true, 600).home);
        assert!(!pad.update(held(CHORD), true, 1100).home);
        assert!(pad.update(held(CHORD), true, 1600).home);
    }

    #[test]
    fn a_push_of_the_right_stick_is_one_press_of_the_players_buttons() {
        let mut pad = PadState::new(1000);
        let at = |right_x, right_y| Reading {
            connected: true,
            right_x,
            right_y,
            ..Reading::default()
        };
        pad.update(at(0, 0), true, 0);
        assert_eq!(pad.update(at(30000, 0), true, 16).navigation, [Nav::SongNext]);
        // Held, or trembling round the threshold, it is still one push.
        assert_eq!(pad.update(at(16000, 0), true, 900).navigation, []);
        assert_eq!(pad.update(at(17000, 0), true, 916).navigation, []);
        assert_eq!(pad.update(at(0, 0), true, 932).navigation, []);
        assert_eq!(pad.update(at(-30000, 0), true, 948).navigation, [Nav::SongBack]);
        pad.update(at(0, 0), true, 964);
        assert_eq!(pad.update(at(0, -30000), true, 980).navigation, [Nav::SongToggle]);
        pad.update(at(0, 0), true, 996);
        assert_eq!(pad.update(at(0, 30000), true, 1012).navigation, []);
        // Already pushed when Tiddy comes to the front: not a press.
        pad.update(at(0, 0), false, 1028);
        pad.update(at(30000, 0), true, 1044);
        assert_eq!(pad.update(at(30000, 0), true, 1060).navigation, []);
    }

    #[test]
    fn menu_acts_when_let_go_and_never_as_a_part_of_the_home_chord() {
        let mut pad = PadState::new(1000);
        let mut feed = |buttons, now| pad.update(held(buttons), true, now).navigation;
        assert_eq!(feed(0, 0), []);
        assert_eq!(feed(MENU, 16), []);
        assert_eq!(feed(MENU, 32), []);
        assert_eq!(feed(0, 48), [Nav::Menu]);
        assert_eq!(feed(0, 64), []);
        // Menu a moment before View, and let go in either order.
        for last in [MENU, VIEW] {
            assert_eq!(feed(MENU, 100), []);
            assert_eq!(feed(CHORD, 116), []);
            assert_eq!(feed(CHORD, 2000), []);
            assert_eq!(feed(last, 2016), []);
            assert_eq!(feed(0, 2032), []);
        }
        // Held while Tiddy goes to the back, it does nothing later.
        assert_eq!(feed(MENU, 3000), []);
        pad.update(held(MENU), false, 3016);
        pad.update(held(MENU), true, 3032);
        assert_eq!(pad.update(held(0), true, 3048).navigation, []);
    }

    #[test]
    fn a_trembling_stick_takes_no_steps_of_its_own() {
        let at = |stick_x, stick_y| Reading {
            connected: true,
            stick_x,
            stick_y,
            ..Reading::default()
        };
        for noise in [[(20000, 19900), (19900, 20000)], [(16500, 0), (16200, 0)]] {
            let mut pad = PadState::new(1000);
            pad.update(at(0, 0), true, 0);
            let mut steps = Vec::new();
            for reading in 1..=40_u64 {
                let (x, y) = noise[reading as usize % 2];
                // The first is past the threshold.
                let (x, y) = if reading == 1 { noise[0] } else { (x, y) };
                for step in pad.update(at(x, y), true, reading * 16).navigation {
                    steps.push((step, reading * 16));
                }
            }
            // One at once, one after the pause, then the steady run.
            assert_eq!(steps, [(Nav::Right, 16), (Nav::Right, 416), (Nav::Right, 544)]);
        }
        // A real turn is taken at once, and so is letting go.
        let mut pad = PadState::new(1000);
        pad.update(at(0, 0), true, 0);
        assert_eq!(pad.update(at(30000, 0), true, 16).navigation, [Nav::Right]);
        assert_eq!(pad.update(at(12000, 28000), true, 32).navigation, [Nav::Up]);
        assert_eq!(pad.update(at(0, 9000), true, 48).navigation, []);
        assert_eq!(pad.update(at(0, 30000), true, 64).navigation, [Nav::Up]);
    }

    #[test]
    fn pad_stick_steps_and_repeats() {
        let mut pad = PadState::new(1000);
        pad.update(held(0), true, 0);
        let right = Reading {
            connected: true,
            buttons: 0,
            stick_x: 32767,
            ..Reading::default()
        };
        assert_eq!(pad.update(right, true, 16).navigation, [Nav::Right]);
        assert_eq!(pad.update(right, true, 200).navigation, []);
        assert_eq!(pad.update(right, true, 416).navigation, [Nav::Right]);
        assert_eq!(pad.update(right, true, 536).navigation, [Nav::Right]);
    }
}
