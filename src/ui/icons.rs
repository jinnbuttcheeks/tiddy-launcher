//! Tiddy's icons: one family, drawn as lines on a 24-unit grid with round
//! ends, so they stay sharp at any size and take any colour.

use eframe::egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Vec2};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Home,
    Library,
    Apps,
    Desktop,
    Optimize,
    Settings,
    Power,
    Search,
    Play,
    Pause,
    /// The song before.
    SongBack,
    /// The next song.
    SongNext,
    /// Tiddy Peek: a globe, for web references.
    Peek,
    /// A loudspeaker.
    Sound,
    /// A pulse: what the PC is busy with.
    Tasks,
    /// Two notes.
    Music,
    /// A speaker that is off.
    Muted,
    Microphone,
    Folder,
}

/// Points along an arc of a circle, angles in degrees clockwise from the
/// right (the screen's y grows downward).
fn arc(centre: (f32, f32), radius: f32, from: f32, to: f32) -> Vec<(f32, f32)> {
    let steps = (((to - from).abs() / 12.0).ceil() as usize).max(2);
    (0..=steps)
        .map(|step| {
            let angle = (from + (to - from) * step as f32 / steps as f32).to_radians();
            (
                centre.0 + radius * angle.cos(),
                centre.1 + radius * angle.sin(),
            )
        })
        .collect()
}

