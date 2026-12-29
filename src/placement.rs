//! Keeps Tiddy's window hung from the top centre of its display.
//!
//! The pill asks for a size and a display; this works out the place in that
//! display's own pixels, puts the window there, and reads back where it
//! really went. The displays are read anew every time, never remembered:
//! a game that changes the resolution makes everything known before it wrong,
//! and Windows moves windows about on its own while it changes.
//!
//! Nothing here runs on a timer while all is well. A look is set off by
//! Windows saying that the displays or the scale changed, that something else
//! moved the window, that the window is about to be shown, or that the PC
//! woke. A change of displays is not over when Windows announces it, so a
//! look is followed by the few in [`RECHECKS`], and then by none.
//!
//! All of it happens on the thread that owns the window.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use eframe::egui;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};

use crate::monitors::{self, Display, Monitor, Name};

/// A rectangle on the desktop in pixels, as `(x, y, width, height)`.
pub type Place = (i32, i32, i32, i32);

/// How long after the look before it each further look comes.
const RECHECKS: [Duration; 4] = [
    Duration::from_millis(60),
    Duration::from_millis(250),
    Duration::from_millis(1000),
    Duration::from_millis(3000),
];
/// How often in [`TRUCE`] the window is put back after something else moved
/// it, so that Tiddy never wrestles with another program over it.
const MOST_RETURNS: u32 = 10;
/// How long Tiddy leaves the window alone after that, before one more try.
const TRUCE: Duration = Duration::from_secs(60);
/// How often one look tries to place the window. Moving it to a display of
/// another scale makes Windows resize it on the way.
const TRIES: usize = 3;

/// The desktop as this needs it, so that tests can stand in for Windows.
trait Desk {
    fn displays(&self) -> Vec<Display>;
    fn window(&self) -> Option<Place>;
    fn is_minimized(&self) -> bool;
    /// Undoes a minimize without taking the keyboard.
    fn bring_back(&self);
    fn put(&self, place: Place);
}

/// What a look found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    /// Nothing has been asked for yet, or Windows names no display just now.
    Nothing,
    /// The window was in its place.
    Right,
    /// It was not, and is now.
    PutRight,
    /// It was not, and could not be put there.
    StillWrong,
}

#[derive(Default)]
struct Keeper {
    /// The size the window is to have, in points.
    size: Option<(f32, f32)>,
    /// The display the owner sent the pill to; `None` for the primary one.
    home: Option<Name>,
    /// The display it was last placed on, as it was then.
    on: Option<Display>,
    /// Tiddy itself is moving the window at this moment.
    placing: bool,
    /// The next of [`RECHECKS`], while there is one to come.
    recheck: Option<usize>,
    /// How often the window was put back since the first time, and when
    /// that was.
    returns: Option<(u32, Instant)>,
}

impl Keeper {
    /// Starts the row of further looks, and says when the first is due.
    fn look_again(&mut self) -> Duration {
        self.recheck = Some(0);
        RECHECKS[0]
    }

    /// The look that was due is being made: when the next one is, if any.
    fn next_look(&mut self) -> Option<Duration> {
        let next = self.recheck.take()? + 1;
        let wait = RECHECKS.get(next)?;
        self.recheck = Some(next);
        Some(*wait)
    }

    /// Something else moved the window: when to look at it, at the latest.
    fn moved_by_others(&mut self, now: Instant) -> Duration {
        let (times, since) = match self.returns {
            Some((times, since)) if now.duration_since(since) < TRUCE => (times, since),
            _ => (0, now),
        };
        if times >= MOST_RETURNS {
            self.recheck = Some(RECHECKS.len());
            return TRUCE.saturating_sub(now.duration_since(since));
        }
        self.returns = Some((times + 1, since));
        self.look_again()
    }

    /// Where the window belongs, with the displays as they are.
    fn target(&mut self, displays: &[Display]) -> Option<(Place, bool)> {
        let size = self.size?;
        let on = monitors::intended(displays, self.home)?;
        let changed = self.on.replace(on) != Some(on);
        Some((on.monitor.top_centre(size), changed))
    }
}

