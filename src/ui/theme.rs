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

/// How much of the blurred screen shows through a glass body. The owner
/// chooses; it matters only in a glass look.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GlassStrength {
    /// Thin: the most of what is behind shows through.
    Clear,
    /// Between the two. The default.
    #[default]
    Frosted,
    /// Dense: the least shows through, for busy bright screens.
    Smoked,
}

impl GlassStrength {
    pub const ALL: [Self; 3] = [Self::Clear, Self::Frosted, Self::Smoked];

    pub fn title(self) -> &'static str {
        match self {
            Self::Clear => "Clear",
            Self::Frosted => "Frosted",
            Self::Smoked => "Smoked",
        }
    }

    /// The body's opacity over the blur at this strength.
    pub fn opacity(self) -> f32 {
        match self {
            Self::Clear => OPACITY_CLEAR,
            Self::Frosted => OPACITY_FROSTED,
            Self::Smoked => OPACITY_SMOKED,
        }
    }
}

/// The material of a look whose capsule is glass: a tinted body over the
/// blurred screen behind it, a sheen, a lit rim with a shaded foot, and a
/// shadow that falls only outside it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Glass {
    /// The body's colour, before its opacity is applied.
    pub body: Color32,
    /// The body's opacity when there is no blur behind it, so what is behind
    /// stays quiet enough for the text on it to be read. With the blur, the
    /// owner's [`GlassStrength`] decides.
    pub alone: f32,
    /// The veil of light over the body at its top edge, fading down to
    /// [`Glass::sheen_bottom`]. Without its own light a dark body over a dark
    /// screen is only a dark panel.
    pub sheen_top: Color32,
    /// The sheen at the body's bottom edge.
    pub sheen_bottom: Color32,
    /// The width of the rim, the top light and the foot, in points.
    pub hairline: f32,
    /// The hairline all round the inside of the capsule's edge.
    pub rim: Color32,
    /// The brighter light on the edge across the top, following the top
    /// corners' curve. Each band is the edge's colour from the band above's
    /// depth down to its own, the depths as shares of the corner radius, so
    /// the light fades down the curve rather than stopping at once.
    pub top_light: [(f32, Color32); 3],
    /// The shaded hairline just inside the rim along the bottom, up to one
    /// corner radius, so the capsule has a lit top and a foot.
    pub foot: Color32,
    /// The shadow's colour where it meets the capsule's edge. It falls to
    /// nothing at its outer edge, and there is none under the capsule.
    pub shadow: Color32,
    /// How far out the shadow's middle ring sits, as a share of the spread
    /// and the drop.
    pub shadow_middle_at: f32,
    /// The shadow's strength at its middle ring, as a share of its strength
    /// at the edge. Less than the share of the way out, so the shadow falls
    /// off quickly near the capsule and lingers further out.
    pub shadow_middle_strength: f32,
    /// How far the shadow's outer edge lies beyond the capsule's, in points.
    pub shadow_spread: f32,
    /// How far the shadow's outer edge is moved down, in points. Less than
    /// the spread, so the outer edge never crosses the capsule's: above the
    /// capsule the shadow reaches `spread - drop`, which must fit in the
    /// form's gap, and below it `spread + drop`, which must fit in the
    /// margin.
    pub shadow_drop: f32,
}

impl Glass {
    /// Dark glass: a cool near-black body, a white sheen and rim, a dark
    /// foot, a soft shadow outside it.
    pub const DARK: Self = Self {
        body: Color32::from_rgb(26, 28, 34),
        alone: OPACITY_ALONE,
        // White at 12 % and 4 %, with the alpha multiplied in: enough to lift
        // the body off a black window behind it.
        sheen_top: Color32::from_rgba_premultiplied(31, 31, 31, 31),
        sheen_bottom: Color32::from_rgba_premultiplied(10, 10, 10, 10),
        hairline: 1.0,
        // White at 16 %, with the alpha multiplied in.
        rim: Color32::from_rgba_premultiplied(41, 41, 41, 41),
        // White at 34 % down to 0.4 of the radius, 20 % to 0.7, 9 % to the
        // full radius.
        top_light: [
            (0.4, Color32::from_rgba_premultiplied(87, 87, 87, 87)),
            (0.7, Color32::from_rgba_premultiplied(51, 51, 51, 51)),
            (1.0, Color32::from_rgba_premultiplied(23, 23, 23, 23)),
        ],
        // Black at 20 %.
        foot: Color32::from_black_alpha(51),
        // Black at 35 %.
        shadow: Color32::from_black_alpha(89),
        shadow_middle_at: 0.4,
        shadow_middle_strength: 0.35,
        shadow_spread: 16.0,
        shadow_drop: 8.0,
    };

