//! Where the page goes when it is shown in Tiddy's panel and when it is put
//! away, and what happens to the keyboard when it is put away. Pure
//! decisions, so they can be tested without windows.
//!
//! The page is shown by placing the browser's window, which is nothing but
//! the page, exactly over a hole Tiddy cuts in its own window, just below
//! Tiddy in the order of windows.

use super::window::Rect;

/// A display, as far as placing the page is concerned.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Display {
    pub rect: Rect,
    pub scale: f32,
    pub primary: bool,
}

/// How far below the lowest display the put-away window waits, in pixels.
const AWAY_GAP: i32 = 200;

/// Where the window waits while only its picture is shown, pinned over the
/// game: below every display, so the window itself is not seen, and straight
/// under `near` (the display the panel is on), so Windows keeps giving it
/// that display's scale and its size does not change. `size` is the size
/// it has while shown.
pub fn away_rect(displays: &[Display], size: (i32, i32), near: Rect) -> Rect {
    let lowest = displays
        .iter()
        .map(|display| display.rect.bottom)
        .chain(std::iter::once(near.bottom))
        .max()
        .unwrap_or(near.bottom);
    Rect::from_size(near.left, lowest + AWAY_GAP, size.0, size.1)
}

/// True when the point `(x, y)` on the desktop is on the page.
pub fn over(page: Rect, x: i32, y: i32) -> bool {
    x >= page.left && x < page.right && y >= page.top && y < page.bottom
}

/// What becomes of the keyboard when the page is put away.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keyboard {
    /// The page did not have it, so nothing changes.
    Stays,
    /// The page had it: it goes back to this window, which had it before.
    Back(isize),
    /// The page had it and there is no window to give it back to.
    Nowhere,
}

/// Decides where the keyboard goes when the page is put away. `foreground`
/// is the window that has it now, `page` the reference window, `return_to`
/// the window that had it before the panel opened (0 if none was noted)
/// and `own` Tiddy's window.
pub fn keyboard_after_park(
    foreground: isize,
    page: isize,
    return_to: isize,
    own: isize,
) -> Keyboard {
    if foreground == 0 || foreground != page {
        return Keyboard::Stays;
    }
    if return_to == 0 || return_to == page || return_to == own {
        return Keyboard::Nowhere;
    }
    Keyboard::Back(return_to)
}

/// Whether a press of the mouse button on the page should hand the page
/// the keyboard. Only when Tiddy has the keyboard already, that is when the
/// game gave it up when the panel opened; while the game still has it, the
/// page is used with the mouse alone and the game keeps the keyboard.
pub fn click_takes_keyboard(
    pressed_now: bool,
    pressed_before: bool,
    on_page: bool,
    foreground: isize,
    own: isize,
) -> bool {
    pressed_now && !pressed_before && on_page && foreground == own && own != 0
}

/// What the interface asked for last, and what it wants now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placed {
    pub reference: u64,
    /// The page's rectangle on the desktop, in pixels.
    pub page: Rect,
}

/// What the interface sends to Peek's thread to get from `sent` to `want`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Nothing,
    Show(Placed),
    Park,
}

pub fn step(sent: Option<Placed>, want: Option<Placed>) -> Step {
    match (sent, want) {
        (a, b) if a == b => Step::Nothing,
        (_, Some(placed)) => Step::Show(placed),
        (Some(_), None) => Step::Park,
        (None, None) => Step::Nothing,
    }
}

/// When the page may be shown, as the interface sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct View {
    /// The panel is fully open, on the Peek tab, with nothing over it.
    pub settled: bool,
    /// The reference the tab is showing.
    pub reference: Option<u64>,
    /// The browser stopped while showing it, so it waits to be asked for
    /// again.
    pub closed: bool,
    /// The page's rectangle on the desktop, once the window has its new
    /// size.
    pub page: Option<Rect>,
}

