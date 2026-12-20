//! The shapes a glass capsule is drawn with that egui has no ready shape
//! for: a shadow that lies only outside the capsule, and a sheen that fades
//! down over its body without passing its rounded corners.
//!
//! Both are meshes built on the capsule's rounded outline, sampled as a
//! polygon. The maths is kept apart from the painting so it can be tested.

use eframe::egui::epaint::Mesh;
use eframe::egui::{Color32, CornerRadius, Pos2, Rect, Vec2};

use crate::ui::theme::Glass;

/// The angle between neighbouring points on a corner's arc, in degrees.
/// Six degrees keeps the chords well under a tenth of a point from the true
/// curve at the capsule's radius, so the outline reads as smooth.
pub const ARC_STEP_DEGREES: f32 = 6.0;

/// How many points each corner's arc is sampled with, both ends included.
pub fn points_per_corner(step_degrees: f32) -> usize {
    (90.0 / step_degrees).ceil().max(1.0) as usize + 1
}

/// The outline of `rect` with its corners rounded by `radii`, as points
/// going clockwise on the screen (y down) from the top of the left side.
///
/// `radii` is `[top left, top right, bottom right, bottom left]`. Each
/// radius is held to half the shorter side. Every corner gets the same
/// number of points, [`points_per_corner`], even one with no radius, so two
/// outlines with the same step pair up point for point: the shadow's rings
/// rely on that.
pub fn rounded_outline(rect: Rect, radii: [f32; 4], step_degrees: f32) -> Vec<Pos2> {
    let limit = rect.width().min(rect.height()) / 2.0;
    let [nw, ne, se, sw] = radii.map(|radius| radius.clamp(0.0, limit.max(0.0)));
    // Each corner: its arc's centre, its radius and the angle it starts at,
    // with angles measured on the screen, where y grows downward.
    let corners = [
        (Pos2::new(rect.left() + nw, rect.top() + nw), nw, 180.0_f32),
        (Pos2::new(rect.right() - ne, rect.top() + ne), ne, 270.0),
        (Pos2::new(rect.right() - se, rect.bottom() - se), se, 0.0),
        (Pos2::new(rect.left() + sw, rect.bottom() - sw), sw, 90.0),
    ];
    let count = points_per_corner(step_degrees);
    let segments = (count - 1) as f32;
    let mut points = Vec::with_capacity(count * 4);
    for (centre, radius, start) in corners {
        for i in 0..count {
            let angle = (start + 90.0 * i as f32 / segments).to_radians();
            points.push(centre + Vec2::new(angle.cos(), angle.sin()) * radius);
        }
    }
    points
}

/// The four radii of `corners`, in the order [`rounded_outline`] takes.
pub fn radii(corners: CornerRadius) -> [f32; 4] {
    [corners.nw, corners.ne, corners.se, corners.sw].map(f32::from)
}

/// The shadow round a capsule in `rect` with `corners`, `amount` of the way
/// out of its resting sliver (0 to 1).
///
/// It is a band of triangles between the capsule's own outline and a larger
/// outline grown by the spread and moved down by the drop, with a middle
/// ring between them: full strength at the capsule's edge, the middle
/// ring's share at the middle, nothing at the outer edge. The band starts
/// at the capsule's edge, so the see-through body has no darkness under it.
/// Spread, drop and strength all scale with `amount`, so at rest there is
/// none.
pub fn shadow(rect: Rect, corners: CornerRadius, glass: &Glass, amount: f32) -> Mesh {
    let amount = amount.clamp(0.0, 1.0);
    let radii = radii(corners);
    let colour = glass.shadow.gamma_multiply(amount);
    let ring = |out: f32| {
        let spread = glass.shadow_spread * amount * out;
        let drop = glass.shadow_drop * amount * out;
        rounded_outline(
            rect.expand(spread).translate(Vec2::new(0.0, drop)),
            radii.map(|radius| radius + spread),
            ARC_STEP_DEGREES,
        )
    };
    let rings = [
        (ring(0.0), colour),
        (
            ring(glass.shadow_middle_at),
            colour.gamma_multiply(glass.shadow_middle_strength),
        ),
        (ring(1.0), Color32::TRANSPARENT),
    ];
    band(&rings)
}

