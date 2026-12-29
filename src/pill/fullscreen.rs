//! Deciding when a full-screen program is in front, so the pill can hide.

/// A rectangle in screen pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RectPx {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// True when `window` covers the whole of `display`.
pub fn covers(display: RectPx, window: RectPx) -> bool {
    window.left <= display.left
        && window.top <= display.top
        && window.right >= display.right
        && window.bottom >= display.bottom
}

/// What is known about the window in front.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Foreground {
    /// Windows itself reports a full-screen or presentation program.
    pub shell_says_busy: bool,
    /// Windows reports a program that has taken the whole display for
    /// itself (exclusive full screen), which no other window can be shown
    /// over.
    pub exclusive: bool,
    /// The window in front covers the display it is on.
    pub covers_display: bool,
    /// The window in front is maximized, with a border or title bar to
    /// restore it by. Such a window overhangs its display by its invisible
    /// borders, so it "covers" the display whenever the taskbar is out of
    /// the way, without being full-screen. Some games maximize a window that
    /// has neither (Call of Duty does), and those are full-screen.
    pub maximized: bool,
    /// The window in front is the desktop, the taskbar, or Tiddy itself.
    pub is_shell_or_self: bool,
}

/// Whether the pill should be hidden: only for a program that has taken
/// the display for itself. Over a borderless full-screen program the pill
/// stays, as its sliver on the top edge.
pub fn should_hide(foreground: Foreground) -> bool {
    !foreground.is_shell_or_self && foreground.exclusive
}

/// The owner's choice to have the pill out of the way over every
/// full-screen program, not only those it cannot be shown over.
static HIDE_OVER_GAMES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Sets whether the pill hides over borderless full-screen programs too.
/// The watching thread is woken, so the change shows at once.
pub fn set_hide_over_games(hide: bool) {
    if HIDE_OVER_GAMES.swap(hide, std::sync::atomic::Ordering::Relaxed) != hide {
        crate::quiet::ring();
    }
}

/// Whether the pill should be hidden for `foreground`, given the owner's
/// choice about borderless programs.
pub fn hides(foreground: Foreground, over_games: bool) -> bool {
    should_hide(foreground) || (over_games && is_full_screen(foreground))
}

/// Whether the pill is to be hidden now: for `foreground`, but not while its
/// panel is open, nor while the owner has just asked for it.
fn keeps_away(foreground: Foreground, over_games: bool, open: bool, summoned: bool) -> bool {
    !open && !summoned && hides(foreground, over_games)
}

/// Whether a full-screen program is in front, exclusive or borderless.
///
/// The desktop covers the whole display too, so it never counts, and neither
/// does a maximized window. Windows' own report catches exclusive
/// full-screen programs; the covering check catches borderless ones, which
/// are plain windows sized to the display.
pub fn is_full_screen(foreground: Foreground) -> bool {
    if foreground.is_shell_or_self {
        return false;
    }
    foreground.shell_says_busy || (foreground.covers_display && !foreground.maximized)
}

/// True while a full-screen program, exclusive or borderless, is in front,
/// as last found. The blur behind a glass capsule is kept off while it is,
/// because Windows would otherwise work the blur out again for every frame
/// the program draws.
static FULL_SCREEN_IN_FRONT: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// The window in front when that was found, other than Tiddy's own.
static FULL_SCREEN_WINDOW: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

/// Whether the full-screen program with the window `at`, now behind Tiddy's
/// panel, is still there and still drawn.
fn still_draws(at: isize) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::IsIconic;
    use crate::peek::window;
    // SAFETY: IsIconic accepts any handle.
    window::exists(at) && window::is_visible(at) && !unsafe { IsIconic(window::handle(at)) }.as_bool()
}

/// Whether a full-screen program was in front when last looked at: once a
/// second by [`watch`], and by [`check_now`].
pub fn full_screen_in_front() -> bool {
    FULL_SCREEN_IN_FRONT.load(std::sync::atomic::Ordering::Relaxed)
}