/// The page the interface wants shown, if any.
pub fn wanted(view: View) -> Option<Placed> {
    if !view.settled || view.closed {
        return None;
    }
    Some(Placed {
        reference: view.reference?,
        page: view.page.filter(|page| !page.is_empty())?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display(left: i32, top: i32, width: i32, height: i32) -> Display {
        Display {
            rect: Rect::from_size(left, top, width, height),
            scale: 1.0,
            primary: left == 0 && top == 0,
        }
    }

    #[test]
    fn put_away_it_is_below_every_display_at_its_own_size() {
        let displays = [display(0, 0, 1920, 1440), display(-1920, 0, 1920, 1080)];
        let away = away_rect(&displays, (1300, 800), displays[0].rect);
        assert_eq!((away.width(), away.height()), (1300, 800));
        for d in &displays {
            assert!(away.intersect(d.rect).is_empty());
        }
        assert_eq!(away.left, 0);
        assert!(away.top >= 1440);
        // Under the second display when the panel is there.
        let away = away_rect(&displays, (1300, 800), displays[1].rect);
        assert_eq!(away.left, -1920);
        assert!(away.top >= 1440);
        // No displays known: still below the one it was near.
        assert!(away_rect(&[], (10, 10), Rect::from_size(0, 0, 100, 100)).top >= 100);
    }

    #[test]
    fn the_pointer_is_on_the_page_inside_its_edges() {
        let page = Rect::new(10, 20, 110, 220);
        assert!(over(page, 10, 20));
        assert!(over(page, 109, 219));
        assert!(!over(page, 110, 100));
        assert!(!over(page, 50, 19));
    }

    #[test]
    fn the_keyboard_goes_back_only_if_the_page_took_it() {
        let (page, game, own) = (30, 10, 20);
        assert_eq!(keyboard_after_park(game, page, game, own), Keyboard::Stays);
        assert_eq!(keyboard_after_park(own, page, game, own), Keyboard::Stays);
        assert_eq!(keyboard_after_park(0, page, game, own), Keyboard::Stays);
        assert_eq!(
            keyboard_after_park(page, page, game, own),
            Keyboard::Back(game)
        );
        assert_eq!(keyboard_after_park(page, page, 0, own), Keyboard::Nowhere);
        assert_eq!(keyboard_after_park(page, page, own, own), Keyboard::Nowhere);
    }

    #[test]
    fn a_click_hands_over_the_keyboard_only_once_tiddy_has_it() {
        let own = 20;
        assert!(click_takes_keyboard(true, false, true, own, own));
        // The game still has the keyboard: the click is the mouse's alone.
        assert!(!click_takes_keyboard(true, false, true, 10, own));
        // Held down, not a new press; or not on the page.
        assert!(!click_takes_keyboard(true, true, true, own, own));
        assert!(!click_takes_keyboard(true, false, false, own, own));
        assert!(!click_takes_keyboard(false, false, true, own, own));
    }

    #[test]
    fn the_page_shows_only_once_the_panel_has_settled() {
        let page = Rect::new(0, 0, 100, 100);
        let ready = View {
            settled: true,
            reference: Some(7),
            closed: false,
            page: Some(page),
        };
        assert_eq!(wanted(ready), Some(Placed { reference: 7, page }));
        assert_eq!(
            wanted(View {
                settled: false,
                ..ready
            }),
            None
        );
        assert_eq!(
            wanted(View {
                reference: None,
                ..ready
            }),
            None
        );
        assert_eq!(
            wanted(View {
                closed: true,
                ..ready
            }),
            None
        );
        assert_eq!(
            wanted(View {
                page: None,
                ..ready
            }),
            None
        );
        assert_eq!(
            wanted(View {
                page: Some(Rect::default()),
                ..ready
            }),
            None
        );
    }

    #[test]
    fn only_changes_are_sent() {
        let a = Placed {
            reference: 1,
            page: Rect::new(0, 0, 10, 10),
        };
        let b = Placed { reference: 2, ..a };
        let moved = Placed {
            page: Rect::new(5, 0, 15, 10),
            ..a
        };
        assert_eq!(step(None, None), Step::Nothing);
        assert_eq!(step(None, Some(a)), Step::Show(a));
        assert_eq!(step(Some(a), Some(a)), Step::Nothing);
        assert_eq!(step(Some(a), Some(b)), Step::Show(b));
        assert_eq!(step(Some(a), Some(moved)), Step::Show(moved));
        assert_eq!(step(Some(a), None), Step::Park);
    }
}