/// A mesh joining each ring of points to the next with a strip of
/// triangles, each ring's points in its own colour. Every ring must have
/// as many points as the first, and the strips close round on themselves.
fn band(rings: &[(Vec<Pos2>, Color32)]) -> Mesh {
    let mut mesh = Mesh::default();
    let count = rings.first().map_or(0, |(points, _)| points.len());
    for (points, colour) in rings {
        for point in points {
            mesh.colored_vertex(*point, *colour);
        }
    }
    let count_u32 = count as u32;
    for strip in 0..rings.len().saturating_sub(1) as u32 {
        let inner = strip * count_u32;
        let outer = inner + count_u32;
        for i in 0..count_u32 {
            let next = (i + 1) % count_u32;
            mesh.add_triangle(inner + i, inner + next, outer + i);
            mesh.add_triangle(inner + next, outer + next, outer + i);
        }
    }
    mesh
}

/// The sheen over a capsule's body in `rect` with `corners`: a veil from
/// `top` at the top edge to `bottom` at the bottom edge.
///
/// It is a fan of triangles from the centre to the capsule's own rounded
/// outline, so it fills exactly the capsule's shape and nothing shows past
/// its corners. Each point's colour is set by its height, and since the
/// colours run straight from top to bottom, the triangles between them
/// carry the same straight fade.
pub fn sheen(rect: Rect, corners: CornerRadius, top: Color32, bottom: Color32) -> Mesh {
    let outline = rounded_outline(rect, radii(corners), ARC_STEP_DEGREES);
    let colour_at = |y: f32| {
        let t = if rect.height() > 0.0 {
            ((y - rect.top()) / rect.height()).clamp(0.0, 1.0)
        } else {
            0.0
        };
        mix(top, bottom, t)
    };
    let mut mesh = Mesh::default();
    mesh.colored_vertex(rect.center(), colour_at(rect.center().y));
    for point in &outline {
        mesh.colored_vertex(*point, colour_at(point.y));
    }
    let count = outline.len() as u32;
    for i in 0..count {
        mesh.add_triangle(0, 1 + i, 1 + (i + 1) % count);
    }
    mesh
}