/// Looks at the window in front now, rather than waiting up to a second
/// for [`watch`], and returns whether it is a full-screen program. `own` is
/// Tiddy's window handle. While Tiddy itself is in front, the program
/// behind it keeps the answer it had, since it is still drawing there.
pub fn check_now(own: isize) -> bool {
    note(own, read(own));
    full_screen_in_front()
}

/// Records whether `foreground` is a full-screen program, unless the window
/// in front is Tiddy's own: the panel holding the keyboard over a game does
/// not stop the game drawing behind it.
fn note(own: isize, foreground: Foreground) {
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    // SAFETY: GetForegroundWindow takes no arguments.
    let front = unsafe { GetForegroundWindow() }.0 as isize;
    let full = if front == own {
        // Unless that game has gone meanwhile, or no longer fills its
        // display: nothing says so while Tiddy stays in front.
        let game = FULL_SCREEN_WINDOW.load(std::sync::atomic::Ordering::Relaxed);
        full_screen_in_front() && still_draws(game)
    } else {
        FULL_SCREEN_WINDOW.store(front, std::sync::atomic::Ordering::Relaxed);
        is_full_screen(foreground)
    };
    if FULL_SCREEN_IN_FRONT.swap(full, std::sync::atomic::Ordering::Relaxed) != full {
        // Threads that rest while a full-screen program is in front, and
        // wake again when it leaves, are told at once.
        crate::quiet::ring();
    }
    if full {
        // Off at once, from this thread: the pill may be idle and not
        // drawing, and a blur left over a game would cost it every frame.
        super::backdrop::hide_from_any_thread();
    }
}

/// Window classes that belong to the Windows shell and cover the display
/// without being a full-screen program.
pub fn is_shell_class(class: &str) -> bool {
    matches!(
        class,
        "Progman"
            | "WorkerW"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "Windows.UI.Core.CoreWindow"
            | "XamlExplorerHostIslandWindow"
            | "ForegroundStaging"
            | "MultitaskingViewFrame"
    )
}

/// Whether a window of this style has a border to size it by or a title
/// bar, as every ordinary program's has, even one that draws its own.
fn has_frame(style: u32) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{WS_CAPTION, WS_THICKFRAME};
    style & WS_THICKFRAME.0 != 0 || style & WS_CAPTION.0 == WS_CAPTION.0
}

/// Whether the window `at` covers the whole of the display it is on.
pub fn fills_display(at: isize) -> bool {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    };
    use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;
    let window = crate::peek::window::handle(at);
    let mut rect = RECT::default();
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: a stale window makes these fail, and they write only into
    // locals of the correct type and size.
    let read = unsafe {
        GetWindowRect(window, &mut rect).is_ok()
            && GetMonitorInfoW(MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST), &mut info).as_bool()
    };
    let px = |rect: RECT| RectPx {
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
    };
    read && covers(px(info.rcMonitor), px(rect))
}

/// Whether the window `at` fills its display as a game does, and not as the
/// desktop or a maximized window.
pub(super) fn is_like_a_game(at: isize) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::IsZoomed;
    // SAFETY: a question about a window, which may already be gone.
    let maximized = unsafe { IsZoomed(crate::peek::window::handle(at)) }.as_bool();
    !maximized && fills_display(at) && !is_shell_class(&crate::peek::window::class_name(at))
}

/// Reads the state of the window in front. `own` is Tiddy's window handle.
pub fn read(own: isize) -> Foreground {
    use windows::Win32::UI::Shell::{
        QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
        SHQueryUserNotificationState,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GWL_STYLE, GetClassNameW, GetForegroundWindow, GetWindowLongPtrW, IsZoomed,
    };

    // SAFETY: every call takes a window handle that may be stale, which these
    // functions tolerate by failing, and writes only into locals of the
    // correct type and size.
    unsafe {
        let state = SHQueryUserNotificationState().ok();
        let shell_says_busy = state.is_some_and(|state| {
            state == QUNS_BUSY
                || state == QUNS_RUNNING_D3D_FULL_SCREEN
                || state == QUNS_PRESENTATION_MODE
        });
        let exclusive = state == Some(QUNS_RUNNING_D3D_FULL_SCREEN);
        let window = GetForegroundWindow();
        if window.is_invalid() {
            return Foreground {
                shell_says_busy,
                exclusive,
                covers_display: false,
                maximized: false,
                is_shell_or_self: true,
            };
        }
        let mut class = [0_u16; 128];
        let length = GetClassNameW(window, &mut class).max(0) as usize;
        let class = String::from_utf16_lossy(&class[..length]);
        let is_shell_or_self = window.0 as isize == own || is_shell_class(&class);

        let covers_display = fills_display(window.0 as isize);
        Foreground {
            shell_says_busy,
            exclusive,
            covers_display,
            maximized: IsZoomed(window).as_bool()
                && has_frame(GetWindowLongPtrW(window, GWL_STYLE) as u32),
            is_shell_or_self,
        }
    }
}