/// Draws `icon` centred on `centre`, `size` points across, in `colour`.
pub fn draw(painter: &Painter, icon: Icon, centre: Pos2, size: f32, colour: Color32) {
    let unit = size / 24.0;
    let at = |(x, y): (f32, f32)| centre + Vec2::new((x - 12.0) * unit, (y - 12.0) * unit);
    let stroke = Stroke::new((1.6 * unit).max(1.0), colour);
    let line = |points: &[(f32, f32)]| {
        painter.add(Shape::line(points.iter().copied().map(at).collect(), stroke));
    };
    let closed = |points: &[(f32, f32)]| {
        painter.add(Shape::closed_line(points.iter().copied().map(at).collect(), stroke));
    };
    let rect = |x: f32, y: f32, w: f32, h: f32, r: f32| {
        painter.rect_stroke(
            Rect::from_min_max(at((x, y)), at((x + w, y + h))),
            r * unit,
            stroke,
            StrokeKind::Middle,
        );
    };
    let circle = |x: f32, y: f32, r: f32| {
        painter.circle_stroke(at((x, y)), r * unit, stroke);
    };
    match icon {
        Icon::Home => closed(&[
            (4.0, 11.2),
            (12.0, 4.0),
            (20.0, 11.2),
            (20.0, 20.0),
            (14.8, 20.0),
            (14.8, 14.6),
            (9.2, 14.6),
            (9.2, 20.0),
            (4.0, 20.0),
        ]),
        Icon::Library => {
            rect(4.0, 4.0, 4.6, 16.0, 1.2);
            rect(10.6, 4.0, 4.6, 16.0, 1.2);
            line(&[(17.4, 6.0), (20.3, 6.8), (17.0, 19.4)]);
        }
        Icon::Apps => {
            for (x, y) in [(4.0, 4.0), (13.4, 4.0), (4.0, 13.4), (13.4, 13.4)] {
                rect(x, y, 6.6, 6.6, 1.8);
            }
        }
        Icon::Desktop => {
            rect(3.0, 4.5, 18.0, 12.0, 2.0);
            line(&[(9.0, 20.0), (15.0, 20.0)]);
            line(&[(12.0, 16.5), (12.0, 20.0)]);
        }
        Icon::Optimize => {
            line(&arc((12.0, 16.5), 7.5, 180.0, 360.0));
            line(&[(12.0, 16.5), (15.6, 11.3)]);
            line(&[(4.0, 20.0), (20.0, 20.0)]);
        }
        Icon::Settings => {
            line(&[(4.0, 7.0), (13.0, 7.0)]);
            line(&[(17.0, 7.0), (20.0, 7.0)]);
            line(&[(4.0, 17.0), (7.0, 17.0)]);
            line(&[(11.0, 17.0), (20.0, 17.0)]);
            circle(15.0, 7.0, 2.0);
            circle(9.0, 17.0, 2.0);
        }
        Icon::Power => {
            line(&[(12.0, 3.5), (12.0, 11.0)]);
            line(&arc((12.0, 12.6), 7.5, -52.0, 232.0));
        }
        Icon::Search => {
            circle(11.0, 11.0, 6.0);
            line(&[(15.6, 15.6), (20.0, 20.0)]);
        }
        Icon::Play => {
            painter.add(Shape::convex_polygon(
                [(8.0, 5.2), (8.0, 18.8), (19.0, 12.0)].into_iter().map(at).collect(),
                colour,
                Stroke::NONE,
            ));
        }
        Icon::Pause => {
            line(&[(9.0, 6.0), (9.0, 18.0)]);
            line(&[(15.0, 6.0), (15.0, 18.0)]);
        }
        Icon::SongBack => {
            line(&[(6.5, 6.0), (6.5, 18.0)]);
            closed(&[(18.0, 6.5), (18.0, 17.5), (10.0, 12.0)]);
        }
        Icon::SongNext => {
            line(&[(17.5, 6.0), (17.5, 18.0)]);
            closed(&[(6.0, 6.5), (6.0, 17.5), (14.0, 12.0)]);
        }
        Icon::Peek => {
            // The outline, one meridian as an ellipse, and the equator.
            circle(12.0, 12.0, 8.0);
            let meridian: Vec<(f32, f32)> = arc((0.0, 0.0), 1.0, 0.0, 360.0)
                .into_iter()
                .map(|(x, y)| (12.0 + x * 3.6, 12.0 + y * 8.0))
                .collect();
            closed(&meridian);
            line(&[(4.0, 12.0), (20.0, 12.0)]);
        }
        Icon::Sound => {
            closed(&[(4.0, 9.8), (7.6, 9.8), (12.4, 5.6), (12.4, 18.4), (7.6, 14.2), (4.0, 14.2)]);
            line(&arc((12.4, 12.0), 4.2, -45.0, 45.0));
            line(&arc((12.4, 12.0), 7.8, -45.0, 45.0));
        }
        Icon::Tasks => line(&[
            (3.0, 12.6),
            (7.4, 12.6),
            (10.0, 5.4),
            (14.0, 19.0),
            (16.6, 12.6),
            (21.0, 12.6),
        ]),
        Icon::Music => {
            circle(7.2, 17.2, 2.6);
            circle(16.8, 15.2, 2.6);
            line(&[(9.8, 17.2), (9.8, 6.6), (19.4, 4.6), (19.4, 15.2)]);
            line(&[(9.8, 10.2), (19.4, 8.2)]);
        }
        Icon::Muted => {
            closed(&[(4.0, 9.8), (7.6, 9.8), (12.4, 5.6), (12.4, 18.4), (7.6, 14.2), (4.0, 14.2)]);
            line(&[(16.0, 9.6), (20.8, 14.4)]);
            line(&[(20.8, 9.6), (16.0, 14.4)]);
        }
        Icon::Microphone => {
            let mut body = arc((12.0, 7.0), 3.0, 180.0, 360.0);
            body.extend(arc((12.0, 11.4), 3.0, 0.0, 180.0));
            closed(&body);
            line(&arc((12.0, 11.4), 6.2, 0.0, 180.0));
            line(&[(12.0, 17.6), (12.0, 20.6)]);
        }
        Icon::Folder => closed(&[
            (4.0, 6.0),
            (9.6, 6.0),
            (11.6, 8.4),
            (20.0, 8.4),
            (20.0, 18.6),
            (4.0, 18.6),
        ]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_arc_starts_and_ends_where_asked_and_stays_on_its_circle() {
        let points = arc((12.0, 16.5), 7.5, 180.0, 360.0);
        let (first, last) = (points[0], points[points.len() - 1]);
        assert!((first.0 - 4.5).abs() < 0.01 && (first.1 - 16.5).abs() < 0.01);
        assert!((last.0 - 19.5).abs() < 0.01 && (last.1 - 16.5).abs() < 0.01);
        for (x, y) in points {
            let distance = ((x - 12.0).powi(2) + (y - 16.5).powi(2)).sqrt();
            assert!((distance - 7.5).abs() < 0.01);
        }
    }
}
