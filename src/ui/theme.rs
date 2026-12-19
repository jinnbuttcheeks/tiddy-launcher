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
    /// A capsule of dark glass that floats below the top edge, with what is
    /// behind it blurred through it.
    Liquid,
}

impl Look {
    pub const ALL: [Self; 3] = [Self::Dark, Self::Amoled, Self::Liquid];

    pub fn title(self) -> &'static str {
        match self {
            Self::Dark => "Luxury Dark",
            Self::Amoled => "AMOLED Black",
            Self::Liquid => "Liquid Glass",
        }
    }

    pub fn theme(self) -> Theme {
        match self {
            Self::Dark => Theme::DARK,
            Self::Amoled => Theme::AMOLED,
            Self::Liquid => Theme::LIQUID,
        }
    }
}

/// How a look sets the pill and the panel on the screen, in points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Form {
    /// Space between the top of the screen and the capsule once it has
    /// grown out of the resting sliver. Zero keeps it on the top edge.
    pub gap: f32,
    /// See-through room left at the sides of the capsule and below it, so
    /// its shadow has somewhere to fall.
    pub margin: f32,
    /// The open panel's corner radius. A capsule that floats has all four
    /// corners rounded; one on the top edge only its lower two.
    pub panel_radius: f32,
}

impl Form {
    /// On the top edge, square above and rounded below, with no room
    /// around it.
    pub const ATTACHED: Self = Self {
        gap: 0.0,
        margin: 0.0,
        panel_radius: radius::PANEL,
    };

    /// Below the top edge, rounded all round, with room for a shadow.
    pub const FLOATING: Self = Self {
        gap: 8.0,
        margin: 24.0,
        panel_radius: radius::CAPSULE,
    };

    /// True when the capsule leaves the top edge as it grows.
    pub fn floats(self) -> bool {
        self.gap > 0.0
    }
}

/// The material of a look whose capsule is glass: a tinted body over the
/// blurred screen behind it, a fine edge, and a shadow.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Glass {
    /// The body's colour, before its opacity is applied.
    pub body: Color32,
    /// The body's opacity while the blur is showing behind it.
    pub over_blur: f32,
    /// The body's opacity when there is no blur behind it, so what is behind
    /// stays quiet enough for the text on it to be read.
    pub alone: f32,
    /// The hairline all round the capsule.
    pub edge: Color32,
    /// The line of light along the inside of the capsule's top edge.
    pub highlight: Color32,
    /// The shadow under the capsule.
    pub shadow: Color32,
    /// How far the shadow is blurred, in points.
    pub shadow_blur: f32,
    /// How far below the capsule the shadow falls, in points.
    pub shadow_drop: f32,
}

impl Glass {
    /// Dark glass: a near-black body, white edges, a soft deep shadow.
    pub const DARK: Self = Self {
        body: Color32::from_rgb(22, 22, 26),
        over_blur: OPACITY_OVER_BLUR,
        alone: OPACITY_ALONE,
        // White at 6 % and 14 %, with the alpha multiplied in.
        edge: Color32::from_rgba_premultiplied(15, 15, 15, 15),
        highlight: Color32::from_rgba_premultiplied(36, 36, 36, 36),
        // Black at 43 %.
        shadow: Color32::from_black_alpha(110),
        shadow_blur: 28.0,
        shadow_drop: 10.0,
    };

    /// The body, at the opacity for whether the blur is behind it.
    pub fn body_color(&self, blurred: bool) -> Color32 {
        let opacity = if blurred { self.over_blur } else { self.alone };
        self.body.gamma_multiply(opacity)
    }
}

/// The glass body's opacity while Windows blurs the screen behind it.
pub const OPACITY_OVER_BLUR: f32 = 0.58;
/// The glass body's opacity without the blur: over a full-screen program,
/// or when the blur could not be set up.
pub const OPACITY_ALONE: f32 = 0.90;

/// The colours of a look.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Theme {
    /// Where the capsule sits and how its corners are rounded.
    pub form: Form,
    /// The capsule's material when it is glass; `None` is a solid ground.
    pub glass: Option<Glass>,
    /// The panel itself. Glass has none of its own: it is see-through.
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
        form: Form::ATTACHED,
        glass: None,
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
        form: Form::ATTACHED,
        glass: None,
        ground: Color32::BLACK,
        raised: Color32::BLACK,
        selected: Color32::from_rgb(22, 22, 22),
        line: Color32::from_rgb(28, 28, 28),
        ink: Color32::from_rgb(242, 242, 242),
        mid: Color32::from_rgb(154, 154, 154),
        low: Color32::from_rgb(92, 92, 92),
        accent: Color32::from_rgb(242, 242, 242),
    };

    /// Glass. The areas inside it are veils of white rather than solid
    /// greys, so the blur keeps showing through them; the text is Dark's.
    pub const LIQUID: Self = Self {
        form: Form::FLOATING,
        glass: Some(Glass::DARK),
        ground: Color32::TRANSPARENT,
        // White at 5 %, 10 % and 9 %, with the alpha multiplied in.
        raised: Color32::from_rgba_premultiplied(13, 13, 13, 13),
        selected: Color32::from_rgba_premultiplied(26, 26, 26, 26),
        line: Color32::from_rgba_premultiplied(23, 23, 23, 23),
        ink: Self::DARK.ink,
        mid: Self::DARK.mid,
        low: Self::DARK.low,
        accent: Self::DARK.accent,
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
    /// All four corners of the open panel when it floats as a capsule.
    pub const CAPSULE: f32 = 30.0;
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
    fn only_liquid_floats_and_is_glass() {
        assert!(Look::Liquid.theme().form.floats());
        assert!(Look::Liquid.theme().glass.is_some());
        for look in [Look::Dark, Look::Amoled] {
            assert_eq!(look.theme().form, Form::ATTACHED);
            assert_eq!(look.theme().glass, None);
        }
        assert_eq!(Form::FLOATING.gap, 8.0);
        assert_eq!(Form::FLOATING.margin, 24.0);
        assert_eq!(serde_json::from_str::<Look>("\"liquid\"").unwrap(), Look::Liquid);
    }

    #[test]
    fn the_glass_is_thinner_over_the_blur_than_without_it() {
        let glass = Glass::DARK;
        assert!(glass.body_color(true).a() < glass.body_color(false).a());
        assert!(glass.body_color(false).a().abs_diff(230) <= 1);
        assert!(glass.body_color(true).a().abs_diff(148) <= 1);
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
