//! What the pointer can land on.

use eframe::egui::{Pos2, Rect};

/// Something on screen that responds to the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// A tab, by position.
    Tab(usize),
    /// A game in the Home tab's row.
    Game(usize),
    /// An app in the Home tab's row.
    App(usize),
    /// An open app in Home's row of them, by position.
    Open(usize),
    /// The close button on one of those.
    OpenClose(usize),
    /// A tile or row on another tab, or a search result, by position.
    Item(usize),
    /// The row of Home's pane that opens the focused game's own page.
    Setup,
    /// A section of Settings, by position.
    Section(usize),
    /// The Library's filter, which a click moves on to the next.
    Filter,
    /// A button of the player's in the top bar.
    Song(crate::music::Press),
    /// The song itself in the top bar, which opens its player.
    SongPlayer,
    /// The Power button at the foot of the rail, which opens or closes the
    /// Power menu.
    Power,
    /// The notice of a newer Tiddy in the top bar, which installs it.
    Update,
    /// A row of the open Power menu, by position.
    PowerItem(usize),
    /// A row of the open menu of a game or an app, by position.
    MenuItem(usize),
    /// An open menu's own ground, between and round its rows. It keeps a
    /// click there from counting as a click outside the menu.
    PowerMenu,
}

/// A clickable area, in window points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hit {
    pub rect: Rect,
    pub target: Target,
}

/// The target under `pos`, if any. Later entries win, matching draw order.
pub fn target_at(hits: &[Hit], pos: Pos2) -> Option<Target> {
    hits.iter()
        .rev()
        .find(|hit| hit.rect.is_positive() && hit.rect.contains(pos))
        .map(|hit| hit.target)
}

/// The Home grid's pinned tiles, in order. The grid is drawn first, one tile
/// per app from the first; a later area that also opens an app, such as the
/// pane's Open button, is not a tile.
pub fn pinned_tiles(hits: &[Hit]) -> impl Iterator<Item = (usize, Rect)> + '_ {
    hits.iter()
        .filter_map(|hit| match hit.target {
            Target::App(index) => Some((index, hit.rect)),
            _ => None,
        })
        .enumerate()
        .take_while(|(order, (index, _))| order == index)
        .map(|(_, tile)| tile)
}

/// The gap between the first `count` pinned tiles that a pin dropped at
/// `pos` goes into: 0 is before the first tile and `count` after the last.
/// The nearest tile decides, by which half of it the pointer is over.
pub fn drop_gap(hits: &[Hit], pos: Pos2, count: usize) -> Option<usize> {
    let distance = |rect: &Rect| {
        let off = rect.center() - pos;
        // A tile in the pointer's own row is nearer than one above or below.
        rect.distance_to_pos(pos) * 4.0 + off.length()
    };
    pinned_tiles(hits)
        .take(count)
        .min_by(|(_, a), (_, b)| distance(a).total_cmp(&distance(b)))
        .map(|(index, rect)| {
            if pos.x > rect.center().x {
                index + 1
            } else {
                index
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::Vec2;

    fn hit(x: f32, target: Target) -> Hit {
        Hit {
            rect: Rect::from_min_size(Pos2::new(x, 0.0), Vec2::splat(100.0)),
            target,
        }
    }

    #[test]
    fn target_at_finds_the_tile_under_the_pointer() {
        let hits = [hit(0.0, Target::Game(0)), hit(120.0, Target::Game(1))];
        assert_eq!(
            target_at(&hits, Pos2::new(150.0, 50.0)),
            Some(Target::Game(1))
        );
        assert_eq!(
            target_at(&hits, Pos2::new(50.0, 50.0)),
            Some(Target::Game(0))
        );
    }

    #[test]
    fn target_at_is_none_between_and_outside_tiles() {
        let hits = [hit(0.0, Target::Game(0)), hit(120.0, Target::Game(1))];
        assert_eq!(target_at(&hits, Pos2::new(110.0, 50.0)), None);
        assert_eq!(target_at(&hits, Pos2::new(50.0, 300.0)), None);
    }

    #[test]
    fn target_at_ignores_tiles_clipped_to_nothing() {
        let clipped = Hit {
            rect: Rect::from_min_max(Pos2::new(50.0, 0.0), Pos2::new(10.0, 100.0)),
            target: Target::Item(7),
        };
        assert_eq!(target_at(&[clipped], Pos2::new(30.0, 50.0)), None);
    }

    /// Three pinned tiles in a row, then a second row of two, then the
    /// pane's Open button, which also opens app 1.
    fn grid() -> Vec<Hit> {
        let tile = |index: usize, x: f32, y: f32| Hit {
            rect: Rect::from_min_size(Pos2::new(x, y), Vec2::splat(40.0)),
            target: Target::App(index),
        };
        vec![
            hit(500.0, Target::Game(0)),
            tile(0, 0.0, 200.0),
            tile(1, 50.0, 200.0),
            tile(2, 100.0, 200.0),
            tile(3, 0.0, 250.0),
            tile(4, 50.0, 250.0),
            tile(1, 300.0, 400.0),
        ]
    }

    #[test]
    fn the_pinned_tiles_leave_out_the_panes_button() {
        let tiles: Vec<usize> = pinned_tiles(&grid()).map(|(index, _)| index).collect();
        assert_eq!(tiles, [0, 1, 2, 3, 4]);
    }

    #[test]
    fn a_drop_lands_beside_the_nearest_tile() {
        let hits = grid();
        // Left half of tile 1, and right half of it.
        assert_eq!(drop_gap(&hits, Pos2::new(55.0, 220.0), 5), Some(1));
        assert_eq!(drop_gap(&hits, Pos2::new(85.0, 220.0), 5), Some(2));
        // Past the end of the first row: after tile 2.
        assert_eq!(drop_gap(&hits, Pos2::new(160.0, 220.0), 5), Some(3));
        // On the second row, after its last tile.
        assert_eq!(drop_gap(&hits, Pos2::new(95.0, 265.0), 5), Some(5));
        // Only the first `count` tiles take part.
        assert_eq!(drop_gap(&hits, Pos2::new(150.0, 265.0), 3), Some(3));
        assert_eq!(drop_gap(&hits, Pos2::new(95.0, 265.0), 0), None);
    }

    #[test]
    fn target_at_prefers_the_later_overlapping_tile() {
        let hits = [hit(0.0, Target::Game(0)), hit(50.0, Target::Tab(2))];
        assert_eq!(
            target_at(&hits, Pos2::new(75.0, 50.0)),
            Some(Target::Tab(2))
        );
    }
}