/// Looks where the window is and puts it right. Also says whether its
/// display is another one than before, or has changed.
fn look(keeper: &RefCell<Keeper>, desk: &impl Desk) -> (Look, bool) {
    let mut display_changed = false;
    let mut found = Look::Nothing;
    for _ in 0..TRIES {
        // Read inside the loop: a move can come out wrong because the
        // displays changed again meanwhile.
        let displays = desk.displays();
        let Some((target, changed)) = keeper.borrow_mut().target(&displays) else {
            return (Look::Nothing, display_changed);
        };
        display_changed |= changed;
        let minimized = desk.is_minimized();
        if !minimized && desk.window() == Some(target) {
            let was_right = found == Look::Nothing;
            return (
                if was_right {
                    Look::Right
                } else {
                    Look::PutRight
                },
                display_changed,
            );
        }
        found = Look::StillWrong;
        // Windows calls back into this while the window moves, so nothing
        // may be borrowed here.
        keeper.borrow_mut().placing = true;
        if minimized {
            desk.bring_back();
        }
        desk.put(target);
        keeper.borrow_mut().placing = false;
        if !desk.is_minimized() && desk.window() == Some(target) {
            return (Look::PutRight, display_changed);
        }
    }
    (found, display_changed)
}

/// The real desktop and Tiddy's window on it.
struct Windows(HWND);

impl Desk for Windows {
    fn displays(&self) -> Vec<Display> {
        monitors::displays()
    }

    fn window(&self) -> Option<Place> {
        use windows::Win32::Foundation::RECT;
        use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;
        let mut rect = RECT::default();
        // SAFETY: the handle is Tiddy's own window and the rectangle is a
        // local that Windows fills.
        unsafe { GetWindowRect(self.0, &mut rect) }.ok()?;
        Some((
            rect.left,
            rect.top,
            rect.right - rect.left,
            rect.bottom - rect.top,
        ))
    }

    fn is_minimized(&self) -> bool {
        use windows::Win32::UI::WindowsAndMessaging::{IsIconic, IsWindowVisible};
        // One that is hidden for a full-screen program is not brought back:
        // it is put right when it is shown again.
        // SAFETY: questions about Tiddy's own window.
        unsafe { IsIconic(self.0).as_bool() && IsWindowVisible(self.0).as_bool() }
    }

    fn bring_back(&self) {
        use windows::Win32::UI::WindowsAndMessaging::{SW_SHOWNOACTIVATE, ShowWindow};
        // SAFETY: as above.
        unsafe {
            let _ = ShowWindow(self.0, SW_SHOWNOACTIVATE);
        }
    }

    fn put(&self, (x, y, width, height): Place) {
        use windows::Win32::UI::WindowsAndMessaging::{
            SWP_NOACTIVATE, SWP_NOOWNERZORDER, SWP_NOZORDER, SetWindowPos,
        };
        let flags = SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER;
        // SAFETY: as above.
        unsafe {
            let _ = SetWindowPos(self.0, None, x, y, width, height, flags);
        }
    }
}

thread_local! {
    static KEEPER: RefCell<Keeper> = RefCell::default();
    static CONTEXT: RefCell<Option<egui::Context>> = const { RefCell::new(None) };
}

/// Tiddy's own number for its timer on the window.
const TIMER: usize = 0x71DD;

/// Starts keeping the window, which this thread owns, on the display `home`.
/// `ctx` is asked for a frame whenever the window or its display changed.
pub fn start(ctx: &egui::Context, home: Option<Name>) {
    CONTEXT.set(Some(ctx.clone()));
    KEEPER.with_borrow_mut(|keeper| {
        keeper.home = home;
        keeper.on = monitors::intended(&monitors::displays(), home);
    });
}

/// Sends the pill to another display; it goes there with the next
/// [`hang`].
pub fn move_to(home: Name) {
    KEEPER.with_borrow_mut(|keeper| {
        keeper.home = Some(home);
        keeper.on = monitors::intended(&monitors::displays(), keeper.home).or(keeper.on);
    });
}