/// When the window in front is looked at again after Windows said it
/// changed, counted from that moment. A game often makes its window
/// full screen a little while after it comes to the front.
pub const LOOK_AGAIN: [std::time::Duration; 4] = [
    std::time::Duration::from_millis(500),
    std::time::Duration::from_millis(1500),
    std::time::Duration::from_secs(4),
    std::time::Duration::from_secs(10),
];

/// The longest the window in front goes without a look, in case Windows
/// changed it without saying so.
pub const LOOK_AT_LEAST_EVERY: std::time::Duration = std::time::Duration::from_secs(15);

/// How long to wait before the next look at the window in front, given how
/// long ago Windows last said something changed and how long ago the last
/// look was.
pub fn next_look(
    since_change: std::time::Duration,
    since_look: std::time::Duration,
) -> std::time::Duration {
    let again = LOOK_AGAIN
        .iter()
        .find(|at| **at > since_change)
        .map(|at| *at - since_change);
    let at_least = LOOK_AT_LEAST_EVERY.saturating_sub(since_look);
    again.map_or(at_least, |again| again.min(at_least))
}

/// The message the shell sends the watching window when a full-screen
/// program opens or closes.
const APPBAR_MESSAGE: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 7;

/// The watching window, registered with the shell, so it can be taken off
/// the shell's list when Tiddy closes.
static APPBAR: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

