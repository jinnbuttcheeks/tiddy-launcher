//! Drawing helpers shared by the screens.

use std::collections::HashMap;

use eframe::egui::{
    self, Align2, Color32, FontFamily, FontId, Painter, Pos2, Rect, TextureHandle, Vec2,
};

use super::fonts;

/// Text weight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Weight {
    Regular,
    Semibold,
    Bold,
}

/// A font of the given size (in points) and weight.
pub fn font(size: f32, weight: Weight) -> FontId {
    let family = match weight {
        Weight::Regular => FontFamily::Proportional,
        Weight::Semibold => FontFamily::Name(fonts::SEMIBOLD.into()),
        Weight::Bold => FontFamily::Name(fonts::BOLD.into()),
    };
    FontId::new(size, family)
}

/// Linear interpolation.
pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Ease-out cubic, for one-shot transitions with a fixed duration.
pub fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// A critically damped spring: it settles without overshoot and can be
/// retargeted at any moment without a jump in velocity.
#[derive(Debug, Clone, Copy, Default)]
struct Spring {
    pos: f32,
    vel: f32,
}

/// A set of named springs that remembers whether anything is still moving.
pub struct Springs {
    map: HashMap<u64, Spring>,
    moving: bool,
    /// Seconds a spring takes to visibly settle. `None` is no movement at
    /// all: every value is at its target in the frame it is asked for.
    response: Option<f32>,
}

impl Default for Springs {
    fn default() -> Self {
        Self {
            map: HashMap::new(),
            moving: false,
            response: Some(Self::RESPONSE),
        }
    }
}

impl Springs {
    /// Seconds the spring takes to visibly settle, unless told otherwise.
    const RESPONSE: f32 = 0.28;

    /// Sets how long movements take; `None` makes every change immediate.
    pub fn set_response(&mut self, response: Option<f32>) {
        self.response = response;
    }

    /// Marks the start of a frame.
    pub fn begin_frame(&mut self) {
        self.moving = false;
    }

    /// True if any spring moved this frame, so another frame is needed.
    pub fn moving(&self) -> bool {
        self.moving
    }

    /// Advances spring `key` toward `target` by `dt` seconds and returns its position.
    /// A spring seen for the first time starts at its target.
    pub fn value(&mut self, key: u64, target: f32, dt: f32) -> f32 {
        let spring = self.map.entry(key).or_insert(Spring {
            pos: target,
            vel: 0.0,
        });
        let Some(response) = self.response else {
            // No movement: there is nothing to draw a second frame for.
            spring.pos = target;
            spring.vel = 0.0;
            return target;
        };
        let omega = std::f32::consts::TAU / response;
        // Integrate in small steps so a long frame cannot make the spring unstable.
        let mut left = dt.clamp(0.0, 0.1);
        while left > 0.0 {
            let step = left.min(1.0 / 240.0);
            let accel = -omega * omega * (spring.pos - target) - 2.0 * omega * spring.vel;
            spring.vel += accel * step;
            spring.pos += spring.vel * step;
            left -= step;
        }
        // "Close enough" scales with the size of the target. A fixed tiny
        // threshold can never be met for a target in the hundreds, because
        // the remaining distance is smaller than the steps a 32-bit float
        // can take there, and the spring would count as moving for ever.
        let near = 0.0005 * target.abs().max(1.0);
        if (spring.pos - target).abs() < near && spring.vel.abs() < near {
            spring.pos = target;
            spring.vel = 0.0;
        } else {
            self.moving = true;
        }
        spring.pos
    }

    /// Sets spring `key` to `pos` at rest, so the next `value` call animates from there.
    pub fn reset(&mut self, key: u64, pos: f32) {
        self.map.insert(key, Spring { pos, vel: 0.0 });
    }
}

/// A stable key for a spring from a tag and an index.
pub fn key(tag: &str, index: usize) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (tag, index).hash(&mut hasher);
    hasher.finish()
}