/// The display the window hangs on, as it was at the last look.
pub fn display() -> Option<Display> {
    KEEPER.with_borrow(|keeper| keeper.on)
}

/// Gives the window `size` points at the top centre of its display.
pub fn hang(hwnd: HWND, size: (f32, f32)) {
    KEEPER.with_borrow_mut(|keeper| keeper.size = Some(size));
    if look_now(hwnd, "asked") == Look::StillWrong {
        look_again(hwnd);
    }
}

/// Looks at the window now, without looking again later.
pub fn check(hwnd: HWND) {
    look_now(hwnd, "check");
}

fn look_now(hwnd: HWND, why: &str) -> Look {
    let before = Windows(hwnd).window();
    let (found, display_changed) = KEEPER.with(|keeper| look(keeper, &Windows(hwnd)));
    if display_changed {
        // The bars on the other displays look at them again as well.
        crate::quiet::ring();
    }
    if why != "asked" && (display_changed || matches!(found, Look::PutRight | Look::StillWrong)) {
        use crate::diagnostics::{Kind, note, unexpected};
        let what = || {
            let on = display();
            let monitor = on.map(|on| on.monitor);
            format!(
                "{why}: {found:?}, was {before:?}, is {:?} on {} {monitor:?}",
                Windows(hwnd).window(),
                on.map_or_else(String::new, |on| format!("{:?}", on.name)),
            )
        };
        // Put right only by a later look, or not at all: worth knowing
        // about, since it was seen in the wrong place until then.
        if found == Look::StillWrong || (why == "recheck" && found == Look::PutRight) {
            unexpected(Kind::Place, what);
        } else {
            note(Kind::Place, what);
        }
    }
    if display_changed || found == Look::PutRight {
        CONTEXT.with_borrow(|ctx| {
            if let Some(ctx) = ctx {
                ctx.request_repaint();
            }
        });
    }
    found
}

fn look_again(hwnd: HWND) {
    let wait = KEEPER.with_borrow_mut(Keeper::look_again);
    set_timer(hwnd, wait);
}

fn set_timer(hwnd: HWND, wait: Duration) {
    // SAFETY: a timer on Tiddy's own window that sends it a message; one
    // set before under this number is replaced.
    unsafe {
        windows::Win32::UI::WindowsAndMessaging::SetTimer(
            Some(hwnd),
            TIMER,
            wait.as_millis() as u32,
            None,
        );
    }
}

/// Hears a message to the window before the window does. Returns true for
/// one that is nobody else's business.
pub(crate) fn before(hwnd: HWND, message: u32, wparam: WPARAM) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{KillTimer, WM_SHOWWINDOW, WM_TIMER};
    match message {
        WM_TIMER if wparam.0 == TIMER => {
            // SAFETY: Tiddy's own timer.
            unsafe {
                let _ = KillTimer(Some(hwnd), TIMER);
            }
            if look_now(hwnd, "recheck") == Look::Nothing && !is_kept() {
                return true;
            }
            if let Some(wait) = KEEPER.with_borrow_mut(Keeper::next_look) {
                set_timer(hwnd, wait);
            }
            true
        }
        // It is about to be seen, so it is put in place first.
        WM_SHOWWINDOW if wparam.0 != 0 && is_kept() && !is_placing() => {
            look_now(hwnd, "shown");
            false
        }
        _ => false,
    }
}

