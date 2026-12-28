//! Drawing for the panel's tabs.
//!
//! Sizes are in points. The panel is small, so everything is laid out for a
//! 760 by 600 window rather than scaled to the display.

use std::collections::HashSet;
use std::path::Path;

use eframe::egui::{Align2, Color32, Painter, Pos2, Rect, Stroke, StrokeKind, Ui, Vec2};

use super::hit::{Hit, Target};
use crate::content::Content;
use crate::images::Images;
use crate::model::{App, Game};
use crate::ui::icons::{self, Icon};
use crate::ui::grid::Grid;
use crate::ui::optimize::{Entry, OptimizeAction, OptimizeState};
use crate::ui::screens::{
    GridState, LibraryItem, PowerEntry, PowerState, library_item, library_len,
};
use crate::ui::widgets::{self as w, Springs, Weight};

/// Fill of tiles and fields, one tone step up from the ground.
/// It is a thin veil of white, not a solid grey, so the panel's colour
/// shows through it.
pub const TILE: Color32 = Color32::from_rgba_premultiplied(20, 20, 20, 20);
pub const INK: Color32 = Color32::WHITE;
pub const MUTED: Color32 = Color32::from_rgb(180, 180, 180);
/// Space between the panel's edge and its contents.
pub const PAD: f32 = 28.0;
const RADIUS: f32 = 12.0;

/// Which row of the Home tab has the focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zone {
    Games,
    Apps,
}

/// Where the focus is on the Home tab. Each row remembers its own position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HomeFocus {
    pub zone: Zone,
    pub game: usize,
    pub app: usize,
}

impl Default for HomeFocus {
    fn default() -> Self {
        Self {
            zone: Zone::Games,
            game: 0,
            app: 0,
        }
    }
}

/// A search result: a position in the full list of games or of apps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Found {
    Game(usize),
    App(usize),
    /// A place in the list of commands found.
    Command(usize),
}

/// What every tab needs to draw itself.
#[derive(Clone, Copy)]
pub struct Frame<'a> {
    pub ui: &'a Ui,
    /// The area for the tab's contents, between the header and the tab row.
    pub area: Rect,
    /// Opacity of everything drawn, 0 to 1.
    pub alpha: f32,
    /// How far the panel's contents have come in, 0 to 1. The Home tab
    /// brings its sections in one after another as this rises.
    pub enter: f32,
    /// Opacity from switching tab, 0 to 1, already included in `alpha`.
    pub fade: f32,
    /// Seconds since the last frame.
    pub dt: f32,
    /// Folder where extracted app icons are cached.
    pub icon_cache: &'a Path,
    /// The look in use.
    pub theme: crate::ui::theme::Theme,
    /// The colour the focused game lends, or the look's own accent.
    pub accent: Color32,
}

impl Frame<'_> {
    pub(super) fn c(&self, color: Color32) -> Color32 {
        color.gamma_multiply(self.alpha)
    }

    /// A painter that cannot draw outside the tab's area.
    pub(super) fn clipped(&self) -> Painter {
        self.ui.painter().with_clip_rect(self.area.expand(6.0))
    }
}

/// The area for a tab's contents inside `panel`.
pub fn content_area(panel: Rect) -> Rect {
    use crate::ui::theme::size;
    Rect::from_min_max(
        Pos2::new(panel.left() + size::RAIL + size::PAD, panel.top() + size::HEADER + 8.0),
        Pos2::new(panel.right() - size::PAD, panel.bottom() - FOOTER - 8.0),
    )
}

pub(super) fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    // Colours are stored with alpha already multiplied in, so mixing the
    // stored channels blends translucent colours correctly.
    Color32::from_rgba_premultiplied(
        mix(a.r(), b.r()),
        mix(a.g(), b.g()),
        mix(a.b(), b.b()),
        mix(a.a(), b.a()),
    )
}

