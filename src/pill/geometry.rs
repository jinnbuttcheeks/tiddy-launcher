//! Where the pill's window goes.
//!
//! The window holds the capsule: the pill when closed and the panel when
//! open, both hanging from the top centre of the display. In a look whose
//! capsule floats, the window also holds a gap above the capsule and a margin
//! at its sides and below for its shadow; in the other looks both are zero
//! and the capsule fills the window.
//!
//! The window is cut to a rectangle around what is shown, so a click beside
//! the pill reaches whatever is underneath.

use eframe::egui::{Pos2, Rect, Vec2};

use crate::ui::theme::Form;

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

/// The window's size, closed or open, in points: the capsule with the gap
/// above it and the margin at its sides and below.
pub fn window_size(open: bool, form: Form) -> Vec2 {
    let capsule = if open { PANEL } else { PILL };
    capsule + Vec2::new(form.margin * 2.0, form.gap + form.margin)
}

/// The window's rectangle on `display`, closed or open: centred across the
/// top and touching the top edge, its size from [`window_size`]. A display
/// narrower or shorter than that gets a window that fits it.
pub fn window_rect(display: Rect, open: bool, form: Form) -> Rect {
    let wanted = window_size(open, form);
    let size = Vec2::new(
        wanted.x.min(display.width()),
        wanted.y.min(display.height()),
    );
    Rect::from_min_size(
        Pos2::new(display.center().x - size.x / 2.0, display.top()),
        size,
    )
}

/// The capsule's full-size rectangle inside `window`: the window without
/// the gap above and the margin at the sides and below. In a closed window
/// that is the pill, in an open one the whole panel.
pub fn card_rect(window: Rect, form: Form) -> Rect {
    Rect::from_min_max(
        Pos2::new(window.left() + form.margin, window.top() + form.gap),
        Pos2::new(window.right() - form.margin, window.bottom() - form.margin),
    )
}

/// The pill's rectangle inside `window`: centred across it, `amount` of the
/// gap below its top (0 is on the top edge, 1 the full gap).
pub fn pill_rect(window: Rect, form: Form, amount: f32) -> Rect {
    let room = card_rect(window, form);
    let size = Vec2::new(PILL.x.min(room.width()), PILL.y.min(room.height()));
    Rect::from_min_size(
        Pos2::new(
            window.center().x - size.x / 2.0,
            window.top() + form.gap * amount.clamp(0.0, 1.0),
        ),
        size,
    )
}

/// The panel's rectangle inside `window` when it is `progress` of the way
/// open (0 is the pill, 1 is the whole card). It grows down and outward from
/// the pill, which has already left the top edge.
pub fn panel_rect(window: Rect, form: Form, progress: f32) -> Rect {
    let t = progress.clamp(0.0, 1.0);
    let pill = pill_rect(window, form, 1.0);
    let card = card_rect(window, form);
    let size = pill.size() + (card.size() - pill.size()) * t;
    Rect::from_min_size(
        Pos2::new(window.center().x - size.x / 2.0, window.top() + form.gap),
        size,
    )
}

/// How far the capsule has come out of its resting sliver, 0 to 1: the
/// larger of how far it has grown into the pill (`peek`) and how far the
/// panel is open (`progress`). The gap, the margin's share of the window's
/// region and the shadow all follow it.
pub fn amount(peek: f32, progress: f32) -> f32 {
    peek.max(progress).clamp(0.0, 1.0)
}

/// What shows inside `window`: the pill at rest (`peek` 0), which is
/// `rest` in size (the sliver, or the strip with the readings) and flush
/// with the top edge; the pill under the pointer (`peek` 1); and from
/// whichever of those it is, the panel as `progress` goes to 1. Always
/// centred across the window, and as it grows it moves down by the gap.
pub fn shown_rect(window: Rect, form: Form, rest: Vec2, peek: f32, progress: f32) -> Rect {
    let pill = pill_rect(window, form, 1.0).size();
    let sliver = Vec2::new(rest.x.min(pill.x), rest.y.min(pill.y));
    let base = sliver + (pill - sliver) * peek.clamp(0.0, 1.0);
    let size = base + (card_rect(window, form).size() - base) * progress.clamp(0.0, 1.0);
    Rect::from_min_size(
        Pos2::new(
            window.center().x - size.x / 2.0,
            window.top() + form.gap * amount(peek, progress),
        ),
        size,
    )
}