/// Hears a message to the window after the window has acted on it.
pub(crate) fn after(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) {
    use windows::Win32::UI::WindowsAndMessaging::{
        PBT_APMRESUMEAUTOMATIC, SWP_NOMOVE, SWP_NOSIZE, WINDOWPOS, WM_DISPLAYCHANGE, WM_DPICHANGED,
        WM_POWERBROADCAST, WM_WINDOWPOSCHANGED,
    };
    if is_placing() || !is_kept() {
        return;
    }
    match message {
        WM_DISPLAYCHANGE | WM_DPICHANGED => {
            KEEPER.with_borrow_mut(|keeper| keeper.returns = None);
            look_now(
                hwnd,
                if message == WM_DISPLAYCHANGE {
                    "display change"
                } else {
                    "scale change"
                },
            );
            look_again(hwnd);
        }
        WM_POWERBROADCAST if wparam.0 as u32 == PBT_APMRESUMEAUTOMATIC => look_again(hwnd),
        WM_WINDOWPOSCHANGED => {
            // SAFETY: Windows passes a valid structure with this message.
            let flags = unsafe { (*(lparam.0 as *const WINDOWPOS)).flags };
            if flags.contains(SWP_NOMOVE | SWP_NOSIZE) {
                return;
            }
            let there = Windows(hwnd);
            let wrong = KEEPER.with_borrow(|keeper| {
                let target = keeper
                    .on
                    .zip(keeper.size)
                    .map(|(on, size)| on.monitor.top_centre(size));
                target.is_some() && target != there.window()
            });
            if wrong {
                let wait = KEEPER.with_borrow_mut(|keeper| keeper.moved_by_others(Instant::now()));
                set_timer(hwnd, wait);
            }
        }
        _ => {}
    }
}

fn is_kept() -> bool {
    KEEPER.with_borrow(|keeper| keeper.size.is_some())
}

fn is_placing() -> bool {
    KEEPER.with_borrow(|keeper| keeper.placing)
}