    /// The body, at the opacity for whether the blur is behind it and, if
    /// it is, the owner's `strength`.
    pub fn body_color(&self, blurred: bool, strength: GlassStrength) -> Color32 {
        let opacity = if blurred { strength.opacity() } else { self.alone };
        self.body.gamma_multiply(opacity)
    }
}

/// The glass body's opacity over the blur when the owner chooses Clear.
pub const OPACITY_CLEAR: f32 = 0.26;
/// The glass body's opacity over the blur when the owner chooses Frosted.
pub const OPACITY_FROSTED: f32 = 0.40;
/// The glass body's opacity over the blur when the owner chooses Smoked.
pub const OPACITY_SMOKED: f32 = 0.58;
/// The glass body's opacity without the blur: over a full-screen program,
/// or when the blur could not be set up. The same at every strength.
pub const OPACITY_ALONE: f32 = 0.90;
/// The glass body's opacity in a menu that opens over the panel, such as the
/// Power menu. A menu lies over the panel's own content, never straight over
/// the blur, so what would show through it is icons and text that collide
/// with its rows. Even three per cent of a bright icon still reads on the
/// dark body, so the body is solid; the capsule's light, rim and shadow keep
/// it reading as a sheet of the same glass.
pub const OPACITY_POPUP: f32 = 1.0;

/// The alpha of Liquid's least important text, white with the alpha
/// multiplied in: 60 %.
const LOW_ON_GLASS: u8 = 153;