/// Turns a picture's average colour into a colour for tinting the panel:
/// the same hue, richer, and held to a middling brightness so the result is
/// neither muddy nor glaring behind white text.
pub fn ambient(average: [u8; 3]) -> Color32 {
    let [r, g, b] = average.map(|c| f32::from(c) / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    if max - min < 0.04 {
        // A grey picture gives a neutral lift, not an invented colour.
        return Color32::from_gray(70);
    }
    // Stretch the colour away from grey, then set its brightness.
    let boost = (0.62 / (max - min)).min(2.6);
    let mid = (max + min) / 2.0;
    let stretch = |c: f32| (mid + (c - mid) * boost).clamp(0.0, 1.0);
    let (r, g, b) = (stretch(r), stretch(g), stretch(b));
    let brightness = r.max(g).max(b).max(0.001);
    let scale = 0.62 / brightness;
    let channel = |c: f32| ((c * scale).clamp(0.0, 1.0) * 255.0).round() as u8;
    Color32::from_rgb(channel(r), channel(g), channel(b))
}

/// The capsule itself, in `rect` with `corners`.
///
/// A solid look draws its ground with a hairline edge that comes in as the
/// panel opens (`open`, 0 to 1). Glass draws, round the capsule, a shadow
/// that grows with `amount` (how far the capsule has come out of its resting
/// sliver, 0 to 1); then the tinted body, at the owner's `strength` when
/// `blurred` says the blur is showing behind it; then a sheen fading down
/// over it, a rim, a light across the top that follows the top corners,
/// and a shaded foot.
#[allow(clippy::too_many_arguments)]
pub fn backdrop(
    painter: &Painter,
    rect: Rect,
    corners: eframe::egui::CornerRadius,
    theme: &crate::ui::theme::Theme,
    strength: crate::ui::theme::GlassStrength,
    open: f32,
    amount: f32,
    blurred: bool,
) {
    let Some(glass) = theme.glass else {
        painter.rect_filled(rect, corners, theme.ground);
        if open > 0.05 {
            painter.rect_stroke(
                rect,
                corners,
                Stroke::new(1.0, theme.line.gamma_multiply(open)),
                StrokeKind::Inside,
            );
        }
        return;
    };
    if amount > 0.0 {
        // The shadow lies only outside the capsule: the body is see-through,
        // and darkness under it would make it read as a solid dark panel.
        painter.add(eframe::egui::Shape::mesh(super::glass::shadow(
            rect, corners, &glass, amount,
        )));
    }
    painter.rect_filled(rect, corners, glass.body_color(blurred, strength));
    if amount <= 0.0 {
        return;
    }
    glass_light(painter, rect, corners, &glass, amount);
}

/// The light on a glass body: a sheen fading down over it, a rim, a light
/// across the top that follows the top corners, and a shaded foot. The
/// capsule and the menus that open over it share it, so both read as the
/// same glass. `amount` scales every part, 0 to 1.
pub fn glass_light(
    painter: &Painter,
    rect: Rect,
    corners: eframe::egui::CornerRadius,
    glass: &crate::ui::theme::Glass,
    amount: f32,
) {
    painter.add(eframe::egui::Shape::mesh(super::glass::sheen(
        rect,
        corners,
        glass.sheen_top.gamma_multiply(amount),
        glass.sheen_bottom.gamma_multiply(amount),
    )));
    painter.rect_stroke(
        rect,
        corners,
        Stroke::new(glass.hairline, glass.rim.gamma_multiply(amount)),
        StrokeKind::Inside,
    );
    // The top light is the capsule's own outline, cut into bands down the
    // top corners, each fainter than the one above, so it follows the curve
    // and fades out by one corner radius down.
    let top_reach = f32::from(corners.nw.max(corners.ne));
    let mut band_top = rect.top();
    for (depth, colour) in glass.top_light {
        let band_bottom = rect.top() + top_reach * depth;
        painter
            .with_clip_rect(Rect::from_min_max(
                Pos2::new(rect.left(), band_top),
                Pos2::new(rect.right(), band_bottom),
            ))
            .rect_stroke(
                rect,
                corners,
                Stroke::new(glass.hairline, colour.gamma_multiply(amount)),
                StrokeKind::Inside,
            );
        band_top = band_bottom;
    }
    // The foot runs just inside the rim, so the two do not cancel out, and
    // is cut off one corner radius up.
    let inset = |radius: u8| (f32::from(radius) - glass.hairline).max(0.0).round() as u8;
    let foot_corners = eframe::egui::CornerRadius {
        nw: inset(corners.nw),
        ne: inset(corners.ne),
        sw: inset(corners.sw),
        se: inset(corners.se),
    };
    let bottom_reach = f32::from(corners.sw.max(corners.se));
    painter
        .with_clip_rect(Rect::from_min_max(
            Pos2::new(rect.left(), rect.bottom() - bottom_reach),
            rect.max,
        ))
        .rect_stroke(
            rect.shrink(glass.hairline),
            foot_corners,
            Stroke::new(glass.hairline, glass.foot.gamma_multiply(amount)),
            StrokeKind::Inside,
        );
}

/// The ring, in the accent, round the tile in focus. `strength` is how far
/// the focus has arrived, 0 to 1.
fn focus_frame(painter: &Painter, frame: &Frame<'_>, rect: Rect, strength: f32) {
    use crate::ui::theme::{radius, size};
    if strength > 0.01 {
        painter.rect_stroke(
            rect.expand(size::FOCUS_RING_GAP),
            radius::TILE + size::FOCUS_RING_GAP,
            Stroke::new(
                size::FOCUS_RING,
                frame.c(frame.accent).gamma_multiply(strength),
            ),
            StrokeKind::Inside,
        );
    }
}

/// Corner radius of a row in a list.
pub(super) const ROW_RADIUS: f32 = crate::ui::theme::radius::ROW;

/// The thin outline, in the accent, of the row in focus. `strength` is how
/// far the focus has arrived, 0 to 1.
pub(super) fn row_edge(painter: &Painter, frame: &Frame<'_>, rect: Rect, strength: f32) {
    if strength > 0.01 {
        painter.rect_stroke(
            rect,
            ROW_RADIUS,
            Stroke::new(1.0, frame.c(frame.accent).gamma_multiply(0.42 * strength)),
            StrokeKind::Inside,
        );
    }
}

/// The line above a grid or a list, which says how many there are.
fn label(painter: &Painter, frame: &Frame<'_>, pos: Pos2, text: &str) {
    w::text(
        painter,
        pos,
        Align2::LEFT_CENTER,
        text,
        w::font(crate::ui::theme::type_size::NOTE, Weight::Semibold),
        frame.c(frame.theme.mid),
    );
}

/// A tile's name under it, brighter as the focus arrives (`f`, 0 to 1).
fn tile_name(painter: &Painter, frame: &Frame<'_>, base: Rect, name: &str, f: f32) {
    w::text_elided(
        painter,
        Pos2::new(base.left(), base.bottom() + 13.0),
        base.width(),
        name,
        w::font(crate::ui::theme::type_size::TILE, Weight::Regular),
        frame.c(lerp_color(frame.theme.mid, frame.theme.ink, f)),
    );
}

/// Dims a tile's picture under a veil and says why on it.
fn dimmed(painter: &Painter, frame: &Frame<'_>, rect: Rect, note: &str) {
    use crate::ui::theme::{radius, type_size};
    painter.rect_filled(rect, radius::TILE, frame.c(frame.theme.dim));
    w::text(
        painter,
        rect.center(),
        Align2::CENTER_CENTER,
        note,
        w::font(type_size::NOTE, Weight::Semibold),
        frame.c(frame.theme.ink),
    );
}

/// The tile that adds a game or an app: a plus on a bare tile.
fn add_tile(painter: &Painter, frame: &Frame<'_>, rect: Rect, f: f32) {
    use crate::ui::theme::{radius, type_size};
    painter.rect_filled(rect, radius::TILE, frame.c(frame.theme.tile));
    w::text(
        painter,
        rect.center(),
        Align2::CENTER_CENTER,
        "+",
        w::font(
            (rect.width() * type_size::ADD_SHARE).round(),
            Weight::Regular,
        ),
        frame.c(lerp_color(frame.theme.mid, frame.theme.ink, f)),
    );
}

/// The dot in a tile's top right corner that marks it as kept on Home.
fn pin_dot(painter: &Painter, frame: &Frame<'_>, rect: Rect, size: f32, inset: f32) {
    painter.circle_filled(
        rect.right_top() + Vec2::new(-inset, inset),
        size,
        frame.c(frame.theme.ink),
    );
}

/// A small "Admin" tag in the top-left corner of `rect`, marking a game or
/// an app that starts with administrator rights. `text` is the size of its
/// letters.
pub(super) fn admin_tag(painter: &Painter, frame: &Frame<'_>, rect: Rect, inset: f32, text: f32) {
    let galley = painter.layout_no_wrap(
        "ADMIN".to_owned(),
        w::font(text, Weight::Semibold),
        frame.c(INK),
    );
    let pad = Vec2::new(text * 0.5, text * 0.2);
    let tag = Rect::from_min_size(
        rect.left_top() + Vec2::splat(inset),
        galley.size() + pad * 2.0,
    );
    painter.rect_filled(tag, text * 0.4, frame.c(Color32::from_black_alpha(200)));
    painter.rect_stroke(
        tag,
        text * 0.4,
        Stroke::new(1.0, frame.c(INK).gamma_multiply(0.55)),
        StrokeKind::Inside,
    );
    painter.galley(tag.min + pad, galley, frame.c(INK));
}

/// Up to two capital letters standing in for a missing cover.
fn initials(name: &str) -> String {
    name.split_whitespace()
        .filter_map(|word| word.chars().find(|c| c.is_alphanumeric()))
        .take(2)
        .flat_map(char::to_uppercase)
        .collect()
}

/// Draws a game's cover, or its initials on a tile when there is none.
pub(super) fn cover(
    painter: &Painter,
    frame: &Frame<'_>,
    images: &mut Images,
    game: &Game,
    rect: Rect,
    brightness: f32,
) {
    use crate::ui::theme::{radius, type_size};
    let tint = frame.c(Color32::from_gray((brightness * 255.0) as u8));
    // A small cover gets a small corner, so a thumbnail is not a blob.
    let radius = radius::TILE.min(rect.width() * radius::TILE_SHARE);
    match game
        .cover
        .as_deref()
        .and_then(|path| images.get(frame.ui.ctx(), path, 480))
    {
        Some(texture) => w::image_fill(painter, &texture, rect, radius, tint),
        None => {
            painter.rect_filled(rect, radius, frame.c(frame.theme.tile));
            // A game that came from the Apps list has no cover: its icon
            // stands in.
            if let crate::model::LaunchSpec::Open { target } = &game.launch
                && let Some(texture) = images.icon(frame.ui.ctx(), target, frame.icon_cache)
            {
                let icon = Rect::from_center_size(rect.center(), Vec2::splat(rect.width() * 0.5));
                w::image_fill(painter, &texture, icon, 0.0, tint);
                return;
            }
            w::text(
                painter,
                rect.center(),
                Align2::CENTER_CENTER,
                &initials(&game.name),
                w::font(rect.width() * type_size::INITIALS_SHARE, Weight::Bold),
                frame.c(frame.theme.mid),
            );
        }
    }
}

/// Draws an app's icon on a tile.
fn app_tile(painter: &Painter, frame: &Frame<'_>, images: &mut Images, app: &App, rect: Rect) {
    use crate::ui::theme::{radius, size};
    painter.rect_filled(rect, radius::TILE, frame.c(frame.theme.tile));
    if let Some(texture) = images.icon(frame.ui.ctx(), &app.shortcut, frame.icon_cache) {
        let icon = Rect::from_center_size(
            rect.center(),
            Vec2::splat(rect.width() * size::APP_TILE_ICON),
        );
        w::image_fill(painter, &texture, icon, 0.0, frame.c(Color32::WHITE));
    }
}

/// Height of the strip along the bottom of the panel that says what is
/// focused and what the keys do.
pub const FOOTER: f32 = 46.0;

/// The strip along the bottom of a screen, `strip`, under a hairline. On
/// the left, a message from the launcher, or else `title`. On the right,
/// what the keys do: `hints` is the keys and their actions, written as
/// `Key  Action` and separated by a middle dot.
pub fn footer(
    painter: &Painter,
    strip: Rect,
    line: Color32,
    alpha: f32,
    title: Option<&str>,
    message: Option<&str>,
    hints: &str,
) {
    let edge = crate::ui::theme::size::PAD;
    painter.line_segment(
        [strip.left_top(), strip.right_top()],
        Stroke::new(1.0, line.gamma_multiply(alpha)),
    );
    let y = strip.center().y;
    let (words, hints) = match message {
        Some(message) => (Some(message), ""),
        None => (title, hints),
    };
    let layout = |text: &str, size: f32, weight: Weight, ink: Color32| {
        painter.layout_no_wrap(text.to_owned(), w::font(size, weight), ink.gamma_multiply(alpha))
    };

    // Each hint as its key and its action, laid out but not yet drawn, so
    // that only what fits beside the words is.
    let laid: Vec<_> = hints
        .split("\u{b7}")
        .map(str::trim)
        .filter(|hint| !hint.is_empty())
        .map(|hint| {
            let (key, action) = hint.split_once("  ").unwrap_or(("", hint));
            let key = (!key.is_empty()).then(|| layout(key, 11.5, Weight::Semibold, INK));
            (key, layout(action.trim(), 12.5, Weight::Regular, MUTED))
        })
        .collect();
    let widths: Vec<f32> = laid
        .iter()
        .map(|(key, action)| {
            action.size().x + key.as_ref().map_or(0.0, |key| key.size().x + 2.0 * KEY_PAD + 7.0)
        })
        .collect();
    let room = strip.width() - 2.0 * edge;
    let said = words.map_or(0.0, |words| layout(words, 14.0, Weight::Semibold, INK).size().x + HINT_GAP);
    let shown = hints_that_fit(&widths, room - said.min(room * 0.45));

    let mut right = strip.right() - edge;
    for ((key, action), _) in laid.into_iter().zip(shown).rev().filter(|(_, shown)| *shown) {
        let left = right - action.size().x;
        painter.galley(Pos2::new(left, y - action.size().y / 2.0), action, MUTED);
        right = left;
        if let Some(key) = key {
            let at = Pos2::new(right - 7.0 - KEY_PAD - key.size().x, y - key.size().y / 2.0);
            let cap = Rect::from_min_size(at, key.size()).expand2(Vec2::new(KEY_PAD, 3.0));
            painter.galley(at, key, INK);
            painter.rect_stroke(
                cap,
                6.0,
                Stroke::new(1.0, MUTED.gamma_multiply(alpha * 0.55)),
                StrokeKind::Inside,
            );
            right = cap.left();
        }
        right -= HINT_GAP;
    }

    let Some(words) = words else { return };
    w::text_elided(
        painter,
        Pos2::new(strip.left() + edge, y),
        (right - strip.left() - edge).max(60.0),
        words,
        w::font(14.0, Weight::Semibold),
        INK.gamma_multiply(alpha),
    );
}

/// The space between two hints of the footer, and between them and the
/// words on the left.
const HINT_GAP: f32 = 16.0;

/// The space left and right of a key's name inside its cap.
const KEY_PAD: f32 = 6.0;

/// Which of the hints, `widths` wide, are shown in `room`. The first (what
/// the item does) and the last (how to leave) matter most, so those between
/// go first, the later ones before the earlier.
fn hints_that_fit(widths: &[f32], room: f32) -> Vec<bool> {
    let mut shown = vec![true; widths.len()];
    let mut needed = widths.iter().sum::<f32>() + HINT_GAP * widths.len().saturating_sub(1) as f32;
    let between = (1..widths.len().saturating_sub(1)).rev();
    for index in between.chain([0]) {
        if needed <= room || widths.len() < 2 {
            break;
        }
        shown[index] = false;
        needed -= widths[index] + HINT_GAP;
    }
    shown
}

/// How many search results are shown.
pub const MAX_RESULTS: usize = 7;

#[allow(clippy::too_many_arguments)]
pub(super) fn search_results(
    frame: &Frame<'_>,
    painter: &Painter,
    content: &Content,
    top: f32,
    results: &[Found],
    commands: &[crate::commands::Row],
    confirming: bool,
    result_focus: usize,
    images: &mut Images,
    springs: &mut Springs,
    hits: &mut Vec<Hit>,
) {
    if results.is_empty() {
        w::text(
            painter,
            Pos2::new(frame.area.left() + 18.0, top + 26.0),
            Align2::LEFT_CENTER,
            "Nothing matches. Type ? to see what you can do.",
            w::font(15.0, Weight::Regular),
            frame.c(MUTED),
        );
        return;
    }
    let row_h = 54.0;
    for (index, found) in results.iter().take(MAX_RESULTS).enumerate() {
        let focused = index == result_focus;
        let f = springs.value(
            w::key("result", index),
            if focused { 1.0 } else { 0.0 },
            frame.dt,
        );
        let row = Rect::from_min_size(
            Pos2::new(frame.area.left(), top + index as f32 * (row_h + 6.0)),
            Vec2::new(frame.area.width(), row_h),
        );
        painter.rect_filled(
            row,
            RADIUS,
            frame.c(lerp_color(frame.theme.ground, frame.theme.selected, f)),
        );
        row_edge(painter, frame, row, f);
        let thumb = Rect::from_center_size(
            Pos2::new(row.left() + 34.0, row.center().y),
            Vec2::splat(40.0),
        );
        let (name, kind) = match *found {
            Found::Game(i) => match content.all_games.get(i) {
                Some(game) => {
                    cover(
                        painter,
                        frame,
                        images,
                        game,
                        thumb.shrink2(Vec2::new(6.0, 0.0)),
                        1.0,
                    );
                    (game.name.as_str(), "Game")
                }
                None => continue,
            },
            Found::App(i) => match content.all_apps.get(i) {
                Some(app) => {
                    if let Some(texture) =
                        images.icon(frame.ui.ctx(), &app.shortcut, frame.icon_cache)
                    {
                        w::image_fill(painter, &texture, thumb.shrink(4.0), 0.0, frame.c(INK));
                    }
                    (app.name.as_str(), "App")
                }
                None => continue,
            },
            Found::Command(i) => match commands.get(i) {
                Some(row) => {
                    icons::draw(
                        painter,
                        command_icon(&row.command),
                        thumb.center(),
                        22.0,
                        frame.c(frame.accent),
                    );
                    (row.title.as_str(), row.kind.as_str())
                }
                None => continue,
            },
        };
        let (kind, tone) = if focused && confirming {
            ("Press again to confirm", INK)
        } else {
            (kind, MUTED)
        };
        let kind = w::text(
            painter,
            Pos2::new(row.right() - 18.0, row.center().y),
            Align2::RIGHT_CENTER,
            kind,
            w::font(13.0, Weight::Regular),
            frame.c(tone),
        );
        w::text_elided(
            painter,
            Pos2::new(row.left() + 68.0, row.center().y),
            kind.left() - row.left() - 68.0 - 16.0,
            name,
            w::font(16.0, Weight::Semibold),
            frame.c(INK),
        );
        hits.push(Hit {
            rect: row,
            target: Target::Item(index),
        });
    }
}

/// The picture that stands for a command.
fn command_icon(command: &crate::commands::Command) -> Icon {
    use crate::commands::Command;
    match command {
        Command::Sound(_) | Command::Type("vol ") => Icon::Sound,
        Command::Go(crate::ui::screens::Screen::Sound) => Icon::Sound,
        Command::Readings => Icon::Optimize,
        Command::Tidy | Command::PutBack | Command::Taskbar => Icon::Desktop,
        Command::Folder(_) => Icon::Folder,
        Command::Page(_) => Icon::Peek,
        Command::Go(crate::ui::screens::Screen::Optimize) => Icon::Optimize,
        Command::Go(_) => Icon::Settings,
        Command::Type(_) | Command::Close(_) => Icon::Apps,
        Command::Power(_) | Command::CloseTiddy => Icon::Power,
    }
}

/// Lays out a grid in the tab's area, keeps the focused tile in view, and
/// returns the grid with its current (animated) scroll.
fn prepare_grid(
    frame: &Frame<'_>,
    top: f32,
    state: &mut GridState,
    len: usize,
    tile: Vec2,
    gap: Vec2,
    springs: &mut Springs,
    scroll_key: &str,
) -> (Grid, f32) {
    let view = Rect::from_min_max(Pos2::new(frame.area.left(), top), frame.area.max);
    let grid = Grid::fit(view, tile, gap);
    state.cols = grid.cols;
    state.focus = state.focus.min(len.saturating_sub(1));
    state.scroll = if state.free {
        // The wheel put it here: leave it, within the ends of the grid.
        state.scroll.clamp(0.0, grid.max_scroll(len, 6.0))
    } else {
        grid.scroll_to_show(state.focus, state.scroll, 6.0)
    };
    let scroll = springs.value(w::key(scroll_key, 0), state.scroll, frame.dt);
    (grid, scroll)
}

/// The Library tab: every game, hidden ones dimmed, and an Add tile. Games
/// in `admin` start with administrator rights and are tagged so.
pub fn library(
    frame: &Frame<'_>,
    games: &[Game],
    hidden: &[Game],
    pins: &[String],
    admin: &HashSet<String>,
    small: bool,
    filter: &str,
    state: &mut GridState,
    images: &mut Images,
    springs: &mut Springs,
    hits: &mut Vec<Hit>,
) {
    use crate::ui::theme::{size, type_size};
    let mut line = match games.len() {
        1 => "1 game".to_owned(),
        n => format!("{n} games"),
    };
    if !hidden.is_empty() {
        line += &format!("  ·  {} hidden", hidden.len());
    }
    label(
        frame.ui.painter(),
        frame,
        Pos2::new(frame.area.left(), frame.area.top() + 8.0),
        &line,
    );
    // Which games are listed, at the right; a click moves to the next.
    let shown = w::text(
        frame.ui.painter(),
        Pos2::new(frame.area.right(), frame.area.top() + 8.0),
        Align2::RIGHT_CENTER,
        &format!("Showing: {filter}"),
        w::font(type_size::NOTE, Weight::Semibold),
        frame.c(frame.theme.mid),
    );
    hits.push(Hit {
        rect: shown.expand2(Vec2::new(8.0, 6.0)),
        target: Target::Filter,
    });

    // Six covers across, or eight of the small ones, whatever the width.
    let (across, gap) = if small {
        (size::COVERS_ACROSS_SMALL, size::COVER_GAP_SMALL)
    } else {
        (size::COVERS_ACROSS, size::COVER_GAP)
    };
    let width = ((frame.area.width() - gap[0] * (across - 1.0)) / across).floor();
    let cover_size = Vec2::new(width, (width * size::COVER_SHAPE).round());
    let len = library_len(games, hidden);
    let (grid, scroll) = prepare_grid(
        frame,
        frame.area.top() + size::GRID_LINE,
        state,
        len,
        Vec2::new(cover_size.x, cover_size.y + size::COVER_LABEL),
        Vec2::from(gap),
        springs,
        "library-scroll",
    );
    let painter = frame.ui.painter().with_clip_rect(grid.view.expand(6.0));

    for index in grid.showing(len, scroll, 8.0) {
        let cell = grid.rect(index, scroll);
        let Some(item) = library_item(games, hidden, index) else {
            continue;
        };
        let focused = index == state.focus;
        let f = springs.value(
            w::key("library", index),
            if focused { 1.0 } else { 0.0 },
            frame.dt,
        );
        let base = Rect::from_min_size(cell.min, cover_size);
        let rect = w::scaled(base, 1.0 + size::COVER_LIFT * f);
        let (name, dim_note) = match item {
            LibraryItem::Game(game) => {
                cover(&painter, frame, images, game, rect, w::lerp(0.82, 1.0, f));
                if pins.contains(&game.id) {
                    // A filled dot in the corner marks a game kept on Home.
                    pin_dot(&painter, frame, rect, size::PIN_DOT, size::PIN_DOT_INSET);
                }
                if admin.contains(&game.id) {
                    admin_tag(&painter, frame, rect, 6.0, 9.0);
                }
                (game.name.as_str(), game.missing.then_some("Not found"))
            }
            LibraryItem::Hidden(game) => {
                cover(&painter, frame, images, game, rect, 1.0);
                (game.name.as_str(), Some("Hidden"))
            }
            LibraryItem::Add => {
                add_tile(&painter, frame, rect, f);
                ("Add a game", None)
            }
        };
        if let Some(note) = dim_note {
            dimmed(&painter, frame, rect, note);
        }
        focus_frame(&painter, frame, rect, f);
        tile_name(&painter, frame, base, name, f);
        hits.push(Hit {
            rect: cell.intersect(grid.view),
            target: Target::Item(index),
        });
    }
}

/// The Apps tab: every app, with the ones shown on Home marked, then the
/// hidden ones dimmed, then a tile for adding one. Apps in `admin` start
/// with administrator rights and are tagged so.
pub fn apps(
    frame: &Frame<'_>,
    apps: &[App],
    hidden: &[App],
    admin: &HashSet<String>,
    state: &mut GridState,
    images: &mut Images,
    springs: &mut Springs,
    hits: &mut Vec<Hit>,
) {
    use crate::ui::theme::size;
    let pinned = apps.iter().filter(|app| app.pinned).count();
    label(
        frame.ui.painter(),
        frame,
        Pos2::new(frame.area.left(), frame.area.top() + 8.0),
        &if hidden.is_empty() {
            format!("{} apps  ·  {pinned} pinned to Home", apps.len())
        } else {
            format!(
                "{} apps  ·  {pinned} pinned to Home  ·  {} hidden",
                apps.len(),
                hidden.len()
            )
        },
    );

    let tile = size::APP_TILE;
    let (grid, scroll) = prepare_grid(
        frame,
        frame.area.top() + size::GRID_LINE,
        state,
        apps.len() + hidden.len() + 1,
        Vec2::new(tile, tile + size::APP_TILE_LABEL),
        Vec2::from(size::APP_TILE_GAP),
        springs,
        "apps-scroll",
    );
    let painter = frame.ui.painter().with_clip_rect(grid.view.expand(6.0));

    for index in grid.showing(apps.len() + hidden.len() + 1, scroll, 8.0) {
        let cell = grid.rect(index, scroll);
        let focused = index == state.focus;
        let f = springs.value(
            w::key("apps", index),
            if focused { 1.0 } else { 0.0 },
            frame.dt,
        );
        let base = Rect::from_min_size(cell.min, Vec2::splat(tile));
        let rect = w::scaled(base, 1.0 + size::APP_TILE_LIFT * f);
        let name = if let Some(app) = apps.get(index) {
            app_tile(&painter, frame, images, app, rect);
            if app.pinned {
                // A filled dot in the corner marks an app shown on Home.
                pin_dot(
                    &painter,
                    frame,
                    rect,
                    size::PIN_DOT_SMALL,
                    size::PIN_DOT_SMALL_INSET,
                );
            }
            if admin.contains(&app.id) {
                admin_tag(&painter, frame, rect, 5.0, 8.0);
            }
            app.name.as_str()
        } else if let Some(app) = hidden.get(index - apps.len()) {
            app_tile(&painter, frame, images, app, rect);
            dimmed(&painter, frame, rect, "Hidden");
            app.name.as_str()
        } else {
            add_tile(&painter, frame, rect, f);
            "Add an app"
        };
        focus_frame(&painter, frame, rect, f);
        tile_name(&painter, frame, base, name, f);
        hits.push(Hit {
            rect: cell.intersect(grid.view),
            target: Target::Item(index),
        });
    }
}

/// Where the Power menu opens: beside `button`, the Power button at the
/// foot of the rail, with its foot level with the button's.
pub fn power_menu_rect(button: Rect) -> Rect {
    use crate::ui::theme::size;
    let height = size::MENU_PAD * 2.0 + size::MENU_ROW * PowerEntry::ALL.len() as f32;
    Rect::from_min_size(
        Pos2::new(button.right() + size::MENU_GAP, button.bottom() - height),
        Vec2::new(size::MENU_WIDTH, height),
    )
}

/// Row `index` of the Power menu in `menu`.
pub fn power_menu_row(menu: Rect, index: usize) -> Rect {
    use crate::ui::theme::size;
    Rect::from_min_size(
        Pos2::new(
            menu.left() + size::MENU_PAD,
            menu.top() + size::MENU_PAD + index as f32 * size::MENU_ROW,
        ),
        Vec2::new(menu.width() - size::MENU_PAD * 2.0, size::MENU_ROW),
    )
}

/// The ground of a popup menu, of the look's own material: a solid pane
/// with a hairline edge in a solid look; in a glass look a dense sheet of
/// the same glass, which hides the panel beneath it, with the capsule's
/// light and a shadow outside it.
pub fn popup(painter: &Painter, menu: Rect, theme: &crate::ui::theme::Theme, alpha: f32) {
    use crate::ui::theme::{Glass, radius};
    let c = |colour: Color32| colour.gamma_multiply(alpha);
    let corners = eframe::egui::CornerRadius::same(radius::MENU as u8);
    // The shadow lies only outside the menu, so a glass menu stays clear.
    let shadow = Glass {
        shadow: theme.popup_shadow,
        ..theme.glass.unwrap_or(Glass::DARK)
    };
    painter.add(eframe::egui::Shape::mesh(super::glass::shadow(
        menu, corners, &shadow, alpha,
    )));
    painter.rect_filled(menu, corners, c(theme.popup));
    match theme.glass {
        // The capsule's own light, so the menu reads as a sheet of the same
        // glass laid over the panel.
        Some(glass) => glass_light(painter, menu, corners, &glass, alpha),
        None => {
            painter.rect_stroke(
                menu,
                corners,
                Stroke::new(1.0, c(theme.line)),
                StrokeKind::Inside,
            );
        }
    }
}

/// A row of a popup menu. `asking` is a row that waits for its second press.
#[allow(clippy::too_many_arguments)]
pub fn popup_row(
    painter: &Painter,
    row: Rect,
    title: &str,
    focused: bool,
    asking: bool,
    theme: &crate::ui::theme::Theme,
    accent: Color32,
    alpha: f32,
) {
    use crate::ui::theme::{radius, type_size};
    let c = |colour: Color32| colour.gamma_multiply(alpha);
    if focused {
        painter.rect_filled(row, radius::ROW, c(theme.selected));
        painter.rect_stroke(
            row,
            radius::ROW,
            Stroke::new(1.0, c(accent).gamma_multiply(0.42)),
            StrokeKind::Inside,
        );
    }
    let strong = focused || asking;
    w::text_elided(
        painter,
        Pos2::new(row.left() + 14.0, row.center().y),
        row.width() - 28.0,
        title,
        w::font(
            type_size::BODY,
            if strong { Weight::Semibold } else { Weight::Regular },
        ),
        c(if strong { theme.ink } else { theme.mid }),
    );
}

/// The Power menu, open beside the rail's Power button over whatever screen
/// is showing: Sleep, Restart, Shut down, Sign out and Close Tiddy, with a
/// second press asked for anything that ends the session.
#[allow(clippy::too_many_arguments)]
pub fn power_menu(
    painter: &Painter,
    button: Rect,
    theme: &crate::ui::theme::Theme,
    accent: Color32,
    alpha: f32,
    state: &PowerState,
    hits: &mut Vec<Hit>,
) {
    let menu = power_menu_rect(button);
    popup(painter, menu, theme, alpha);
    hits.push(Hit {
        rect: menu,
        target: Target::PowerMenu,
    });
    for (index, entry) in PowerEntry::ALL.iter().enumerate() {
        let row = power_menu_row(menu, index);
        let confirming = state.confirming == Some(index);
        let title = if confirming { entry.confirm_text() } else { entry.title() };
        let focused = index == state.focus;
        popup_row(painter, row, title, focused, confirming, theme, accent, alpha);
        hits.push(Hit {
            rect: row,
            target: Target::PowerItem(index),
        });
    }
}

/// One row on the Desktop tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopRow {
    pub title: &'static str,
    /// For a switch, whether it is on. `None` for a button.
    pub on: Option<bool>,
    /// For a choice among several, the one chosen. Shown in place of On
    /// and Off.
    pub value: Option<std::borrow::Cow<'static, str>>,
    /// The row cannot be used here; it is drawn quieter, and the line under
    /// the rows says why.
    pub disabled: bool,
}