/// The display's size in points.
pub fn points(monitor: Monitor) -> egui::Vec2 {
    egui::Vec2::new(monitor.width() as f32, monitor.height() as f32) / monitor.scale
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;
    use crate::pill::geometry;
    use crate::ui::theme::Form;

    /// A desktop on which Windows does as it does on a change of
    /// resolution: it moves windows about, and is slow to settle.
    struct Fake {
        displays: RefCell<Vec<Display>>,
        window: Cell<Place>,
        minimized: Cell<bool>,
        /// Placing the window is undone this many times.
        stubborn: Cell<u32>,
        puts: Cell<u32>,
    }

    impl Desk for Fake {
        fn displays(&self) -> Vec<Display> {
            self.displays.borrow().clone()
        }
        fn window(&self) -> Option<Place> {
            Some(self.window.get())
        }
        fn is_minimized(&self) -> bool {
            self.minimized.get()
        }
        fn bring_back(&self) {
            self.minimized.set(false);
        }
        fn put(&self, place: Place) {
            self.puts.set(self.puts.get() + 1);
            if self.stubborn.get() > 0 {
                self.stubborn.set(self.stubborn.get() - 1);
            } else {
                self.window.set(place);
            }
        }
    }

    fn display(
        number: u16,
        (left, top): (i32, i32),
        (width, height): (i32, i32),
        percent: u32,
    ) -> Display {
        let mut name = [0; 32];
        name[0] = number;
        Display {
            name: Name(name),
            primary: number == 1,
            monitor: Monitor {
                left,
                top,
                right: left + width,
                bottom: top + height,
                scale: percent as f32 / 100.0,
            },
        }
    }

    fn native() -> Display {
        display(1, (0, 0), (3840, 2160), 150)
    }

    fn side() -> Display {
        display(2, (-1920, 540), (1920, 1080), 100)
    }

    fn fake(displays: &[Display]) -> Fake {
        Fake {
            displays: RefCell::new(displays.to_vec()),
            window: Cell::new((0, 0, 10, 10)),
            minimized: Cell::new(false),
            stubborn: Cell::new(0),
            puts: Cell::new(0),
        }
    }

    fn keeper(size: egui::Vec2) -> RefCell<Keeper> {
        RefCell::new(Keeper {
            size: Some((size.x, size.y)),
            ..Keeper::default()
        })
    }

    /// How far the middle of the capsule that is seen is from the middle of
    /// `on`, in half pixels, with the window where `desk` has it.
    fn off_centre(
        desk: &Fake,
        on: Display,
        form: Form,
        rest: egui::Vec2,
        peek: f32,
        progress: f32,
    ) -> i32 {
        let (x, _, width, height) = desk.window.get();
        let scale = on.monitor.scale;
        let window = egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::Vec2::new(width as f32, height as f32) / scale,
        );
        let shown = geometry::capsule_rect(window, form, rest, geometry::PILL, peek, progress);
        let (left, _, right, _) = geometry::to_pixels(shown, window, scale);
        (2 * x + left + right - on.monitor.left - on.monitor.right).abs()
    }

    const SIZES: [(i32, i32); 11] = [
        (3840, 2160),
        (2560, 1440),
        (1920, 1080),
        (1920, 1440),
        (1440, 1080),
        (1280, 960),
        (1280, 720),
        (1024, 768),
        (3440, 1440),
        (5120, 1440),
        (1728, 1080),
    ];
    const PERCENTS: [u32; 5] = [100, 125, 150, 175, 200];

    #[test]
    fn what_is_seen_is_centred_to_the_pixel_on_every_display_and_in_every_state() {
        for form in [Form::ATTACHED, Form::FLOATING] {
            for corner in [(0, 0), (-1920, 540), (3840, -300), (-5120, 0)] {
                for size in SIZES {
                    for percent in PERCENTS {
                        let on = display(1, corner, size, percent);
                        let desk = fake(&[on]);
                        for (open, rest, peek, progress) in [
                            (false, geometry::SLIVER, 0.0, 0.0),
                            (false, geometry::READOUT, 0.0, 0.0),
                            (false, geometry::SLIVER, 1.0, 0.0),
                            (true, geometry::SLIVER, 1.0, 0.4),
                            (true, geometry::SLIVER, 1.0, 1.0),
                        ] {
                            let keeper = keeper(geometry::window_size(open, form));
                            look(&keeper, &desk);
                            // Two half pixels are one pixel.
                            let off = off_centre(&desk, on, form, rest, peek, progress);
                            assert!(
                                off <= 2,
                                "{off} half pixels off: {on:?} open={open} {peek} {progress}"
                            );
                            assert_eq!(desk.window.get().1, on.monitor.top);
                        }
                    }
                }
            }
        }
    }

    /// The bug the owner saw: after a game at a stretched resolution, the
    /// pill stayed where it was on the smaller display.
    #[test]
    fn it_is_centred_again_after_a_stretched_resolution() {
        let desk = fake(&[native(), side()]);
        let keeper = keeper(geometry::window_size(false, Form::ATTACHED));
        assert_eq!(look(&keeper, &desk).0, Look::PutRight);
        let at_first = desk.window.get();
        for size in SIZES {
            for percent in PERCENTS {
                let stretched = display(1, (0, 0), size, percent);
                if stretched == native() {
                    continue;
                }
                *desk.displays.borrow_mut() = vec![stretched, side()];
                // Windows pushes the window onto what is left of the display.
                let (x, y, w, h) = desk.window.get();
                desk.window.set((x.min(size.0 - w), y, w, h));
                look(&keeper, &desk);
                let (x, _, w, _) = desk.window.get();
                assert!((2 * x + w - size.0).abs() <= 1, "{size:?} at {percent} %");
                *desk.displays.borrow_mut() = vec![native(), side()];
                assert!(look(&keeper, &desk).1, "the change is noticed");
                assert_eq!(desk.window.get(), at_first);
                assert_eq!(look(&keeper, &desk), (Look::Right, false));
            }
        }
    }

    #[test]
    fn a_display_that_goes_and_comes_back_has_the_pill_again() {
        let desk = fake(&[native(), side()]);
        let keeper = keeper(egui::Vec2::new(200.0, 40.0));
        keeper.borrow_mut().home = Some(side().name);
        look(&keeper, &desk);
        assert_eq!(desk.window.get(), (-1060, 540, 200, 40));
        *desk.displays.borrow_mut() = vec![native()];
        look(&keeper, &desk);
        assert_eq!(desk.window.get(), (1770, 0, 300, 60));
        // For a moment Windows may name no display at all.
        desk.displays.borrow_mut().clear();
        assert_eq!(look(&keeper, &desk).0, Look::Nothing);
        *desk.displays.borrow_mut() = vec![native(), side()];
        look(&keeper, &desk);
        assert_eq!(desk.window.get(), (-1060, 540, 200, 40));
    }

    #[test]
    fn a_minimized_pill_comes_back() {
        let desk = fake(&[native()]);
        let keeper = keeper(geometry::PILL);
        look(&keeper, &desk);
        desk.minimized.set(true);
        assert_eq!(look(&keeper, &desk).0, Look::PutRight);
        assert!(!desk.minimized.get());
    }

    #[test]
    fn a_place_that_does_not_hold_is_tried_a_few_times_and_reported() {
        let desk = fake(&[native()]);
        let keeper = keeper(geometry::PILL);
        desk.stubborn.set(1);
        assert_eq!(look(&keeper, &desk).0, Look::PutRight);
        desk.window.set((5, 5, 5, 5));
        desk.stubborn.set(u32::MAX);
        desk.puts.set(0);
        assert_eq!(look(&keeper, &desk).0, Look::StillWrong);
        assert_eq!(desk.puts.get() as usize, TRIES);
        assert!(!keeper.borrow().placing);
    }

    #[test]
    fn the_looks_after_a_change_come_to_an_end() {
        let mut keeper = Keeper::default();
        assert_eq!(keeper.next_look(), None);
        let first = keeper.look_again();
        let rest: Vec<_> = std::iter::from_fn(|| keeper.next_look()).collect();
        assert_eq!(first, RECHECKS[0]);
        assert_eq!(rest, RECHECKS[1..]);
        assert_eq!(keeper.next_look(), None);
    }

    #[test]
    fn another_program_that_keeps_moving_the_window_is_left_to_it_for_a_while() {
        let mut keeper = Keeper::default();
        let start = Instant::now();
        for _ in 0..MOST_RETURNS {
            assert_eq!(keeper.moved_by_others(start), RECHECKS[0]);
        }
        let later = start + Duration::from_secs(20);
        assert_eq!(keeper.moved_by_others(later), Duration::from_secs(40));
        // That one look is made, and is not followed by more.
        assert_eq!(keeper.next_look(), None);
        assert_eq!(keeper.moved_by_others(start + TRUCE), RECHECKS[0]);
    }

    /// Ten thousand changes of resolution, scale and display in a row, with
    /// the window shoved about and moves that do not take at once.
    #[test]
    fn it_ends_up_centred_whatever_happened() {
        let mut seed = 0x2545_F491_4F6C_DD1D_u64;
        let mut random = move |below: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % below as u64) as usize
        };
        let desk = fake(&[native()]);
        let keeper = keeper(geometry::PILL);
        for step in 0..10_000 {
            let main = display(1, (0, 0), SIZES[random(SIZES.len())], PERCENTS[random(5)]);
            let other = display(
                2,
                (-1920, random(900) as i32 - 450),
                SIZES[random(SIZES.len())],
                100,
            );
            *desk.displays.borrow_mut() = if random(3) == 0 {
                vec![main]
            } else {
                vec![other, main]
            };
            {
                let mut keeper = keeper.borrow_mut();
                keeper.home = [None, Some(main.name), Some(other.name)][random(3)];
                let form = [Form::ATTACHED, Form::FLOATING][random(2)];
                let size = geometry::window_size(random(2) == 0, form);
                keeper.size = Some((size.x, size.y));
            }
            desk.window
                .set((random(5000) as i32 - 2500, random(500) as i32, 300, 60));
            desk.minimized.set(random(10) == 0);
            desk.stubborn.set(random(TRIES) as u32);
            look(&keeper, &desk);
            let on = keeper.borrow().on.expect("a display").monitor;
            let (x, y, width, _) = desk.window.get();
            assert!(
                (2 * x + width - on.left - on.right).abs() <= 1 && y == on.top,
                "step {step}: {on:?}"
            );
        }
    }
}