/// `from` moved `t` of the way to `to`, channel by channel. Both are
/// premultiplied, so this is a fair blend of two veils.
fn mix(from: Color32, to: Color32, t: f32) -> Color32 {
    let channel = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * t).round() as u8;
    Color32::from_rgba_premultiplied(
        channel(from.r(), to.r()),
        channel(from.g(), to.g()),
        channel(from.b(), to.b()),
        channel(from.a(), to.a()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn capsule() -> Rect {
        Rect::from_min_size(Pos2::new(24.0, 8.0), Vec2::new(860.0, 600.0))
    }

    /// Whether `point` is inside, or on, the rounded rectangle `rect` with
    /// every corner of `radius`, give or take `slack`.
    fn inside(point: Pos2, rect: Rect, radius: f32, slack: f32) -> bool {
        let inner = rect.shrink(radius);
        let nearest = Pos2::new(
            point.x.clamp(inner.left(), inner.right()),
            point.y.clamp(inner.top(), inner.bottom()),
        );
        point.distance(nearest) <= radius + slack
    }

    #[test]
    fn six_degrees_gives_sixteen_points_a_corner() {
        assert_eq!(points_per_corner(ARC_STEP_DEGREES), 16);
        assert_eq!(
            rounded_outline(capsule(), [30.0; 4], ARC_STEP_DEGREES).len(),
            64
        );
    }

    #[test]
    fn every_point_lies_on_its_corners_arc() {
        let rect = capsule();
        let radius = 30.0;
        let points = rounded_outline(rect, [radius; 4], ARC_STEP_DEGREES);
        let centres = [
            Pos2::new(rect.left() + radius, rect.top() + radius),
            Pos2::new(rect.right() - radius, rect.top() + radius),
            Pos2::new(rect.right() - radius, rect.bottom() - radius),
            Pos2::new(rect.left() + radius, rect.bottom() - radius),
        ];
        for (corner, arc) in points.chunks(16).enumerate() {
            for point in arc {
                assert!((point.distance(centres[corner]) - radius).abs() < 1e-3);
            }
        }
        // Each arc runs a quarter turn: the top left one from the left
        // side to the top edge, and so round.
        assert!((points[0] - Pos2::new(rect.left(), rect.top() + radius)).length() < 1e-3);
        assert!((points[15] - Pos2::new(rect.left() + radius, rect.top())).length() < 1e-3);
        assert!((points[16] - Pos2::new(rect.right() - radius, rect.top())).length() < 1e-3);
        assert!((points[31] - Pos2::new(rect.right(), rect.top() + radius)).length() < 1e-3);
        assert!((points[47] - Pos2::new(rect.right() - radius, rect.bottom())).length() < 1e-3);
        assert!((points[63] - Pos2::new(rect.left(), rect.bottom() - radius)).length() < 1e-3);
    }

    #[test]
    fn a_radius_too_large_for_the_rect_is_held_to_half_its_height() {
        let pill = Rect::from_min_size(Pos2::ZERO, Vec2::new(236.0, 36.0));
        let points = rounded_outline(pill, [100.0; 4], ARC_STEP_DEGREES);
        for point in &points {
            assert!(pill.expand(1e-3).contains(*point));
        }
        // The left end is a half circle of radius 18.
        assert!((points[0] - Pos2::new(0.0, 18.0)).length() < 1e-3);
        assert!((points[15] - Pos2::new(18.0, 0.0)).length() < 1e-3);
    }

    #[test]
    fn the_shadow_starts_at_the_edge_and_encloses_the_capsule() {
        let glass = Glass::DARK;
        let rect = capsule();
        let corners = CornerRadius::same(30);
        let mesh = shadow(rect, corners, &glass, 1.0);
        let n = 64;
        // Three rings of points, two strips of two triangles a point.
        assert_eq!(mesh.vertices.len(), 3 * n);
        assert_eq!(mesh.indices.len(), 3 * 4 * n);
        let (inner, rest) = mesh.vertices.split_at(n);
        let (middle, outer) = rest.split_at(n);
        // The inner ring is the capsule's own outline, at full strength.
        for vertex in inner {
            assert!(inside(vertex.pos, rect, 30.0, 1e-3));
            assert!(!inside(vertex.pos, rect, 30.0, -1e-3));
            assert_eq!(vertex.color, glass.shadow);
        }
        // The outer ring is grown by the spread and moved down by the drop,
        // and every point of the capsule's outline lies inside it.
        let spread = glass.shadow_spread;
        let outer_rect = rect
            .expand(spread)
            .translate(Vec2::new(0.0, glass.shadow_drop));
        for vertex in outer {
            assert!(inside(vertex.pos, outer_rect, 30.0 + spread, 1e-3));
            assert_eq!(vertex.color, Color32::TRANSPARENT);
        }
        for vertex in inner {
            assert!(inside(vertex.pos, outer_rect, 30.0 + spread, -1.0));
        }
        // The middle ring is fainter than the edge and more than nothing.
        for vertex in middle {
            assert!(vertex.color.a() < glass.shadow.a() && vertex.color.a() > 0);
        }
        // Above the capsule the shadow reaches spread less drop, below it
        // spread and drop together.
        let top = outer.iter().map(|v| v.pos.y).fold(f32::MAX, f32::min);
        let bottom = outer.iter().map(|v| v.pos.y).fold(f32::MIN, f32::max);
        assert!((rect.top() - top - (spread - glass.shadow_drop)).abs() < 1e-3);
        assert!((bottom - rect.bottom() - (spread + glass.shadow_drop)).abs() < 1e-3);
    }

    #[test]
    fn at_rest_there_is_no_shadow() {
        let mesh = shadow(capsule(), CornerRadius::same(30), &Glass::DARK, 0.0);
        assert!(mesh.vertices.iter().all(|vertex| vertex.color.a() == 0));
    }

    #[test]
    fn the_sheen_fills_the_capsule_and_fades_down() {
        let glass = Glass::DARK;
        let rect = capsule();
        let mesh = sheen(
            rect,
            CornerRadius::same(30),
            glass.sheen_top,
            glass.sheen_bottom,
        );
        // The centre, then the outline; one triangle a point of the outline.
        assert_eq!(mesh.vertices.len(), 1 + 64);
        assert_eq!(mesh.indices.len(), 3 * 64);
        for vertex in &mesh.vertices {
            assert!(inside(vertex.pos, rect, 30.0, 1e-3));
        }
        let top = mesh
            .vertices
            .iter()
            .min_by(|a, b| a.pos.y.total_cmp(&b.pos.y))
            .unwrap();
        let bottom = mesh
            .vertices
            .iter()
            .max_by(|a, b| a.pos.y.total_cmp(&b.pos.y))
            .unwrap();
        assert_eq!(top.color, glass.sheen_top);
        assert_eq!(bottom.color, glass.sheen_bottom);
    }
}
