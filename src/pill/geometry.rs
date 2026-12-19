//! Where the pill's window goes.
//!
//! The window is exactly the pill when closed, so a click beside the pill
//! reaches whatever is underneath, and exactly the panel when open. Both hang
//! from the top centre of the display.

use eframe::egui::{Pos2, Rect, Vec2};

/// Size of the closed pill, in points. It is wide enough for the clock
/// with the temperatures and frame rate beside it.
pub const PILL: Vec2 = Vec2::new(236.0, 36.0);
/// Size of the pill at rest, in points: a sliver on the top edge that grows
/// into the pill while the pointer is on it.
pub const SLIVER: Vec2 = Vec2::new(72.0, 5.0);
/// Size of the pill at rest while a game is drawing: a strip just tall
/// enough for the temperatures and frame rate in small text.
pub const READOUT: Vec2 = Vec2::new(150.0, 16.0);
/// Size of the open panel, in points.
pub const PANEL: Vec2 = Vec2::new(860.0, 600.0);
/// Room left around the open panel, at the sides and below. It is zero: the
/// window is cut to the panel's own rectangle, which leaves no room to draw
/// a shadow.
pub const SHADOW: f32 = 0.0;

/// The window's rectangle on `display`, closed or open: centred across the
/// top and touching the top edge. Closed, it is exactly the pill. Open, it is
/// the panel plus room at the sides and below for the panel's shadow. A
/// display narrower or shorter than that gets a window that fits it.
pub fn window_rect(display: Rect, open: bool) -> Rect {
    let wanted = if open {
        Vec2::new(PANEL.x + SHADOW * 2.0, PANEL.y + SHADOW)
    } else {
        PILL
    };
    let size = Vec2::new(
        wanted.x.min(display.width()),
        wanted.y.min(display.height()),
    );
    Rect::from_min_size(
        Pos2::new(display.center().x - size.x / 2.0, display.top()),
        size,
    )
}

/// The panel's full-size rectangle inside the open `window`: the window
/// without the shadow's room. A pill-sized window is all card.
pub fn card_rect(window: Rect) -> Rect {
    if window.width() <= PILL.x + SHADOW * 2.0 || window.height() <= PILL.y + SHADOW {
        return window;
    }
    Rect::from_min_max(
        Pos2::new(window.left() + SHADOW, window.top()),
        Pos2::new(window.right() - SHADOW, window.bottom() - SHADOW),
    )
}

/// The pill's rectangle inside `window`: centred across its top.
pub fn pill_rect(window: Rect) -> Rect {
    let size = Vec2::new(PILL.x.min(window.width()), PILL.y.min(window.height()));
    Rect::from_min_size(
        Pos2::new(window.center().x - size.x / 2.0, window.top()),
        size,
    )
}

/// The panel's rectangle inside `window` when it is `progress` of the way
/// open (0 is the pill, 1 is the whole card). It grows down and outward from
/// the pill.
pub fn panel_rect(window: Rect, progress: f32) -> Rect {
    let t = progress.clamp(0.0, 1.0);
    let pill = pill_rect(window);
    let card = card_rect(window);
    let size = pill.size() + (card.size() - pill.size()) * t;
    Rect::from_min_size(
        Pos2::new(window.center().x - size.x / 2.0, window.top()),
        size,
    )
}

/// What shows inside `window`: the pill at rest (`peek` 0), which is
/// `rest` in size (the sliver, or the strip with the readings); the pill
/// under the pointer (`peek` 1); and from whichever of those it is, the
/// panel as `progress` goes to 1. Always centred across the top.
pub fn shown_rect(window: Rect, rest: Vec2, peek: f32, progress: f32) -> Rect {
    let pill = pill_rect(window).size();
    let sliver = Vec2::new(rest.x.min(pill.x), rest.y.min(pill.y));
    let base = sliver + (pill - sliver) * peek.clamp(0.0, 1.0);
    let size = base + (card_rect(window).size() - base) * progress.clamp(0.0, 1.0);
    Rect::from_min_size(
        Pos2::new(window.center().x - size.x / 2.0, window.top()),
        size,
    )
}