/// `rect` in pixels from the corner of `window`, as
/// `(left, top, right, bottom)`.
pub fn to_pixels(rect: Rect, window: Rect, scale: f32) -> (i32, i32, i32, i32) {
    let px = |points: f32| (points * scale).round() as i32;
    (
        px(rect.left() - window.left()),
        px(rect.top() - window.top()),
        px(rect.right() - window.left()),
        px(rect.bottom() - window.top()),
    )
}

/// The rectangle to cut the window to, in pixels from the window's own
/// corner, as `(left, top, right, bottom)`. It decides where the pointer
/// counts as on Tiddy.
///
/// It is what is `shown`, grown at the sides and below by the margin times
/// `amount`, and reaching up to the window's top row, which is the top edge
/// of the screen. At rest that is exactly the sliver. When the capsule
/// floats, the strip between the screen's edge and the capsule is inside
/// the region on purpose: the pointer travelling from the top edge to the
/// capsule must never leave the window, or the panel would close under it.
///
/// The capsule draws its own rounded corners, and the window is see-through
/// outside them, so the cut is not what gives it its shape. It is there so
/// that a click beside the pill reaches whatever is underneath.
pub fn window_shape(
    shown: Rect,
    window: Rect,
    form: Form,
    amount: f32,
    scale: f32,
) -> (i32, i32, i32, i32) {
    let grow = form.margin * amount.clamp(0.0, 1.0);
    let region = Rect::from_min_max(
        Pos2::new(shown.left() - grow, window.top()),
        Pos2::new(shown.right() + grow, shown.bottom() + grow),
    )
    .intersect(window);
    let (left, top, right, bottom) = to_pixels(region, window, scale);
    // Region edges are exclusive, so the far edges go one pixel further.
    (left, top, right + 1, bottom + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FLAT: Form = Form::ATTACHED;
    const GLASS: Form = Form::FLOATING;

    fn display() -> Rect {
        Rect::from_min_size(Pos2::ZERO, Vec2::new(2560.0, 1440.0))
    }

    #[test]
    fn closed_window_is_the_pill_at_the_top_centre() {
        let rect = window_rect(display(), false, FLAT);
        assert_eq!(rect.min, Pos2::new(1162.0, 0.0));
        assert_eq!(rect.max, Pos2::new(1398.0, 36.0));
    }

    #[test]
    fn open_window_is_the_panel_itself_when_the_look_does_not_float() {
        let rect = window_rect(display(), true, FLAT);
        assert_eq!(rect.min, Pos2::new(850.0, 0.0));
        assert_eq!(rect.max, Pos2::new(1710.0, 600.0));
        // The card inside it is the panel itself, flush with the top.
        let card = card_rect(rect, FLAT);
        assert_eq!(card, rect);
        assert_eq!(card.size(), PANEL);
    }

    #[test]
    fn a_floating_window_holds_the_gap_and_the_margin() {
        // Closed: 236 + 2 * 24 wide, 36 + 8 + 24 tall.
        assert_eq!(window_size(false, GLASS), Vec2::new(284.0, 68.0));
        assert_eq!(window_size(true, GLASS), Vec2::new(908.0, 632.0));
        let closed = window_rect(display(), false, GLASS);
        assert_eq!(closed.min, Pos2::new(1138.0, 0.0));
        assert_eq!(card_rect(closed, GLASS), Rect::from_min_size(Pos2::new(1162.0, 8.0), PILL));
        // Open: the panel sits 8 below the top, 24 in from each side, with
        // 24 left below it.
        let open = window_rect(display(), true, GLASS);
        assert_eq!(open.min, Pos2::new(826.0, 0.0));
        let card = card_rect(open, GLASS);
        assert_eq!(card.min, Pos2::new(850.0, 8.0));
        assert_eq!(card.size(), PANEL);
        assert_eq!(open.bottom() - card.bottom(), 24.0);
    }

    #[test]
    fn a_floating_capsule_leaves_the_top_edge_as_it_grows() {
        let open = window_rect(display(), true, GLASS);
        // At rest the sliver is on the top edge.
        let rest = shown_rect(open, GLASS, SLIVER, 0.0, 0.0);
        assert_eq!(rest.top(), 0.0);
        assert_eq!(rest.size(), SLIVER);
        // Half grown, half the gap; fully grown, all of it.
        assert_eq!(shown_rect(open, GLASS, SLIVER, 0.5, 0.0).top(), 4.0);
        assert_eq!(shown_rect(open, GLASS, SLIVER, 1.0, 0.0), pill_rect(open, GLASS, 1.0));
        assert_eq!(shown_rect(open, GLASS, SLIVER, 1.0, 1.0), card_rect(open, GLASS));
        // Opened without the pointer on it, the gap follows the opening.
        assert_eq!(shown_rect(open, GLASS, SLIVER, 0.0, 0.5).top(), 4.0);
        assert_eq!(shown_rect(open, GLASS, SLIVER, 1.0, 0.5), panel_rect(open, GLASS, 0.5));
    }

    #[test]
    fn at_rest_the_floating_region_is_exactly_the_sliver() {
        let closed = window_rect(display(), false, GLASS);
        let rest = shown_rect(closed, GLASS, SLIVER, 0.0, 0.0);
        let region = window_shape(rest, closed, GLASS, 0.0, 1.5);
        let (left, top, right, bottom) = to_pixels(rest, closed, 1.5);
        assert_eq!(region, (left, top, right + 1, bottom + 1));
        // 284 wide window, 72 wide sliver: 106 points in, on the top row.
        assert_eq!(region, (159, 0, 267 + 1, 8 + 1));
    }

    #[test]
    fn the_shown_region_reaches_the_top_edge_and_holds_the_scaled_margin() {
        let closed = window_rect(display(), false, GLASS);
        let pill = shown_rect(closed, GLASS, SLIVER, 1.0, 0.0);
        assert_eq!(pill.top(), 8.0);
        // Fully grown: the whole window, the gap above the pill included.
        assert_eq!(window_shape(pill, closed, GLASS, 1.0, 1.0), (0, 0, 285, 69));
        // Half grown: half the margin round a half-grown pill, still from
        // the top row.
        let half = shown_rect(closed, GLASS, SLIVER, 0.5, 0.0);
        let (left, top, right, bottom) = window_shape(half, closed, GLASS, 0.5, 1.0);
        let grown = Rect::from_min_max(
            Pos2::new(half.left() - 12.0, closed.top()),
            Pos2::new(half.right() + 12.0, half.bottom() + 12.0),
        );
        let expected = to_pixels(grown, closed, 1.0);
        assert_eq!(top, 0);
        assert_eq!((left, right, bottom), (expected.0, expected.2 + 1, expected.3 + 1));
        assert_eq!(half.top(), 4.0);
        // The open panel's region is its whole window.
        let open = window_rect(display(), true, GLASS);
        let card = shown_rect(open, GLASS, SLIVER, 1.0, 1.0);
        assert_eq!(window_shape(card, open, GLASS, 1.0, 1.0), (0, 0, 909, 633));
    }

    #[test]
    fn the_window_shape_is_the_whole_pill_from_the_top_edge() {
        // The closed pill at 150% scale: 236 by 36 points is 354 by 54 pixels.
        let pill = window_rect(display(), false, FLAT);
        let (left, top, right, bottom) = window_shape(pill, pill, FLAT, 1.0, 1.5);
        assert_eq!((left, right, bottom), (0, 355, 55));
        // It starts on the window's top row, so the pointer at the very top
        // of the screen is on the pill.
        assert_eq!(top, 0);
    }

    #[test]
    fn the_window_shape_follows_a_panel_that_is_still_growing() {
        let window = window_rect(display(), true, FLAT);
        let half = panel_rect(window, FLAT, 0.5);
        let (left, top, right, bottom) = window_shape(half, window, FLAT, 1.0, 1.0);
        // Half open: 548 wide, centred in an 860 window, 318 tall.
        assert_eq!((left, top), (156, 0));
        assert_eq!((right, bottom), (705, 319));
    }

    #[test]
    fn beside_the_sliver_the_window_is_cut_away() {
        // At rest only the sliver is shown, so clicks beside it must not
        // land on the window.
        let pill = window_rect(display(), false, FLAT);
        let sliver = shown_rect(pill, FLAT, SLIVER, 0.0, 0.0);
        let (left, top, right, bottom) = window_shape(sliver, pill, FLAT, 0.0, 1.0);
        assert_eq!((left, top), (82, 0));
        assert_eq!((right, bottom), (155, 6));
    }

    #[test]
    fn a_closed_window_is_all_card() {
        let closed = window_rect(display(), false, FLAT);
        assert_eq!(card_rect(closed, FLAT), closed);
    }

    #[test]
    fn a_display_that_does_not_start_at_zero_keeps_its_offset() {
        let second = Rect::from_min_size(Pos2::new(2560.0, 180.0), Vec2::new(1920.0, 1080.0));
        let rect = window_rect(second, false, FLAT);
        assert_eq!(rect.min, Pos2::new(2560.0 + 960.0 - 118.0, 180.0));
        assert_eq!(rect.size(), PILL);
    }

    #[test]
    fn a_small_display_gets_a_panel_that_fits() {
        let small = Rect::from_min_size(Pos2::ZERO, Vec2::new(640.0, 480.0));
        let rect = window_rect(small, true, FLAT);
        assert_eq!(rect.min, Pos2::new(0.0, 0.0));
        assert_eq!(rect.size(), Vec2::new(640.0, 480.0));
    }

    #[test]
    fn pill_sits_at_the_top_centre_of_the_window() {
        let window = window_rect(display(), true, FLAT);
        let pill = pill_rect(window, FLAT, 1.0);
        assert_eq!(pill.min, Pos2::new(1162.0, 0.0));
        assert_eq!(pill.size(), PILL);
        // In the closed window the pill is the whole window.
        let closed = window_rect(display(), false, FLAT);
        assert_eq!(pill_rect(closed, FLAT, 1.0), closed);
    }

    #[test]
    fn the_pill_rests_as_a_sliver_and_grows_under_the_pointer() {
        let closed = window_rect(display(), false, FLAT);
        let rest = shown_rect(closed, FLAT, SLIVER, 0.0, 0.0);
        assert_eq!(rest.size(), SLIVER);
        assert_eq!(rest.center().x, closed.center().x);
        assert_eq!(rest.top(), closed.top());
        assert_eq!(shown_rect(closed, FLAT, SLIVER, 1.0, 0.0), closed);
        // With readings to show, it rests as a strip that holds them.
        assert_eq!(shown_rect(closed, FLAT, READOUT, 0.0, 0.0).size(), READOUT);
        // Opened without the pointer on it, the panel grows from the sliver.
        let open = window_rect(display(), true, FLAT);
        assert_eq!(shown_rect(open, FLAT, SLIVER, 0.0, 0.0).size(), SLIVER);
        assert_eq!(shown_rect(open, FLAT, SLIVER, 0.0, 1.0), card_rect(open, FLAT));
        assert_eq!(shown_rect(open, FLAT, SLIVER, 1.0, 0.5), panel_rect(open, FLAT, 0.5));
    }

    #[test]
    fn panel_grows_from_the_pill_to_the_whole_window() {
        let window = window_rect(display(), true, FLAT);
        assert_eq!(panel_rect(window, FLAT, 0.0), pill_rect(window, FLAT, 1.0));
        assert_eq!(panel_rect(window, FLAT, 1.0), card_rect(window, FLAT));
        let half = panel_rect(window, FLAT, 0.5);
        assert_eq!(half.size(), Vec2::new(548.0, 318.0));
        assert_eq!(half.center().x, window.center().x);
        assert_eq!(half.top(), window.top());
        // Out-of-range progress is clamped.
        assert_eq!(panel_rect(window, FLAT, 3.0), card_rect(window, FLAT));
    }
}
