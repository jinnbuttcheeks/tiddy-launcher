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
    /// The window in front is maximized. A maximized window overhangs its
    /// display by its invisible borders, so it "covers" the display whenever
    /// the taskbar is out of the way, without being full-screen.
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
pub fn set_hide_over_games(hide: bool) {
    HIDE_OVER_GAMES.store(hide, std::sync::atomic::Ordering::Relaxed);
}

/// Whether the pill should be hidden for `foreground`, given the owner's
/// choice about borderless programs.
pub fn hides(foreground: Foreground, over_games: bool) -> bool {
    should_hide(foreground) || (over_games && is_full_screen(foreground))
}

/// Whether a full-screen program is in front, exclusive or borderless.
///
/// The desktop covers the whole display too, so it never counts, and neither
/// does a maximized window. Windows' own report catches exclusive
/// full-screen programs; the covering check catches borderless ones, which
/// are plain windows sized to the display and never maximized.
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
    if unsafe { GetForegroundWindow() }.0 as isize == own {
        return;
    }
    let full = is_full_screen(foreground);
    FULL_SCREEN_IN_FRONT.store(full, std::sync::atomic::Ordering::Relaxed);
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

/// Reads the state of the window in front. `own` is Tiddy's window handle.
pub fn read(own: isize) -> Foreground {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    };
    use windows::Win32::UI::Shell::{
        QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
        SHQueryUserNotificationState,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetClassNameW, GetForegroundWindow, GetWindowRect, IsZoomed,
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

        let mut rect = RECT::default();
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let covers_display = GetWindowRect(window, &mut rect).is_ok()
            && GetMonitorInfoW(
                MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST),
                &mut info,
            )
            .as_bool()
            && covers(
                RectPx {
                    left: info.rcMonitor.left,
                    top: info.rcMonitor.top,
                    right: info.rcMonitor.right,
                    bottom: info.rcMonitor.bottom,
                },
                RectPx {
                    left: rect.left,
                    top: rect.top,
                    right: rect.right,
                    bottom: rect.bottom,
                },
            );
        Foreground {
            shell_says_busy,
            exclusive,
            covers_display,
            maximized: IsZoomed(window).as_bool(),
            is_shell_or_self,
        }
    }
}

/// Starts a thread that hides the pill while a full-screen program is in
/// front and shows it again afterwards. It acts on the window directly,
/// because a hidden window may not be given frames to draw. It also keeps
/// track of the window in front, so the keyboard can be handed back to it.
pub fn watch(win: crate::win::Win) {
    crate::quiet::spawn("tiddy-foreground", move || {
        loop {
            crate::quiet::count(crate::quiet::Source::ForegroundCheck);
            win.note_foreground();
            // An open panel is Tiddy in front, which never counts.
            let foreground = read(win.raw());
            note(win.raw(), foreground);
            // The taskbar's guard windows step aside for a full-screen
            // program, whether or not the panel happens to be open.
            crate::taskbar::set_full_screen_in_front(is_full_screen(foreground));
            let over_games = HIDE_OVER_GAMES.load(std::sync::atomic::Ordering::Relaxed);
            let hide = !win.panel_open() && hides(foreground, over_games);
            if hide && !win.is_hidden() {
                win.hide();
            } else if !hide && win.is_hidden() {
                win.show_quietly();
                win.request_repaint();
            }
            std::thread::sleep(std::time::Duration::from_secs(1));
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
    fn an_ordinary_window_does_not_hide_the_pill() {
        assert!(!is_full_screen(foreground(false, false, false)));
    }

    #[test]
    fn the_desktop_the_taskbar_and_tiddy_itself_never_hide_the_pill() {
        assert!(!is_full_screen(foreground(false, true, true)));
        assert!(!is_full_screen(foreground(true, true, true)));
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
    fn shell_classes_are_recognised() {
        assert!(is_shell_class("Progman"));
        assert!(is_shell_class("WorkerW"));
        assert!(is_shell_class("Shell_TrayWnd"));
        assert!(!is_shell_class("UnityWndClass"));
        assert!(!is_shell_class("Chrome_WidgetWin_1"));
    }
}
