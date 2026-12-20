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
    /// A tile or row on another tab, or a search result, by position.
    Item(usize),
    /// The Library's filter, which a click moves on to the next.
    Filter,
    /// The Power button at the foot of the rail, which opens or closes the
    /// Power menu.
    Power,
    /// A row of the open Power menu, by position.
    PowerItem(usize),
    /// The open Power menu's own ground, between and round its rows. It
    /// keeps a click there from counting as a click outside the menu.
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

    #[test]
    fn target_at_prefers_the_later_overlapping_tile() {
        let hits = [hit(0.0, Target::Game(0)), hit(50.0, Target::Tab(2))];
        assert_eq!(
            target_at(&hits, Pos2::new(75.0, 50.0)),
            Some(Target::Tab(2))
        );
    }
}
