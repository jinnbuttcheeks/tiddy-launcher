//! Tiddy's design tokens: every colour, size, radius and duration the
//! interface uses, in one place.
//!
//! A theme is data. The drawing code asks the theme for "the ground" or
//! "a row's height" and never holds a colour of its own, so a new theme is
//! a new table and nothing else.

use eframe::egui::Color32;
use serde::{Deserialize, Serialize};

/// How much the interface moves.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Animation {
    /// Nothing animates: every change is drawn in one frame. The default,
    /// because the panel must never make its owner wait.
    #[default]
    Instant,
    /// Short and quick.
    Snappy,
    /// Longer and softer.
    Smooth,
    /// Springs, as the first version of Tiddy moved.
    Dynamic,
}

impl Animation {
    pub const ALL: [Self; 4] = [Self::Instant, Self::Snappy, Self::Smooth, Self::Dynamic];

    /// Seconds a movement takes to look settled. `None` is no movement.
    pub fn response(self) -> Option<f32> {
        match self {
            Self::Instant => None,
            Self::Snappy => Some(0.10),
            Self::Smooth => Some(0.18),
            Self::Dynamic => Some(0.28),
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Instant => "Instant",
            Self::Snappy => "Snappy",
            Self::Smooth => "Smooth",
            Self::Dynamic => "Dynamic",
        }
    }
}

/// Which look is in use.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Look {
    /// Deep neutral charcoal.
    #[default]
    Dark,
    /// True black, nothing lit that need not be.
    Amoled,
}

impl Look {
    pub const ALL: [Self; 2] = [Self::Dark, Self::Amoled];

    pub fn title(self) -> &'static str {
        match self {
            Self::Dark => "Luxury Dark",
            Self::Amoled => "AMOLED Black",
        }
    }

    pub fn theme(self) -> Theme {
        match self {
            Self::Dark => Theme::DARK,
            Self::Amoled => Theme::AMOLED,
        }
    }
}

/// The colours of a look.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Theme {
    /// The panel itself.
    pub ground: Color32,
    /// The game pane and other areas set a step above the ground.
    pub raised: Color32,
    /// The row or tile in focus.
    pub selected: Color32,
    /// Hairlines between areas.
    pub line: Color32,
    /// Text that matters.
    pub ink: Color32,
    /// Text that supports.
    pub mid: Color32,
    /// Labels, hints, units.
    pub low: Color32,
    /// The accent used until a game lends its own.
    pub accent: Color32,
}

impl Theme {
    pub const DARK: Self = Self {
        ground: Color32::from_rgb(14, 14, 16),
        raised: Color32::from_rgb(20, 20, 23),
        selected: Color32::from_rgb(30, 30, 34),
        line: Color32::from_rgb(34, 34, 38),
        ink: Color32::from_rgb(242, 242, 244),
        mid: Color32::from_rgb(160, 160, 166),
        low: Color32::from_rgb(98, 98, 104),
        accent: Color32::from_rgb(232, 232, 236),
    };

    pub const AMOLED: Self = Self {
        ground: Color32::BLACK,
        raised: Color32::BLACK,
        selected: Color32::from_rgb(22, 22, 22),
        line: Color32::from_rgb(28, 28, 28),
        ink: Color32::from_rgb(242, 242, 242),
        mid: Color32::from_rgb(154, 154, 154),
        low: Color32::from_rgb(92, 92, 92),
        accent: Color32::from_rgb(242, 242, 242),
    };
}

/// Sizes, in points. The same in every look.
pub mod size {
    /// The open panel.
    pub const PANEL: [f32; 2] = [860.0, 600.0];
    /// The search line across the top of the panel.
    pub const HEADER: f32 = 56.0;
    /// The icon rail down the left.
    pub const RAIL: f32 = 54.0;
    /// The selected game's pane at the right of Home.
    pub const PANE: f32 = 300.0;
    /// The art at the top of the game pane.
    pub const PANE_ART: f32 = 214.0;
    /// The strip along the bottom of a screen.
    pub const FOOTER: f32 = 46.0;
    /// A row in a list.
    pub const ROW: f32 = 50.0;
    /// An icon in the rail.
    pub const RAIL_ICON: f32 = 36.0;
    /// A pinned app's icon on Home.
    pub const APP_ICON: f32 = 30.0;
    /// Space between the edge of an area and what is in it.
    pub const PAD: f32 = 20.0;
}

/// Corner radii, in points. Each is about half the one above it, so nested
/// shapes stay concentric.
pub mod radius {
    /// The panel's lower corners.
    pub const PANEL: f32 = 18.0;
    /// Rows, buttons, the rail's icons.
    pub const ROW: f32 = 9.0;
    /// Covers and small pictures.
    pub const COVER: f32 = 4.0;
}

/// Type sizes, in points.
pub mod type_size {
    /// The search line.
    pub const SEARCH: f32 = 17.0;
    /// A game's name in the pane.
    pub const TITLE: f32 = 19.0;
    /// Rows and controls.
    pub const BODY: f32 = 14.0;
    /// Secondary text.
    pub const SMALL: f32 = 12.5;
    /// Section labels and units, set in capitals.
    pub const LABEL: f32 = 10.5;
}

/// The colour a game lends the interface: its own, lifted until it reads
/// on a dark ground and never so bright that black text on it fails.
pub fn accent_from(average: [u8; 3]) -> Color32 {
    let [r, g, b] = average.map(f32::from);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    if max - min < 18.0 {
        // A grey picture has no colour to lend.
        return Theme::DARK.accent;
    }
    // Keep the hue, set the brightness: scale so the strongest channel
    // sits at 214, then pull the others a little toward it.
    let scale = 214.0 / max;
    let lift = |c: f32| ((c * scale) * 0.82 + 214.0 * 0.18).round().clamp(0.0, 255.0) as u8;
    Color32::from_rgb(lift(r), lift(g), lift(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instant_is_the_default_and_does_not_move() {
        assert_eq!(Animation::default(), Animation::Instant);
        assert_eq!(Animation::Instant.response(), None);
        // Each preset after it is slower than the one before.
        let times: Vec<f32> = Animation::ALL.iter().filter_map(|a| a.response()).collect();
        assert!(times.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn amoled_is_true_black() {
        assert_eq!(Look::Amoled.theme().ground, Color32::BLACK);
        assert_ne!(Look::Dark.theme().ground, Color32::BLACK);
    }

    #[test]
    fn a_games_colour_is_lifted_and_a_grey_one_gives_the_default() {
        let dim_red = accent_from([60, 8, 12]);
        assert!(dim_red.r() > 200 && dim_red.g() < 120);
        // Bright enough for black text on it.
        let teal = accent_from([40, 150, 150]);
        assert!(u32::from(teal.g()) + u32::from(teal.b()) > 380);
        assert_eq!(accent_from([40, 42, 44]), Theme::DARK.accent);
    }

    #[test]
    fn the_names_are_saved_in_lower_case() {
        assert_eq!(serde_json::to_string(&Animation::Snappy).unwrap(), "\"snappy\"");
        assert_eq!(serde_json::from_str::<Look>("\"amoled\"").unwrap(), Look::Amoled);
    }
}
