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
/// Size of the pill while it says that a game hangs, in points.
pub const NOTICE: Vec2 = Vec2::new(600.0, 72.0);
/// Size of the open panel, in points.
pub const PANEL: Vec2 = Vec2::new(860.0, 600.0);

/// The panel's size on the Peek tab, in points, for each of the owner's
/// three choices. The smallest suits a 1920 by 1080 display at 100 %, the
/// largest nearly fills one; on a 4K display at 150 % (2560 by 1440 points)
/// all three leave room around them.
pub const PEEK_PANELS: [Vec2; 3] = [
    Vec2::new(1180.0, 740.0),
    Vec2::new(1440.0, 880.0),
    Vec2::new(1800.0, 1040.0),
];

/// Height of the strip of references between the header and the page on
/// the Peek tab, in points.
pub const PEEK_STRIP: f32 = 44.0;

/// The window's size, closed or open, in points: the capsule with the gap
/// above it and the margin at its sides and below.
pub fn window_size(open: bool, form: Form) -> Vec2 {
    if open {
        open_window_size(PANEL, form)
    } else {
        PILL + room(form)
    }
}

/// The open window's size for a panel of `panel` points.
pub fn open_window_size(panel: Vec2, form: Form) -> Vec2 {
    panel + room(form)
}

/// Where the notice is in a closed window made for it: all of the capsule.
pub fn notice_rect(window: Rect, form: Form) -> Rect {
    capsule_rect(window, form, SLIVER, NOTICE, 1.0, 0.0)
}

/// The gap above the capsule and the margin at its sides and below.
fn room(form: Form) -> Vec2 {
    Vec2::new(form.margin * 2.0, form.gap + form.margin)
}

/// The window's rectangle on `display`, closed or open: centred across the
/// top and touching the top edge, its size from [`window_size`]. A display
/// narrower or shorter than that gets a window that fits it.
pub fn window_rect(display: Rect, open: bool, form: Form) -> Rect {
    sized_window_rect(display, window_size(open, form))
}

/// A window of `wanted` points hung from the top centre of `display`, cut
/// down to the display if it is larger.
pub fn sized_window_rect(display: Rect, wanted: Vec2) -> Rect {
    let size = Vec2::new(
        wanted.x.min(display.width()),
        wanted.y.min(display.height()),
    );
    Rect::from_min_size(
        Pos2::new(display.center().x - size.x / 2.0, display.top()),
        size,
    )
}

/// Whether `point` is in `area` (left, top, right, bottom), in pixels.
pub fn holds(area: (i32, i32, i32, i32), point: (i32, i32)) -> bool {
    (area.0..area.2).contains(&point.0) && (area.1..area.3).contains(&point.1)
}

/// The panel's size on the Peek tab for choice `choice` (0 to 2) on a
/// display of `display` points: the chosen size, made smaller where the
/// display cannot hold it with the look's room around it. It is never made
/// smaller than the ordinary panel unless the display is smaller still.
pub fn peek_panel(choice: usize, display: Vec2, form: Form) -> Vec2 {
    let wanted = PEEK_PANELS[choice.min(PEEK_PANELS.len() - 1)];
    let most = (display - room(form)).max(Vec2::ZERO);
    let floor = PANEL.min(most);
    wanted.min(most).max(floor)
}

/// How far in from a rounded corner of `radius` the page's corner must
/// stay to be inside the curve, with a point to spare.
pub fn corner_inset(radius: f32) -> f32 {
    (radius * (1.0 - std::f32::consts::FRAC_1_SQRT_2)).ceil() + 1.0
}

/// Where the reference's page goes inside the open `card` on the Peek tab:
/// right of the rail, below the header and the strip of references, and
/// kept clear of the panel's rounded corners on the right and below.
pub fn peek_page(card: Rect, radius: f32) -> Rect {
    use crate::ui::theme::size;
    let inset = corner_inset(radius);
    Rect::from_min_max(
        Pos2::new(card.left() + size::RAIL, card.top() + size::HEADER + PEEK_STRIP),
        Pos2::new(card.right() - inset, card.bottom() - inset),
    )
}

/// Where Spotifast's window goes inside the open `card`: as [`peek_page`],
/// but from the header down.
pub fn music_page(card: Rect, radius: f32) -> Rect {
    let mut page = peek_page(card, radius);
    page.min.y -= PEEK_STRIP;
    page
}