/// Draws text and returns the rectangle it covers.
pub fn text(
    painter: &Painter,
    pos: Pos2,
    anchor: Align2,
    content: &str,
    font: FontId,
    color: Color32,
) -> Rect {
    painter.text(pos, anchor, content, font, color)
}

/// Draws text cut to `max_width` with an ellipsis, anchored at its left-centre.
pub fn text_elided(
    painter: &Painter,
    left_center: Pos2,
    max_width: f32,
    content: &str,
    font: FontId,
    color: Color32,
) {
    let mut shown = content.to_owned();
    loop {
        let galley = painter.layout_no_wrap(shown.clone(), font.clone(), color);
        if galley.size().x <= max_width || shown.chars().count() <= 2 {
            let pos = Pos2::new(left_center.x, left_center.y - galley.size().y / 2.0);
            painter.galley(pos, galley, color);
            return;
        }
        let keep = shown
            .trim_end_matches('…')
            .chars()
            .count()
            .saturating_sub(1);
        shown = shown
            .chars()
            .take(keep)
            .collect::<String>()
            .trim_end()
            .to_owned()
            + "…";
    }
}

/// The part of a texture to show so it fills `rect` without distortion.
pub fn cover_uv(texture: &TextureHandle, rect: Rect) -> Rect {
    let size = texture.resolution_vec2();
    if size.x <= 0.0 || size.y <= 0.0 || rect.width() <= 0.0 || rect.height() <= 0.0 {
        return Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
    }
    let image_aspect = size.x / size.y;
    let rect_aspect = rect.width() / rect.height();
    if image_aspect > rect_aspect {
        let shown = rect_aspect / image_aspect;
        let inset = (1.0 - shown) / 2.0;
        Rect::from_min_max(Pos2::new(inset, 0.0), Pos2::new(1.0 - inset, 1.0))
    } else {
        let shown = image_aspect / rect_aspect;
        let inset = (1.0 - shown) / 2.0;
        Rect::from_min_max(Pos2::new(0.0, inset), Pos2::new(1.0, 1.0 - inset))
    }
}

/// Draws a texture filling `rect` (cropped, never stretched) with rounded corners.
pub fn image_fill(
    painter: &Painter,
    texture: &TextureHandle,
    rect: Rect,
    radius: f32,
    tint: Color32,
) {
    let shape = egui::epaint::RectShape::filled(rect, radius, tint)
        .with_texture(texture.id(), cover_uv(texture, rect));
    painter.add(shape);
}

/// The largest rectangle with the texture's aspect ratio that fits in `bounds`,
/// anchored to the left edge and vertically centred.
pub fn fit_left(texture: &TextureHandle, bounds: Rect) -> Rect {
    let size = texture.resolution_vec2();
    if size.x <= 0.0 || size.y <= 0.0 {
        return bounds;
    }
    let scale = (bounds.width() / size.x).min(bounds.height() / size.y);
    let fitted = size * scale;
    Rect::from_min_size(
        Pos2::new(bounds.left(), bounds.center().y - fitted.y / 2.0),
        fitted,
    )
}

/// A controller button glyph: a filled disc with a letter.
pub fn button_glyph(
    painter: &Painter,
    center: Pos2,
    radius: f32,
    letter: &str,
    fill: Color32,
    ink: Color32,
) {
    painter.circle_filled(center, radius, fill);
    painter.text(
        center,
        Align2::CENTER_CENTER,
        letter,
        font(radius * 1.15, Weight::Bold),
        ink,
    );
}

/// Scales `rect` about its centre.
pub fn scaled(rect: Rect, scale: f32) -> Rect {
    Rect::from_center_size(rect.center(), rect.size() * scale)
}

/// A vertical black scrim over `rect`, from `top_alpha` at the top to `bottom_alpha` at the bottom.
pub fn scrim_vertical(painter: &Painter, rect: Rect, top_alpha: f32, bottom_alpha: f32) {
    let top = Color32::from_black_alpha((top_alpha.clamp(0.0, 1.0) * 255.0) as u8);
    let bottom = Color32::from_black_alpha((bottom_alpha.clamp(0.0, 1.0) * 255.0) as u8);
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.left_top(), top);
    mesh.colored_vertex(rect.right_top(), top);
    mesh.colored_vertex(rect.right_bottom(), bottom);
    mesh.colored_vertex(rect.left_bottom(), bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(egui::Shape::mesh(mesh));
}

