//! A scrolling grid of tiles, used by the Library and Apps screens.

use eframe::egui::{Pos2, Rect, Vec2};

use crate::pad::Nav;

/// The index reached from `index` by one step in a grid of `len` tiles laid
/// out `cols` across. Steps that would leave the grid stay put, except that
/// stepping down onto a shorter last row lands on its last tile.
pub fn step(index: usize, len: usize, cols: usize, nav: Nav) -> usize {
    if len == 0 || cols == 0 {
        return 0;
    }
    let index = index.min(len - 1);
    let column = index % cols;
    match nav {
        Nav::Left if column > 0 => index - 1,
        Nav::Right if column + 1 < cols && index + 1 < len => index + 1,
        Nav::Up if index >= cols => index - cols,
        Nav::Down if index + cols < len => index + cols,
        // A shorter last row: go to its end rather than refusing to move.
        Nav::Down if index / cols < (len - 1) / cols => len - 1,
        _ => index,
    }
}

/// Where the tiles of a grid go.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Grid {
    /// The area the grid scrolls inside.
    pub view: Rect,
    /// The size of one tile, including any label under it.
    pub tile: Vec2,
    pub gap: Vec2,
    pub cols: usize,
}

impl Grid {
    /// Lays out as many columns of `tile` as fit across `view`.
    pub fn fit(view: Rect, tile: Vec2, gap: Vec2) -> Self {
        let cols = ((view.width() + gap.x) / (tile.x + gap.x)).floor().max(1.0) as usize;
        Self {
            view,
            tile,
            gap,
            cols,
        }
    }

    /// Where tile `index` sits when the grid is scrolled down by `scroll`.
    pub fn rect(&self, index: usize, scroll: f32) -> Rect {
        let column = (index % self.cols) as f32;
        let row = (index / self.cols) as f32;
        Rect::from_min_size(
            Pos2::new(
                self.view.left() + column * (self.tile.x + self.gap.x),
                self.view.top() + row * (self.tile.y + self.gap.y) - scroll,
            ),
            self.tile,
        )
    }

    /// The tiles, out of `len`, in the rows that show when the grid is
    /// scrolled down by `scroll`, with `margin` more above and below.
    pub fn showing(&self, len: usize, scroll: f32, margin: f32) -> std::ops::Range<usize> {
        let row = self.tile.y + self.gap.y;
        // The rows whose foot is below the top edge, and whose head is above
        // the bottom one.
        let first = ((scroll - margin - self.tile.y) / row).ceil().max(0.0) as usize;
        let last = ((scroll + self.view.height() + margin) / row).floor();
        if last < 0.0 {
            return 0..0;
        }
        let end = ((last as usize + 1) * self.cols).min(len);
        (first * self.cols).min(end)..end
    }

    /// The scroll that keeps tile `index` fully in view, moving as little as
    /// possible from `current`. `margin` is extra room kept above and below.
    pub fn scroll_to_show(&self, index: usize, current: f32, margin: f32) -> f32 {
        let row = (index / self.cols) as f32;
        let top = row * (self.tile.y + self.gap.y);
        let bottom = top + self.tile.y;
        let mut scroll = current;
        if top - margin < scroll {
            scroll = top - margin;
        }
        if bottom + margin > scroll + self.view.height() {
            scroll = bottom + margin - self.view.height();
        }
        scroll.max(0.0)
    }