thread_local! {
    /// Set when Windows has said the window in front may have changed.
    static CHANGED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

unsafe extern "system" fn on_event(
    _hook: windows::Win32::UI::Accessibility::HWINEVENTHOOK,
    _event: u32,
    _window: windows::Win32::Foundation::HWND,
    _object: i32,
    _child: i32,
    _thread: u32,
    _time: u32,
) {
    CHANGED.with(|changed| changed.set(true));
}

unsafe extern "system" fn watch_procedure(
    window: windows::Win32::Foundation::HWND,
    message: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    if message == APPBAR_MESSAGE && wparam.0 as u32 == windows::Win32::UI::Shell::ABN_FULLSCREENAPP
    {
        CHANGED.with(|changed| changed.set(true));
        return windows::Win32::Foundation::LRESULT(0);
    }
    if message != 0 && message == SHELL_STARTED.load(std::sync::atomic::Ordering::Relaxed) {
        // Explorer has started again, with an empty list.
        register(window);
        CHANGED.with(|changed| changed.set(true));
    }
    // SAFETY: the arguments are passed on exactly as Windows gave them.
    unsafe { windows::Win32::UI::WindowsAndMessaging::DefWindowProcW(window, message, wparam, lparam) }
}

/// The message Explorer sends every window when it has started.
static SHELL_STARTED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Puts the watching `window` on the shell's list. Registered without a place
/// on the screen: it takes no room from other windows, and only hears about
/// full-screen programs.
fn register(window: windows::Win32::Foundation::HWND) {
    use windows::Win32::UI::Shell::{ABM_NEW, APPBARDATA, SHAppBarMessage};
    let mut data = APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        hWnd: window,
        uCallbackMessage: APPBAR_MESSAGE,
        ..Default::default()
    };
    // SAFETY: the structure is fully set up for a window of this thread.
    if unsafe { SHAppBarMessage(ABM_NEW, &mut data) } != 0 {
        APPBAR.store(window.0 as isize, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Makes the hidden window the shell tells about full-screen programs, and
/// asks Windows to say whenever another window comes to the front or a
/// window is minimized or restored. Windows queues those to this thread;
/// nothing runs inside any other program.
fn listen() {
    use windows::Win32::UI::Accessibility::SetWinEventHook;
    use windows::Win32::UI::WindowsAndMessaging::{
        ChangeWindowMessageFilterEx, CreateWindowExW, EVENT_SYSTEM_FOREGROUND,
        EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART, MSGFLT_ALLOW, RegisterClassW,
        RegisterWindowMessageW, WINEVENT_OUTOFCONTEXT, WNDCLASSW, WS_EX_TOOLWINDOW, WS_POPUP,
    };
    use windows::core::w;
    // SAFETY: the class and window are this thread's own, with static
    // strings and a procedure that lives for the whole program. The hooks
    // are out of context, so their procedure runs on this thread only.
    unsafe {
        let instance = windows::Win32::System::LibraryLoader::GetModuleHandleW(None)
            .unwrap_or_default()
            .into();
        let class = WNDCLASSW {
            lpfnWndProc: Some(watch_procedure),
            hInstance: instance,
            lpszClassName: w!("TiddyForegroundWatch"),
            ..Default::default()
        };
        RegisterClassW(&class);
        if let Ok(window) = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w!("TiddyForegroundWatch"),
            w!(""),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance),
            None,
        ) {
            let started = RegisterWindowMessageW(w!("TaskbarCreated"));
            SHELL_STARTED.store(started, std::sync::atomic::Ordering::Relaxed);
            // With administrator rights the window would not otherwise hear
            // from an Explorer running without them.
            for message in [started, APPBAR_MESSAGE] {
                let _ = ChangeWindowMessageFilterEx(window, message, MSGFLT_ALLOW, None);
            }
            register(window);
        }
        for (first, last) in [
            (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
            (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
        ] {
            let _ = SetWinEventHook(first, last, None, Some(on_event), 0, 0, WINEVENT_OUTOFCONTEXT);
        }
    }
}

/// Takes the watching window off the shell's list. Called as Tiddy closes.
pub fn on_exit() {
    use windows::Win32::UI::Shell::{ABM_REMOVE, APPBARDATA, SHAppBarMessage};
    let window = APPBAR.swap(0, std::sync::atomic::Ordering::Relaxed);
    if window == 0 {
        return;
    }
    let mut data = APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        hWnd: windows::Win32::Foundation::HWND(window as *mut _),
        ..Default::default()
    };
    // SAFETY: the structure is fully set up for a window Tiddy registered.
    unsafe {
        SHAppBarMessage(ABM_REMOVE, &mut data);
    }
}

/// Starts a thread that hides the pill while a full-screen program is in
/// front and shows it again afterwards. It acts on the window directly,
/// because a hidden window may not be given frames to draw. It also keeps
/// track of the window in front, so the keyboard can be handed back to it.
///
/// It looks only when Windows says the window in front changed (another
/// window came to the front, a window was minimized or restored, or the
/// shell saw a full-screen program open or close), a few times shortly
/// after that, when Tiddy's own state changed, and otherwise every
/// [`LOOK_AT_LEAST_EVERY`].
///
/// The same looks tell whether the game in front has stopped answering,
/// which goes to `hangs`, and whether it is over, which goes to `over`.
pub(super) fn watch(
    win: crate::win::Win,
    hangs: std::sync::mpsc::Sender<super::hung::News>,
    over: std::sync::mpsc::Sender<()>,
) {
    crate::quiet::spawn("tiddy-foreground", move || {
        use windows::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, MSG, MsgWaitForMultipleObjects, PM_REMOVE, PeekMessageW, QS_ALLINPUT,
            TranslateMessage,
        };
        use std::time::Instant;
        crate::quiet::background_thread();
        let doorbell = crate::quiet::Doorbell::new();
        listen();
        let mut changed_at = Instant::now();
        let mut vigil = super::hung::Vigil::default();
        let mut finish = super::reopen::Finish::default();
        loop {
            crate::quiet::count(crate::quiet::Source::ForegroundCheck);
            let looked_at = Instant::now();
            win.note_foreground();
            crate::profiles::keeper::note_front(crate::peek::window::foreground());
            // An open panel is Tiddy in front, which never counts.
            let foreground = read(win.raw());
            let was_full = full_screen_in_front();
            note(win.raw(), foreground);
            if was_full && !full_screen_in_front() {
                // The interface may have work put off until the game left.
                win.request_repaint();
            }
            // The taskbar's guard windows step aside for a full-screen
            // program, whether or not the panel happens to be open.
            crate::taskbar::set_full_screen_in_front(is_full_screen(foreground));
            if let Some(news) = vigil.look() {
                let _ = hangs.send(news);
                win.request_repaint();
            }
            if finish.look() {
                let _ = over.send(());
                win.request_repaint();
            }
            // A pill that is kept out of the way still says that a game
            // hangs, unless nothing can be shown over the game.
            let over_games =
                !vigil.told() && HIDE_OVER_GAMES.load(std::sync::atomic::Ordering::Relaxed);
            let hide = keeps_away(foreground, over_games, win.panel_open(), win.is_summoned());
            if hide && !win.is_hidden() {
                win.hide();
            } else if !hide && win.is_hidden() {
                win.show_quietly();
                win.request_repaint();
            }
            // Wait for Windows to say something changed, for the doorbell,
            // or for the next look on the schedule.
            loop {
                let wait = next_look(changed_at.elapsed(), looked_at.elapsed());
                let sooner = [vigil.next_look(), finish.next_look()];
                let wait = sooner.into_iter().flatten().fold(wait, |wait, look| {
                    wait.min(look.saturating_sub(looked_at.elapsed()))
                });
                // SAFETY: the doorbell's handle stays valid; the message is
                // a local that Windows fills.
                let woke = unsafe {
                    MsgWaitForMultipleObjects(
                        Some(&[doorbell.handle()]),
                        false,
                        u32::try_from(wait.as_millis()).unwrap_or(u32::MAX - 1),
                        QS_ALLINPUT,
                    )
                };
                unsafe {
                    let mut message = MSG::default();
                    while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                        let _ = TranslateMessage(&message);
                        DispatchMessageW(&message);
                    }
                }
                if CHANGED.with(|changed| changed.replace(false)) {
                    changed_at = Instant::now();
                    break;
                }
                // The doorbell (index 0), or the time for the next look.
                if woke.0 == 0 || woke == windows::Win32::Foundation::WAIT_TIMEOUT {
                    break;
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const DISPLAY: RectPx = RectPx {
        left: 0,
        top: 0,
        right: 3840,
        bottom: 2160,
    };

    fn window(left: i32, top: i32, right: i32, bottom: i32) -> RectPx {
        RectPx {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn covers_is_true_for_an_equal_or_larger_window() {
        assert!(covers(DISPLAY, DISPLAY));
        assert!(covers(DISPLAY, window(-8, -8, 3848, 2168)));
    }

    #[test]
    fn covers_is_false_when_one_pixel_short_on_any_side() {
        assert!(!covers(DISPLAY, window(1, 0, 3840, 2160)));
        assert!(!covers(DISPLAY, window(0, 1, 3840, 2160)));
        assert!(!covers(DISPLAY, window(0, 0, 3839, 2160)));
        assert!(!covers(DISPLAY, window(0, 0, 3840, 2159)));
    }

    fn foreground(busy: bool, covers: bool, shell: bool) -> Foreground {
        Foreground {
            shell_says_busy: busy,
            exclusive: false,
            covers_display: covers,
            maximized: false,
            is_shell_or_self: shell,
        }
    }

    #[test]
    fn a_covering_window_or_a_busy_report_hides_the_pill() {
        assert!(is_full_screen(foreground(false, true, false)));
        assert!(is_full_screen(foreground(true, false, false)));
        assert!(is_full_screen(foreground(true, true, false)));
    }

    #[test]
    fn only_an_exclusive_program_hides_the_pill() {
        // Borderless: covers the display, and the pill stays.
        assert!(!should_hide(foreground(true, true, false)));
        let exclusive = Foreground {
            exclusive: true,
            ..foreground(true, true, false)
        };
        assert!(should_hide(exclusive));
        assert!(!should_hide(Foreground {
            is_shell_or_self: true,
            ..exclusive
        }));
    }

    #[test]
    fn the_owner_can_have_it_hide_over_borderless_games_too() {
        let borderless = foreground(true, true, false);
        assert!(!hides(borderless, false));
        assert!(hides(borderless, true));
        // An ordinary window never hides it, whatever the choice.
        assert!(!hides(foreground(false, false, false), true));
    }

    #[test]
    fn a_pill_that_was_just_asked_for_stays_until_it_has_answered() {
        let exclusive = Foreground {
            exclusive: true,
            ..foreground(true, true, false)
        };
        assert!(keeps_away(exclusive, false, false, false));
        assert!(!keeps_away(exclusive, false, false, true));
        assert!(!keeps_away(exclusive, false, true, false));
    }

    #[test]
    fn a_game_that_is_gone_no_longer_counts_behind_the_panel() {
        assert!(!still_draws(0));
        assert!(!still_draws(0x7FFF_FFF1));
    }

    #[test]
    fn an_ordinary_window_does_not_hide_the_pill() {
        assert!(!is_full_screen(foreground(false, false, false)));
    }

    #[test]
    fn the_desktop_the_taskbar_and_tiddy_itself_never_hide_the_pill() {
        assert!(!is_full_screen(foreground(false, true, true)));
        assert!(!is_full_screen(foreground(true, true, true)));
    }

    #[test]
    fn a_frame_tells_a_maximized_program_from_a_borderless_game() {
        // Call of Duty's window: visible and maximized, with no frame.
        assert!(!has_frame(0x1500_0000));
        // An ordinary maximized window, and one that draws its own title.
        assert!(has_frame(0x15CF_0000));
        assert!(has_frame(0x1507_0000));
    }

    #[test]
    fn a_maximized_window_is_not_full_screen() {
        // With the taskbar hidden, a maximized window overhangs the display
        // on every side. It must not hide the pill.
        let maximized = Foreground {
            maximized: true,
            ..foreground(false, true, false)
        };
        assert!(!is_full_screen(maximized));
        // Windows' own report still wins, for a maximized presentation.
        let busy = Foreground {
            maximized: true,
            ..foreground(true, true, false)
        };
        assert!(is_full_screen(busy));
    }

    #[test]
    fn the_window_in_front_is_looked_at_again_shortly_after_a_change_then_rarely() {
        use std::time::Duration;
        let ms = Duration::from_millis;
        // Just after a change: the first look again is half a second later.
        assert_eq!(next_look(ms(0), ms(0)), ms(500));
        assert_eq!(next_look(ms(200), ms(200)), ms(300));
        // Then at 1.5, 4 and 10 seconds after the change.
        assert_eq!(next_look(ms(500), ms(0)), ms(1000));
        assert_eq!(next_look(ms(1500), ms(0)), ms(2500));
        assert_eq!(next_look(ms(4000), ms(0)), ms(6000));
        // After that, only the rare look in case a change went unheard.
        assert_eq!(next_look(ms(10_000), ms(0)), LOOK_AT_LEAST_EVERY);
        assert_eq!(next_look(Duration::from_secs(600), ms(5000)), ms(10_000));
        // The rare look is never put off by the schedule after a change.
        assert_eq!(next_look(ms(4000), ms(14_000)), ms(1000));
        assert_eq!(next_look(Duration::from_secs(600), Duration::from_secs(60)), Duration::ZERO);
    }

    #[test]
    fn shell_classes_are_recognised() {
        assert!(is_shell_class("Progman"));
        assert!(is_shell_class("WorkerW"));
        assert!(is_shell_class("Shell_TrayWnd"));
        assert!(!is_shell_class("UnityWndClass"));
        assert!(!is_shell_class("Chrome_WidgetWin_1"));
    }
}