/// The rectangle to cut the window to, in pixels from the window's own
/// corner, as `(left, top, right, bottom)`: the plain bounding rectangle of
/// what is shown.
///
/// The panel draws its own rounded corners, and the window is see-through
/// outside them, so the cut is not what gives the panel its shape. It is
/// there so that a click beside the pill reaches whatever is underneath.
pub fn window_shape(panel: Rect, window: Rect, scale: f32) -> (i32, i32, i32, i32) {
    let px = |points: f32| (points * scale).round() as i32;
    (
        px(panel.left() - window.left()),
        px(panel.top() - window.top()),
        // Region edges are exclusive, so the far edges go one pixel further.
        px(panel.right() - window.left()) + 1,
        px(panel.bottom() - window.top()) + 1,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display() -> Rect {
        Rect::from_min_size(Pos2::ZERO, Vec2::new(2560.0, 1440.0))
    }

    #[test]
    fn closed_window_is_the_pill_at_the_top_centre() {
        let rect = window_rect(display(), false);
        assert_eq!(rect.min, Pos2::new(1162.0, 0.0));
        assert_eq!(rect.max, Pos2::new(1398.0, 36.0));
    }

    #[test]
    fn open_window_is_the_panel_plus_any_room_around_it() {
        let rect = window_rect(display(), true);
        assert_eq!(rect.min, Pos2::new(850.0 - SHADOW, 0.0));
        assert_eq!(rect.max, Pos2::new(1710.0 + SHADOW, 600.0 + SHADOW));
        // The card inside it is the panel itself, flush with the top.
        let card = card_rect(rect);
        assert_eq!(card.min, Pos2::new(850.0, 0.0));
        assert_eq!(card.max, Pos2::new(1710.0, 600.0));
        assert_eq!(card.size(), PANEL);
    }

    #[test]
    fn the_window_shape_is_the_whole_pill_from_the_top_edge() {
        // The closed pill at 150% scale: 236 by 36 points is 354 by 54 pixels.
        let pill = window_rect(display(), false);
        let (left, top, right, bottom) = window_shape(pill, pill, 1.5);
        assert_eq!((left, right, bottom), (0, 355, 55));
        // It starts on the window's top row, so the pointer at the very top
        // of the screen is on the pill.
        assert_eq!(top, 0);
    }

    #[test]
    fn the_window_shape_follows_a_panel_that_is_still_growing() {
        let window = window_rect(display(), true);
        let half = panel_rect(window, 0.5);
        let (left, top, right, bottom) = window_shape(half, window, 1.0);
        // Half open: 548 wide, centred in an 860 window, 318 tall.
        assert_eq!((left, top), (156, 0));
        assert_eq!((right, bottom), (705, 319));
    }

    #[test]
    fn beside_the_sliver_the_window_is_cut_away() {
        // At rest only the sliver is shown, so clicks beside it must not
        // land on the window.
        let pill = window_rect(display(), false);
        let sliver = shown_rect(pill, SLIVER, 0.0, 0.0);
        let (left, top, right, bottom) = window_shape(sliver, pill, 1.0);
        assert_eq!((left, top), (82, 0));
        assert_eq!((right, bottom), (155, 6));
    }

    #[test]
    fn a_closed_window_is_all_card() {
        let closed = window_rect(display(), false);
        assert_eq!(card_rect(closed), closed);
    }

    #[test]
    fn a_display_that_does_not_start_at_zero_keeps_its_offset() {
        let second = Rect::from_min_size(Pos2::new(2560.0, 180.0), Vec2::new(1920.0, 1080.0));
        let rect = window_rect(second, false);
        assert_eq!(rect.min, Pos2::new(2560.0 + 960.0 - 118.0, 180.0));
        assert_eq!(rect.size(), PILL);
    }

    #[test]
    fn a_small_display_gets_a_panel_that_fits() {
        let small = Rect::from_min_size(Pos2::ZERO, Vec2::new(640.0, 480.0));
        let rect = window_rect(small, true);
        assert_eq!(rect.min, Pos2::new(0.0, 0.0));
        assert_eq!(rect.size(), Vec2::new(640.0, 480.0));
    }

    #[test]
    fn pill_sits_at_the_top_centre_of_the_window() {
        let window = window_rect(display(), true);
        let pill = pill_rect(window);
        assert_eq!(pill.min, Pos2::new(1162.0, 0.0));
        assert_eq!(pill.size(), PILL);
        // In the closed window the pill is the whole window.
        let closed = window_rect(display(), false);
        assert_eq!(pill_rect(closed), closed);
    }

    #[test]
    fn the_pill_rests_as_a_sliver_and_grows_under_the_pointer() {
        let closed = window_rect(display(), false);
        let rest = shown_rect(closed, SLIVER, 0.0, 0.0);
        assert_eq!(rest.size(), SLIVER);
        assert_eq!(rest.center().x, closed.center().x);
        assert_eq!(rest.top(), closed.top());
        assert_eq!(shown_rect(closed, SLIVER, 1.0, 0.0), closed);
        // With readings to show, it rests as a strip that holds them.
        assert_eq!(shown_rect(closed, READOUT, 0.0, 0.0).size(), READOUT);
        // Opened without the pointer on it, the panel grows from the sliver.
        let open = window_rect(display(), true);
        assert_eq!(shown_rect(open, SLIVER, 0.0, 0.0).size(), SLIVER);
        assert_eq!(shown_rect(open, SLIVER, 0.0, 1.0), card_rect(open));
        assert_eq!(shown_rect(open, SLIVER, 1.0, 0.5), panel_rect(open, 0.5));
    }

    #[test]
    fn panel_grows_from_the_pill_to_the_whole_window() {
        let window = window_rect(display(), true);
        assert_eq!(panel_rect(window, 0.0), pill_rect(window));
        assert_eq!(panel_rect(window, 1.0), card_rect(window));
        let half = panel_rect(window, 0.5);
        assert_eq!(half.size(), Vec2::new(548.0, 318.0));
        assert_eq!(half.center().x, window.center().x);
        assert_eq!(half.top(), window.top());
        // Out-of-range progress is clamped.
        assert_eq!(panel_rect(window, 3.0), card_rect(window));
    }
}