/// The Desktop tab: tidy-up and the taskbar switch.
pub fn desktop(
    frame: &Frame<'_>,
    rows: &[DesktopRow],
    focus: usize,
    summary: &str,
    springs: &mut Springs,
    hits: &mut Vec<Hit>,
) {
    let painter = frame.ui.painter();
    // One column while the rows fit down the screen; two when they do not,
    // closer together when even two columns would run off the screen.
    let room = frame.area.height() - 34.0;
    let mut step = 54.0;
    let mut fit = ((room / step).floor() as usize).max(1);
    if rows.len() > fit * 2 {
        fit = rows.len().div_ceil(2);
        step = room / fit as f32;
    }
    let two = rows.len() > fit;
    let size = Vec2::new(
        if two { (frame.area.width() - 12.0) / 2.0 } else { 480.0 },
        step - 6.0,
    );
    for (index, row) in rows.iter().enumerate() {
        let focused = index == focus;
        let f = springs.value(
            w::key("desktop", index),
            if focused { 1.0 } else { 0.0 },
            frame.dt,
        );
        let rect = Rect::from_min_size(
            Pos2::new(
                frame.area.left() + (index / fit) as f32 * (size.x + 12.0),
                frame.area.top() + 8.0 + (index % fit) as f32 * step,
            ),
            size,
        );
        painter.rect_filled(
            rect,
            ROW_RADIUS,
            frame.c(lerp_color(frame.theme.raised, frame.theme.selected, f)),
        );
        row_edge(painter, frame, rect, f);
        let ink = if row.disabled {
            frame.c(frame.theme.low)
        } else {
            frame.c(lerp_color(frame.theme.mid, frame.theme.ink, f))
        };
        w::text(
            painter,
            Pos2::new(rect.left() + 20.0, rect.center().y),
            Align2::LEFT_CENTER,
            row.title,
            w::font(16.0, Weight::Semibold),
            ink,
        );
        let value = row
            .value
            .as_deref()
            .or(row.on.map(|on| if on { "On" } else { "Off" }));
        if let Some(value) = value {
            // A switch that is off is quieter than one that is on.
            let lit = row.on != Some(false) && !row.disabled;
            w::text(
                painter,
                Pos2::new(rect.right() - 20.0, rect.center().y),
                Align2::RIGHT_CENTER,
                value,
                w::font(14.0, if lit { Weight::Semibold } else { Weight::Regular }),
                frame.c(if lit { frame.theme.ink } else { frame.theme.low }),
            );
        }
        hits.push(Hit {
            rect,
            target: Target::Item(index),
        });
    }
    w::text(
        painter,
        Pos2::new(
            frame.area.left(),
            frame.area.top() + 8.0 + rows.len().min(fit) as f32 * step + 16.0,
        ),
        Align2::LEFT_CENTER,
        summary,
        w::font(14.0, Weight::Regular),
        frame.c(MUTED),
    );
}