/// A horizontal black scrim over `rect`, from `left_alpha` at the left to `right_alpha` at the right.
pub fn scrim_horizontal(painter: &Painter, rect: Rect, left_alpha: f32, right_alpha: f32) {
    let left = Color32::from_black_alpha((left_alpha.clamp(0.0, 1.0) * 255.0) as u8);
    let right = Color32::from_black_alpha((right_alpha.clamp(0.0, 1.0) * 255.0) as u8);
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.left_top(), left);
    mesh.colored_vertex(rect.right_top(), right);
    mesh.colored_vertex(rect.right_bottom(), right);
    mesh.colored_vertex(rect.left_bottom(), left);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(egui::Shape::mesh(mesh));
}

/// Offsets a point.
pub fn at(origin: Pos2, x: f32, y: f32) -> Pos2 {
    origin + Vec2::new(x, y)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs spring 1 toward `target` at 240 frames a second and returns how
    /// many frames it took to come to rest, or `None` if it never did.
    fn frames_to_rest(springs: &mut Springs, target: f32) -> Option<usize> {
        (1..=2000).find(|_| {
            springs.begin_frame();
            springs.value(1, target, 1.0 / 240.0);
            !springs.moving()
        })
    }

    #[test]
    fn a_spring_first_seen_starts_at_rest_on_its_target() {
        let mut springs = Springs::default();
        springs.begin_frame();
        assert_eq!(springs.value(1, 0.75, 1.0 / 60.0), 0.75);
        assert!(!springs.moving());
    }

    #[test]
    fn a_spring_reaches_a_new_target_and_comes_to_rest() {
        let mut springs = Springs::default();
        springs.reset(1, 0.0);
        let frames = frames_to_rest(&mut springs, 1.0).expect("the spring never came to rest");
        // About a second at most, and it lands exactly on the target.
        assert!(frames < 400, "{frames}");
        assert_eq!(springs.value(1, 1.0, 0.0), 1.0);
    }

    #[test]
    fn a_spring_with_a_large_target_also_comes_to_rest() {
        // Scroll positions and colour channels are in the hundreds. These
        // used to keep the interface redrawing for ever.
        for target in [158.0_f32, 255.0, 640.0, 4321.0] {
            let mut springs = Springs::default();
            springs.reset(1, 0.0);
            let frames = frames_to_rest(&mut springs, target);
            assert!(frames.is_some_and(|f| f < 600), "{target}: {frames:?}");
            assert_eq!(springs.value(1, target, 0.0), target);
        }
    }

    #[test]
    fn a_spring_never_overshoots() {
        let mut springs = Springs::default();
        springs.reset(1, 0.0);
        let mut highest = 0.0_f32;
        for _ in 0..600 {
            highest = highest.max(springs.value(1, 1.0, 1.0 / 240.0));
        }
        assert!(highest <= 1.0, "{highest}");
    }

    #[test]
    fn a_long_frame_does_not_make_a_spring_unstable() {
        let mut springs = Springs::default();
        springs.reset(1, 0.0);
        let after = springs.value(1, 1.0, 5.0);
        assert!((0.0..=1.0).contains(&after), "{after}");
    }

    #[test]
    fn retargeting_mid_move_keeps_the_position() {
        let mut springs = Springs::default();
        springs.reset(1, 0.0);
        let mut position = 0.0;
        for _ in 0..20 {
            position = springs.value(1, 1.0, 1.0 / 240.0);
        }
        // Turning round starts from where it is, with no jump.
        let turned = springs.value(1, 0.0, 1.0 / 240.0);
        assert!((turned - position).abs() < 0.05, "{position} then {turned}");
    }
}