/// True when `point` is inside a rectangle with corners rounded by
/// `radius` (all four), edges included.
pub fn inside_rounded(rect: Rect, radius: f32, point: Pos2) -> bool {
    if !rect.contains(point) {
        return false;
    }
    let r = radius.min(rect.width() / 2.0).min(rect.height() / 2.0);
    let cx = point.x.clamp(rect.left() + r, rect.right() - r);
    let cy = point.y.clamp(rect.top() + r, rect.bottom() - r);
    let (dx, dy) = (point.x - cx, point.y - cy);
    dx * dx + dy * dy <= r * r + 1e-3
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
#[cfg(test)]
pub fn shown_rect(window: Rect, form: Form, rest: Vec2, peek: f32, progress: f32) -> Rect {
    capsule_rect(window, form, rest, PILL, peek, progress)
}

/// As [`shown_rect`], for a pill that is `pill` in size once it has grown.
pub fn capsule_rect(
    window: Rect,
    form: Form,
    rest: Vec2,
    pill: Vec2,
    peek: f32,
    progress: f32,
) -> Rect {
    let pill = pill.min(card_rect(window, form).size());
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

    /// The cut for the sliver at rest in the closed window, in pixels.
    fn resting_cut(form: Form, scale: f32) -> (i32, i32, i32, i32) {
        let closed = window_rect(display(), false, form);
        let rest = shown_rect(closed, form, SLIVER, 0.0, 0.0);
        window_shape(rest, closed, form, 0.0, scale)
    }

    #[test]
    fn the_resting_cut_does_not_depend_on_the_panel_it_closed_from() {
        // Whatever size the panel was open at, the ordinary one or any of
        // Peek's, the closed window and its cut are the same: both come
        // from the closed window alone.
        for form in [FLAT, GLASS] {
            let expected = resting_cut(form, 1.0);
            for panel in std::iter::once(PANEL).chain(PEEK_PANELS) {
                let open = sized_window_rect(display(), open_window_size(panel, form));
                assert_ne!(open, window_rect(display(), false, form));
                let closed = window_rect(display(), false, form);
                let rest = shown_rect(closed, form, SLIVER, 0.0, 0.0);
                assert_eq!(window_shape(rest, closed, form, 0.0, 1.0), expected);
            }
        }
        assert_eq!(resting_cut(FLAT, 1.0), (82, 0, 155, 6));
    }

    #[test]
    fn a_cut_left_from_the_closing_panel_misses_the_resting_sliver() {
        // The contents stop being drawn when the closing panel is 0.45 of
        // the way open. A cut taken then, in the open window, and kept for
        // the closed window lies wholly to the right of the sliver, so the
        // sliver could be neither seen nor reached. The window must be cut
        // again on every frame, contents or not.
        for form in [FLAT, GLASS] {
            let (_, _, sliver_right, _) = resting_cut(form, 1.0);
            for panel in std::iter::once(PANEL).chain(PEEK_PANELS) {
                let open = sized_window_rect(display(), open_window_size(panel, form));
                let closing = shown_rect(open, form, SLIVER, 0.0, 0.45);
                let (stale_left, ..) = window_shape(closing, open, form, 0.45, 1.0);
                assert!(
                    stale_left >= sliver_right,
                    "{panel:?}: {stale_left} < {sliver_right}"
                );
            }
        }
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
    fn the_peek_sizes_fit_the_display_they_are_on() {
        let hd = Vec2::new(1920.0, 1080.0);
        // On a 1920 by 1080 display all three fit as they are, floating
        // look included.
        for (choice, wanted) in PEEK_PANELS.iter().enumerate() {
            assert_eq!(peek_panel(choice, hd, FLAT), *wanted);
            assert_eq!(peek_panel(choice, hd, GLASS), *wanted);
            let window = open_window_size(*wanted, GLASS);
            assert!(window.x <= hd.x && window.y <= hd.y);
        }
        // A 4K display at 150 % is 2560 by 1440 points: all fit.
        assert_eq!(peek_panel(2, Vec2::new(2560.0, 1440.0), GLASS), PEEK_PANELS[2]);
        // A smaller display gets the largest panel it can hold.
        let small = Vec2::new(1366.0, 768.0);
        assert_eq!(peek_panel(2, small, FLAT), small);
        assert_eq!(peek_panel(2, small, GLASS), Vec2::new(1318.0, 736.0));
        // A display just larger than the ordinary panel is filled; one
        // smaller still gets a panel of its own size.
        assert_eq!(peek_panel(0, Vec2::new(900.0, 640.0), FLAT), Vec2::new(900.0, 640.0));
        assert_eq!(peek_panel(0, Vec2::new(700.0, 500.0), FLAT), Vec2::new(700.0, 500.0));
        // An out-of-range choice is the largest.
        assert_eq!(peek_panel(9, hd, FLAT), PEEK_PANELS[2]);
    }

    #[test]
    fn the_page_sits_inside_the_panel_clear_of_its_rounded_corners() {
        use crate::ui::theme::size;
        for form in [FLAT, GLASS] {
            for choice in 0..PEEK_PANELS.len() {
                let card = Rect::from_min_size(Pos2::new(100.0, 8.0), PEEK_PANELS[choice]);
                let radius = form.panel_radius;
                let page = peek_page(card, radius);
                assert_eq!(page.left(), card.left() + size::RAIL);
                assert_eq!(page.top(), card.top() + size::HEADER + PEEK_STRIP);
                // Every corner of the page is inside the rounded panel.
                for corner in [page.left_top(), page.right_top(), page.left_bottom(), page.right_bottom()] {
                    assert!(inside_rounded(card, radius, corner), "{corner:?} in {card:?}");
                }
                // And the page keeps most of the panel.
                assert!(page.width() > card.width() - size::RAIL - 16.0);
            }
        }
        // A square-cornered page corner at the panel's own corner would not
        // be inside the curve: the inset is needed.
        let card = Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 300.0));
        assert!(!inside_rounded(card, 28.0, card.right_bottom()));
        assert!(inside_rounded(card, 28.0, card.right_bottom() - Vec2::splat(corner_inset(28.0))));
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

    #[test]
    fn an_area_holds_the_points_inside_it() {
        let area = (-100, 0, 100, 50);
        assert!(holds(area, (-100, 0)) && holds(area, (99, 49)));
        assert!(!holds(area, (100, 10)) && !holds(area, (0, 50)) && !holds(area, (-101, 10)));
    }
}