/// The Optimize tab: every catalog item with its state and a tick, then
/// Apply, undo and taking the baseline, with the focused row explained in
/// full underneath.
pub fn optimize(
    frame: &Frame<'_>,
    state: &mut OptimizeState,
    baseline: &crate::settings::Baseline,
    springs: &mut Springs,
    hits: &mut Vec<Hit>,
) {
    let area = frame.area;
    let plain = frame.ui.painter();
    label(
        plain,
        frame,
        Pos2::new(area.left(), area.top() + 8.0),
        &state.summary(baseline),
    );
    let status = if state.busy {
        "Working…"
    } else {
        state.last_result.as_str()
    };
    w::text_elided(
        plain,
        Pos2::new(area.left(), area.top() + 28.0),
        area.width(),
        status,
        w::font(12.5, Weight::Regular),
        frame.c(INK),
    );

    // The list scrolls between the two lines above and the explanation box.
    let detail_height = 76.0;
    let list = Frame {
        area: Rect::from_min_max(
            area.min,
            Pos2::new(area.right(), area.bottom() - detail_height - 10.0),
        ),
        ..*frame
    };
    let len = state.len();
    let (grid, scroll) = prepare_grid(
        &list,
        area.top() + 44.0,
        &mut state.list,
        len,
        Vec2::new(area.width(), 46.0),
        Vec2::new(0.0, 6.0),
        springs,
        "optimize-scroll",
    );
    let painter = plain.with_clip_rect(grid.view.expand(6.0));
    for index in 0..len {
        let rect = grid.rect(index, scroll);
        if rect.bottom() < grid.view.top() - 8.0 || rect.top() > grid.view.bottom() + 8.0 {
            continue;
        }
        let Some(entry) = state.entry(index) else {
            continue;
        };
        let f = springs.value(
            w::key("optimize", index),
            if index == state.list.focus { 1.0 } else { 0.0 },
            frame.dt,
        );
        painter.rect_filled(
            rect,
            ROW_RADIUS,
            frame.c(lerp_color(frame.theme.raised, frame.theme.selected, f)),
        );
        row_edge(&painter, frame, rect, f);
        let ink = frame.c(lerp_color(frame.theme.mid, frame.theme.ink, f));
        let soft = frame.c(lerp_color(frame.theme.low, frame.theme.mid, f));
        match entry {
            Entry::Item(at) => {
                let row = &state.rows[at];
                // The tick: a filled box when the owner wants it off. A box
                // that cannot be changed is drawn in the quieter colour.
                let tick = Rect::from_center_size(
                    Pos2::new(rect.left() + 26.0, rect.center().y),
                    Vec2::splat(18.0),
                );
                let tick_ink = if row.can_change() { ink } else { soft };
                painter.rect_stroke(tick, 4.0, Stroke::new(1.5, tick_ink), StrokeKind::Inside);
                if row.ticked {
                    painter.rect_filled(tick.shrink(4.0), 2.0, tick_ink);
                }
                let state_width = 176.0;
                let text_left = rect.left() + 50.0;
                let text_width = rect.right() - 16.0 - state_width - text_left;
                w::text_elided(
                    &painter,
                    Pos2::new(text_left, rect.center().y - 9.0),
                    text_width,
                    &row.name,
                    w::font(14.5, Weight::Semibold),
                    ink,
                );
                w::text_elided(
                    &painter,
                    Pos2::new(text_left, rect.center().y + 10.0),
                    text_width,
                    &row.if_off,
                    w::font(12.0, Weight::Regular),
                    soft,
                );
                w::text(
                    &painter,
                    Pos2::new(rect.right() - 16.0, rect.center().y),
                    Align2::RIGHT_CENTER,
                    &row.state_text,
                    w::font(
                        12.5,
                        if row.on {
                            Weight::Bold
                        } else {
                            Weight::Regular
                        },
                    ),
                    if row.on { ink } else { soft },
                );
            }
            Entry::Action(action) => {
                w::text(
                    &painter,
                    Pos2::new(rect.left() + 16.0, rect.center().y),
                    Align2::LEFT_CENTER,
                    &state.action_text(action),
                    w::font(15.0, Weight::Semibold),
                    ink,
                );
            }
        }
        hits.push(Hit {
            rect: rect.intersect(grid.view),
            target: Target::Item(index),
        });
    }

    // The focused row in full, since a row has room for one line only.
    let detail = match state.entry(state.list.focus) {
        Some(Entry::Item(at)) => {
            let row = &state.rows[at];
            format!(
                "{}{} {} Saves: {}.{}",
                if row.deep {
                    "Deep tier, your choice. "
                } else {
                    ""
                },
                row.what,
                row.if_off,
                row.saves,
                if row.needs_admin {
                    " Changed through the admin helper."
                } else {
                    ""
                }
            )
        }
        Some(Entry::Action(OptimizeAction::Apply)) => "Nothing changes until Apply is pressed \
             twice. Every change is written to Tiddy's journal with the value before and after, \
             and a System Restore point is made before the first one."
            .to_owned(),
        Some(Entry::Action(OptimizeAction::UndoAll)) => "Puts back every item Tiddy turned off, \
             to the exact values recorded in its journal. Items that were already off before \
             Tiddy are left alone."
            .to_owned(),
        Some(Entry::Action(OptimizeAction::TakeBaseline)) => format!(
            "The baseline is the background count the top line compares with: every process \
             except your open apps and what they started. It is now {}. This sets it to the \
             present count and changes nothing on the PC. For a clean figure, take it right \
             after signing in, before opening anything.",
            baseline.describe()
        ),
        None => String::new(),
    };
    let top = area.bottom() - detail_height;
    let galley = plain.layout(
        detail,
        w::font(12.5, Weight::Regular),
        frame.c(MUTED),
        area.width(),
    );
    plain.galley(Pos2::new(area.left(), top + 4.0), galley, frame.c(MUTED));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn footer_hints_give_way_to_the_words_beside_them() {
        let widths = [60.0, 90.0, 50.0, 50.0, 90.0, 60.0];
        // All of them need 480.
        assert_eq!(hints_that_fit(&widths, 480.0), [true; 6]);
        // The later ones between the first and the last go first.
        assert_eq!(hints_that_fit(&widths, 400.0), [true, true, true, true, false, true]);
        assert_eq!(hints_that_fit(&widths, 200.0), [true, false, false, false, false, true]);
        // What is shown always fits, down to the last hint alone.
        assert_eq!(hints_that_fit(&widths, 100.0), [false, false, false, false, false, true]);
        assert_eq!(hints_that_fit(&[], 100.0), Vec::<bool>::new());
        assert_eq!(hints_that_fit(&[60.0], 10.0), [true]);
    }

    #[test]
    fn initials_take_the_first_letters_of_two_words() {
        assert_eq!(initials("Project Zomboid"), "PZ");
        assert_eq!(initials("raft"), "R");
        assert_eq!(initials("Rooftops & Alleys: The Parkour Game"), "RA");
        assert_eq!(initials(""), "");
    }

    #[test]
    fn ambient_keeps_the_hue_and_holds_the_brightness() {
        // A dull red cover gives a clearly red tint.
        let red = ambient([120, 60, 55]);
        assert!(red.r() > red.g() + 60 && red.r() > red.b() + 60, "{red:?}");
        // A dark blue cover and a pale blue one land at a similar brightness.
        let dark = ambient([10, 20, 60]);
        let pale = ambient([180, 200, 250]);
        for tint in [red, dark, pale] {
            let brightest = tint.r().max(tint.g()).max(tint.b());
            assert!((150..=165).contains(&brightest), "{tint:?}");
        }
        assert!(dark.b() > dark.r() && pale.b() > pale.r());
    }

    #[test]
    fn ambient_gives_grey_pictures_a_neutral_lift() {
        assert_eq!(ambient([90, 90, 90]), Color32::from_gray(70));
        assert_eq!(ambient([0, 0, 0]), Color32::from_gray(70));
    }

    #[test]
    fn translucent_colours_mix_with_their_alpha() {
        let half = lerp_color(TILE, INK, 0.5);
        assert_eq!(half.a(), 138);
        assert_eq!(lerp_color(TILE, INK, 0.0), TILE);
        assert_eq!(lerp_color(TILE, INK, 1.0), INK);
    }

    #[test]
    fn the_power_menu_opens_beside_the_power_button_and_inside_the_panel() {
        use crate::ui::theme::size;
        let panel = Rect::from_min_size(Pos2::ZERO, Vec2::new(size::PANEL[0], size::PANEL[1]));
        let button = super::super::shell::power_button_rect(panel);
        let menu = power_menu_rect(button);
        assert!(menu.left() > button.right());
        assert_eq!(menu.bottom(), button.bottom());
        assert!(panel.contains_rect(menu));
        // Every row is inside the menu, one under the other.
        for index in 0..PowerEntry::ALL.len() {
            let row = power_menu_row(menu, index);
            assert!(menu.contains_rect(row));
            if index > 0 {
                assert_eq!(row.top(), power_menu_row(menu, index - 1).bottom());
            }
        }
    }

    #[test]
    fn content_area_leaves_room_for_the_header_and_the_tabs() {
        let panel = Rect::from_min_size(Pos2::ZERO, Vec2::new(760.0, 600.0));
        let area = content_area(panel);
        assert_eq!(area.min, Pos2::new(74.0, 64.0));
        assert_eq!(area.max, Pos2::new(740.0, 546.0));
    }
}