/// White at 8 %, with the alpha multiplied in: the ground of a tile with no
/// picture, in every look.
const TILE_VEIL: Color32 = Color32::from_rgba_premultiplied(20, 20, 20, 20);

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
    /// The ground of a tile with no picture of its own: an app's icon, a
    /// game without a cover, the tile that adds one. A thin veil of white,
    /// so the ground under it shows through.
    pub tile: Color32,
    /// The veil laid over a tile's picture to dim it, with a note on top:
    /// a hidden game or app, a game whose files are gone.
    pub dim: Color32,
    /// A small menu that opens over a screen, such as the Power menu. In a
    /// glass look it is a denser pane of the same glass, so the screen
    /// behind still shows faintly through it.
    pub popup: Color32,
    /// The shadow round a popup, where it meets the popup's edge.
    pub popup_shadow: Color32,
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
        tile: TILE_VEIL,
        // Black at 69 %.
        dim: Color32::from_black_alpha(175),
        popup: Color32::from_rgb(23, 23, 27),
        // Black at 55 %.
        popup_shadow: Color32::from_black_alpha(140),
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
        tile: TILE_VEIL,
        dim: Color32::from_black_alpha(175),
        // True black like the rest; its hairline edge sets it apart.
        popup: Color32::BLACK,
        popup_shadow: Color32::from_black_alpha(140),
    };

    /// Glass. The areas inside it are veils of white rather than solid
    /// greys, so the blur keeps showing through them. The text that matters
    /// is Dark's; the supporting text is translucent white, which keeps its
    /// distance from whatever is behind, light or dark, where Dark's solid
    /// greys sink into a bright blur or into the body's own darkness.
    pub const LIQUID: Self = Self {
        form: Form::FLOATING,
        glass: Some(Glass::DARK),
        ground: Color32::TRANSPARENT,
        // White at 5 %, 10 % and 9 %, with the alpha multiplied in.
        raised: Color32::from_rgba_premultiplied(13, 13, 13, 13),
        selected: Color32::from_rgba_premultiplied(26, 26, 26, 26),
        line: Color32::from_rgba_premultiplied(23, 23, 23, 23),
        ink: Self::DARK.ink,
        // White at 82 % and LOW_ON_GLASS, with the alpha multiplied in.
        mid: Color32::from_rgba_premultiplied(209, 209, 209, 209),
        low: Color32::from_rgba_premultiplied(LOW_ON_GLASS, LOW_ON_GLASS, LOW_ON_GLASS, LOW_ON_GLASS),
        accent: Self::DARK.accent,
        tile: TILE_VEIL,
        // The glass body's colour at 62 %, with the alpha multiplied in: a
        // dark veil of the same glass rather than a black box.
        dim: Color32::from_rgba_premultiplied(16, 17, 21, 158),
        // The glass body's colour at OPACITY_POPUP, so the icons and text
        // beneath a menu do not show through and collide with its own.
        popup: Glass::DARK.body,
        popup_shadow: Glass::DARK.shadow,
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
    /// A popup menu's width.
    pub const MENU_WIDTH: f32 = 268.0;
    /// A row in a popup menu.
    pub const MENU_ROW: f32 = 40.0;
    /// Space between a popup menu's edge and its rows.
    pub const MENU_PAD: f32 = 6.0;
    /// Space between a popup menu and what it opened from.
    pub const MENU_GAP: f32 = 8.0;
    /// Covers across the Library, at the large and the small size.
    pub const COVERS_ACROSS: f32 = 6.0;
    pub const COVERS_ACROSS_SMALL: f32 = 8.0;
    /// Space between the Library's covers, across and down, at the large
    /// and the small size.
    pub const COVER_GAP: [f32; 2] = [14.0, 8.0];
    pub const COVER_GAP_SMALL: [f32; 2] = [10.0, 8.0];
    /// A cover's height for its width: covers are two by three.
    pub const COVER_SHAPE: f32 = 1.5;
    /// The room under a cover for the game's name.
    pub const COVER_LABEL: f32 = 26.0;
    /// A tile on the Apps screen, which is square.
    pub const APP_TILE: f32 = 77.0;
    /// Space between the Apps screen's tiles, across and down.
    pub const APP_TILE_GAP: [f32; 2] = [12.5, 6.0];
    /// The room under an app's tile for its name.
    pub const APP_TILE_LABEL: f32 = 28.0;
    /// An app's icon on its tile, as a share of the tile's width.
    pub const APP_TILE_ICON: f32 = 0.56;
    /// The height of the line above a grid, which says how many there are.
    pub const GRID_LINE: f32 = 26.0;
    /// How much a focused cover and a focused app tile grow.
    pub const COVER_LIFT: f32 = 0.03;
    pub const APP_TILE_LIFT: f32 = 0.04;
    /// The width of the ring round a focused tile, and its distance out
    /// from the tile.
    pub const FOCUS_RING: f32 = 2.0;
    pub const FOCUS_RING_GAP: f32 = 3.0;
    /// The dot in a tile's corner that marks it as kept on Home, and how
    /// far in from the corner its centre sits, on a cover and on an app tile.
    pub const PIN_DOT: f32 = 4.0;
    pub const PIN_DOT_INSET: f32 = 11.0;
    pub const PIN_DOT_SMALL: f32 = 3.5;
    pub const PIN_DOT_SMALL_INSET: f32 = 10.0;
    /// The width of the bar that marks where a dragged pin will land.
    pub const DROP_MARK: f32 = 3.0;
    /// How faint a pinned app looks while it is being dragged away.
    pub const DRAGGED: f32 = 0.3;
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
    /// A popup menu: a row's radius plus the menu's padding, so the rows
    /// inside it sit concentric with its corners.
    pub const MENU: f32 = ROW + super::size::MENU_PAD;
    /// Covers and small pictures.
    pub const COVER: f32 = 4.0;
    /// A tile in the Library or Apps grid, cover or icon. A small cover
    /// takes a smaller corner, so a thumbnail is not a blob: at most
    /// [`TILE_SHARE`] of its width.
    pub const TILE: f32 = 12.0;
    pub const TILE_SHARE: f32 = 0.16;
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
    /// The line above a grid, and a note laid over a tile.
    pub const NOTE: f32 = 13.0;
    /// A tile's name under it.
    pub const TILE: f32 = 12.0;
    /// The plus on a tile that adds something, as a share of the tile's
    /// width.
    pub const ADD_SHARE: f32 = 0.4;
    /// A game's initials on a tile without a cover, as a share of the
    /// tile's width.
    pub const INITIALS_SHARE: f32 = 0.3;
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
        // Without the blur the strength makes no difference.
        for strength in GlassStrength::ALL {
            assert!(glass.body_color(true, strength).a() < glass.body_color(false, strength).a());
            assert!(glass.body_color(false, strength).a().abs_diff(230) <= 1);
        }
        assert!(glass.body_color(true, GlassStrength::Clear).a().abs_diff(66) <= 1);
        assert!(glass.body_color(true, GlassStrength::Frosted).a().abs_diff(102) <= 1);
        assert!(glass.body_color(true, GlassStrength::Smoked).a().abs_diff(148) <= 1);
        assert_eq!(GlassStrength::default(), GlassStrength::Frosted);
        assert_eq!(serde_json::to_string(&GlassStrength::Smoked).unwrap(), "\"smoked\"");
    }

    #[test]
    fn the_shadow_fits_round_a_floating_capsule() {
        let glass = Glass::DARK;
        let form = Form::FLOATING;
        // The outer edge never crosses the capsule's.
        assert!(glass.shadow_drop < glass.shadow_spread);
        // Above, below and at the sides it stays inside the window.
        assert!(glass.shadow_spread - glass.shadow_drop <= form.gap);
        assert!(glass.shadow_spread + glass.shadow_drop <= form.margin);
        assert!(glass.shadow_spread <= form.margin);
        // It falls off faster than a straight line.
        assert!(glass.shadow_middle_strength < 1.0 - glass.shadow_middle_at);
        // The top light's bands go down the corner and fade as they go.
        for pair in glass.top_light.windows(2) {
            assert!(pair[0].0 < pair[1].0 && pair[0].1.a() > pair[1].1.a());
        }
        assert_eq!(glass.top_light[2].0, 1.0);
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
    fn on_glass_the_tiles_veils_and_supporting_text_are_see_through() {
        let liquid = Look::Liquid.theme();
        let veils = [
            liquid.tile,
            liquid.dim,
            liquid.mid,
            liquid.low,
            liquid.selected,
        ];
        for colour in veils {
            assert!(colour.a() < u8::MAX, "{colour:?}");
        }
        // Every look has a tile ground and a dimming veil that let the
        // ground or the picture under them show.
        for look in Look::ALL {
            let theme = look.theme();
            assert!(theme.tile.a() > 0 && theme.tile.a() < u8::MAX);
            assert!(theme.dim.a() > 0 && theme.dim.a() < u8::MAX);
        }
    }

    #[test]
    fn a_glass_popup_is_the_glass_body_dense_enough_to_hide_the_panel() {
        // A menu over the panel's content in Liquid is the glass body, and
        // nothing beneath it shows through.
        let popup = Theme::LIQUID.popup;
        let body = Glass::DARK.body.gamma_multiply(OPACITY_POPUP);
        for (made, wanted) in popup.to_array().into_iter().zip(body.to_array()) {
            assert!(made.abs_diff(wanted) <= 1, "{popup:?} against {body:?}");
        }
        assert_eq!(popup.a(), u8::MAX);
    }

    #[test]
    fn a_popup_menus_corners_sit_concentric_with_its_rows() {
        assert_eq!(radius::MENU - size::MENU_PAD, radius::ROW);
    }

    #[test]
    fn the_names_are_saved_in_lower_case() {
        assert_eq!(serde_json::to_string(&Animation::Snappy).unwrap(), "\"snappy\"");
        assert_eq!(serde_json::from_str::<Look>("\"amoled\"").unwrap(), Look::Amoled);
    }
}