    /// The furthest a grid of `len` tiles can be scrolled: the last row sits
    /// at the bottom of the view with `margin` under it. Zero if it all fits.
    pub fn max_scroll(&self, len: usize, margin: f32) -> f32 {
        let rows = len.div_ceil(self.cols.max(1)) as f32;
        let height = rows * self.tile.y + (rows - 1.0).max(0.0) * self.gap.y;
        (height + margin - self.view.height()).max(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn showing_gives_exactly_the_tiles_that_touch_the_view() {
        let view = Rect::from_min_size(Pos2::new(10.0, 20.0), Vec2::new(300.0, 250.0));
        let grid = Grid::fit(view, Vec2::new(90.0, 60.0), Vec2::new(10.0, 12.0));
        for len in [0, 1, 7, 200] {
            for step in 0..400 {
                let scroll = step as f32 * 3.7;
                let touching: Vec<usize> = (0..len)
                    .filter(|&index| {
                        let cell = grid.rect(index, scroll);
                        cell.bottom() >= view.top() - 8.0 && cell.top() <= view.bottom() + 8.0
                    })
                    .collect();
                let showing: Vec<usize> = grid.showing(len, scroll, 8.0).collect();
                assert_eq!(showing, touching, "{len} tiles scrolled by {scroll}");
            }
        }
    }

    #[test]
    fn step_moves_within_a_full_grid() {
        // 3 columns, 6 tiles:  0 1 2 / 3 4 5
        assert_eq!(step(0, 6, 3, Nav::Right), 1);
        assert_eq!(step(1, 6, 3, Nav::Left), 0);
        assert_eq!(step(1, 6, 3, Nav::Down), 4);
        assert_eq!(step(4, 6, 3, Nav::Up), 1);
    }

    #[test]
    fn step_stops_at_the_edges() {
        assert_eq!(step(0, 6, 3, Nav::Left), 0);
        assert_eq!(step(2, 6, 3, Nav::Right), 2);
        assert_eq!(step(3, 6, 3, Nav::Left), 3);
        assert_eq!(step(1, 6, 3, Nav::Up), 1);
        assert_eq!(step(4, 6, 3, Nav::Down), 4);
        assert_eq!(step(5, 6, 3, Nav::Right), 5);
    }

    #[test]
    fn step_down_onto_a_short_last_row_lands_on_its_last_tile() {
        // 3 columns, 5 tiles:  0 1 2 / 3 4
        assert_eq!(step(2, 5, 3, Nav::Down), 4);
        assert_eq!(step(1, 5, 3, Nav::Down), 4);
        assert_eq!(step(0, 5, 3, Nav::Down), 3);
        assert_eq!(step(4, 5, 3, Nav::Right), 4);
    }

    #[test]
    fn step_ignores_other_actions_and_survives_empty_or_stale_input() {
        assert_eq!(step(2, 6, 3, Nav::Accept), 2);
        assert_eq!(step(0, 0, 3, Nav::Right), 0);
        assert_eq!(step(0, 5, 0, Nav::Right), 0);
        // An index left over from a longer list is pulled back to the last
        // tile (index 3, alone on the second row) before the step is taken.
        assert_eq!(step(9, 4, 3, Nav::Left), 3);
        assert_eq!(step(9, 4, 3, Nav::Up), 0);
    }

    fn grid() -> Grid {
        Grid::fit(
            Rect::from_min_size(Pos2::new(100.0, 200.0), Vec2::new(1000.0, 500.0)),
            Vec2::new(200.0, 300.0),
            Vec2::new(20.0, 30.0),
        )
    }

    #[test]
    fn fit_counts_whole_columns() {
        // 4 tiles need 4*200 + 3*20 = 860; a fifth would need 1080.
        assert_eq!(grid().cols, 4);
    }

    #[test]
    fn rect_places_tiles_in_rows_and_follows_the_scroll() {
        let g = grid();
        assert_eq!(g.rect(0, 0.0).min, Pos2::new(100.0, 200.0));
        assert_eq!(g.rect(1, 0.0).min, Pos2::new(320.0, 200.0));
        assert_eq!(g.rect(4, 0.0).min, Pos2::new(100.0, 530.0));
        assert_eq!(g.rect(4, 130.0).min, Pos2::new(100.0, 400.0));
    }

    #[test]
    fn max_scroll_stops_with_the_last_row_at_the_bottom() {
        let g = grid();
        // Nine tiles in four columns: three rows of 300 with two gaps of 30
        // is 960 tall, in a view 500 tall.
        assert_eq!(g.max_scroll(9, 0.0), 460.0);
        assert_eq!(g.max_scroll(9, 6.0), 466.0);
        // A grid that fits does not scroll at all.
        assert_eq!(g.max_scroll(1, 0.0), 0.0);
        assert_eq!(g.max_scroll(0, 0.0), 0.0);
    }

    #[test]
    fn scroll_moves_only_as_far_as_needed() {
        let g = grid();
        // Row 0 is visible at the top: no scrolling.
        assert_eq!(g.scroll_to_show(0, 0.0, 0.0), 0.0);
        // Row 1 spans 330..630 and the view is 500 tall: scroll by 130.
        assert_eq!(g.scroll_to_show(4, 0.0, 0.0), 130.0);
        // Already scrolled far enough: stay.
        assert_eq!(g.scroll_to_show(4, 200.0, 0.0), 200.0);
        // Going back up to row 0 returns to the top.
        assert_eq!(g.scroll_to_show(1, 200.0, 0.0), 0.0);
    }
}
