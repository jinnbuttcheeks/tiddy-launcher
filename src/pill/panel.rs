//! Drawing for the panel's tabs.
//!
//! Sizes are in points. The panel is small, so everything is laid out for a
//! 760 by 600 window rather than scaled to the display.

use std::path::Path;

use eframe::egui::{Align2, Color32, Painter, Pos2, Rect, Stroke, StrokeKind, Ui, Vec2};

use super::hit::{Hit, Target};
use crate::content::Content;
use crate::images::Images;
use crate::model::{App, Game};
use crate::ui::grid::Grid;
use crate::ui::optimize::{Entry, OptimizeAction, OptimizeState};
use crate::ui::screens::{
    GridState, LibraryItem, PowerEntry, PowerState, Screen, library_item, library_len,
};
use crate::ui::widgets::{self as w, Springs, Weight};

/// Fill of the pill and the panel.
pub const GROUND: Color32 = Color32::from_rgb(12, 12, 13);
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
}

impl Frame<'_> {
    fn c(&self, color: Color32) -> Color32 {
        color.gamma_multiply(self.alpha)
    }

    /// This frame for the section that comes in `index`th: each section
    /// starts a little after the one before, fading in and rising into place.
    pub fn stage(&self, index: usize) -> Self {
        let delay = 0.13 * index as f32;
        let t = w::ease_out(((self.enter - delay) / (1.0 - 0.39)).clamp(0.0, 1.0));
        Self {
            alpha: self.fade * t,
            area: self.area.translate(Vec2::new(0.0, (1.0 - t) * 12.0)),
            ..*self
        }
    }

    /// A painter that cannot draw outside the tab's area.
    fn clipped(&self) -> Painter {
        self.ui.painter().with_clip_rect(self.area.expand(6.0))
    }
}

/// The area for a tab's contents inside `panel`.
pub fn content_area(panel: Rect) -> Rect {
    Rect::from_min_max(
        Pos2::new(panel.left() + PAD, panel.top() + 72.0),
        Pos2::new(panel.right() - PAD, panel.bottom() - FOOTER - 8.0),
    )
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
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

/// How solid the panel's dark body is over its frosted-glass background.
const GLASS_BODY: f32 = 0.56;

/// The panel itself: the blurred picture of what is behind it (if there is
/// one), the dark body over that, a wash of `tint` fading down from the top,
/// and a faint edge. `open` is how far open it is, 0 to 1.
///
/// `glass` is the blurred picture with the full-size panel's rectangle, which
/// the picture covers. As the panel grows it shows more of the picture, so
/// the blur stays lined up with the desktop behind it.
pub fn backdrop(
    painter: &Painter,
    rect: Rect,
    radius: u8,
    tint: Color32,
    open: f32,
    glass: Option<(&eframe::egui::TextureHandle, Rect)>,
) {
    let corners = eframe::egui::CornerRadius {
        nw: 0,
        ne: 0,
        sw: radius,
        se: radius,
    };
    match glass {
        Some((texture, full)) if full.width() > 0.0 && full.height() > 0.0 => {
            // The part of the picture that lies behind the panel right now.
            let uv = Rect::from_min_max(
                Pos2::new(
                    (rect.left() - full.left()) / full.width(),
                    (rect.top() - full.top()) / full.height(),
                ),
                Pos2::new(
                    (rect.right() - full.left()) / full.width(),
                    (rect.bottom() - full.top()) / full.height(),
                ),
            );
            painter.add(
                eframe::egui::epaint::RectShape::filled(rect, corners, Color32::WHITE)
                    .with_texture(texture.id(), uv),
            );
            painter.rect_filled(rect, corners, GROUND.gamma_multiply(GLASS_BODY));
        }
        _ => {
            painter.rect_filled(rect, corners, GROUND);
        }
    }
    if open > 0.05 {
        // The wash stops well above the rounded bottom corners, so a plain
        // rectangle of it never pokes outside the body.
        let wash = Rect::from_min_max(
            rect.min,
            Pos2::new(rect.right(), rect.top() + rect.height() * 0.78),
        );
        let top =
            Color32::from_rgba_unmultiplied(tint.r(), tint.g(), tint.b(), (96.0 * open) as u8);
        let bottom = Color32::from_rgba_unmultiplied(tint.r(), tint.g(), tint.b(), 0);
        let mut mesh = eframe::egui::Mesh::default();
        mesh.colored_vertex(wash.left_top(), top);
        mesh.colored_vertex(wash.right_top(), top);
        mesh.colored_vertex(wash.right_bottom(), bottom);
        mesh.colored_vertex(wash.left_bottom(), bottom);
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        painter.add(eframe::egui::Shape::mesh(mesh));
        painter.rect_stroke(
            rect,
            corners,
            Stroke::new(1.0, Color32::from_white_alpha((22.0 * open) as u8)),
            StrokeKind::Inside,
        );
    }
}

fn focus_frame(painter: &Painter, frame: &Frame<'_>, rect: Rect, strength: f32) {
    if strength > 0.01 {
        painter.rect_stroke(
            rect.expand(3.0),
            RADIUS + 3.0,
            Stroke::new(2.0, frame.c(INK).gamma_multiply(strength)),
            StrokeKind::Inside,
        );
    }
}

fn label(painter: &Painter, frame: &Frame<'_>, pos: Pos2, text: &str) {
    w::text(
        painter,
        pos,
        Align2::LEFT_CENTER,
        text,
        w::font(13.0, Weight::Semibold),
        frame.c(MUTED),
    );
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
fn cover(
    painter: &Painter,
    frame: &Frame<'_>,
    images: &mut Images,
    game: &Game,
    rect: Rect,
    brightness: f32,
) {
    let tint = frame.c(Color32::from_gray((brightness * 255.0) as u8));
    match game
        .cover
        .as_deref()
        .and_then(|path| images.get(frame.ui.ctx(), path, 480))
    {
        Some(texture) => w::image_fill(painter, &texture, rect, RADIUS, tint),
        None => {
            painter.rect_filled(rect, RADIUS, frame.c(TILE));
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
                w::font(rect.width() * 0.3, Weight::Bold),
                frame.c(MUTED),
            );
        }
    }
}

/// Draws an app's icon on a tile.
fn app_tile(painter: &Painter, frame: &Frame<'_>, images: &mut Images, app: &App, rect: Rect) {
    painter.rect_filled(rect, RADIUS, frame.c(TILE));
    if let Some(texture) = images.icon(frame.ui.ctx(), &app.shortcut, frame.icon_cache) {
        let icon = Rect::from_center_size(rect.center(), Vec2::splat(rect.width() * 0.56));
        w::image_fill(painter, &texture, icon, 0.0, frame.c(Color32::WHITE));
    }
}

/// Height of the strip along the bottom of the panel that says what is
/// focused and what the keys do.
pub const FOOTER: f32 = 44.0;

/// The tab names in the panel's header, at the right. The current tab sits
/// on a soft capsule.
pub fn tabs(painter: &Painter, panel: Rect, alpha: f32, current: Screen, hits: &mut Vec<Hit>) {
    let y = panel.top() + 36.0;
    let font = w::font(14.0, Weight::Semibold);
    let (pad_x, gap) = (11.0, 2.0);
    let names: Vec<_> = Screen::ALL
        .iter()
        .map(|screen| {
            let ink = if *screen == current { INK } else { MUTED };
            let galley =
                painter.layout_no_wrap(screen.title().to_owned(), font.clone(), ink.gamma_multiply(alpha));
            (*screen, galley)
        })
        .collect();
    let total: f32 = names
        .iter()
        .map(|(_, galley)| galley.size().x + pad_x * 2.0)
        .sum::<f32>()
        + gap * names.len().saturating_sub(1) as f32;
    // The capsules' padding hangs outside the margin, so the words line up
    // with the edge of what is below.
    let mut x = panel.right() - PAD + pad_x - total;
    for (index, (screen, galley)) in names.into_iter().enumerate() {
        let size = galley.size();
        let capsule = Rect::from_min_size(
            Pos2::new(x, y - 15.0),
            Vec2::new(size.x + pad_x * 2.0, 30.0),
        );
        if screen == current {
            painter.rect_filled(capsule, 15.0, Color32::from_white_alpha(30).gamma_multiply(alpha));
        }
        painter.galley(
            Pos2::new(x + pad_x, y - size.y / 2.0),
            galley,
            INK.gamma_multiply(alpha),
        );
        hits.push(Hit {
            rect: capsule,
            target: Target::Tab(index),
        });
        x = capsule.right() + gap;
    }
}

/// The strip along the bottom of the panel. On the left, a message from
/// the launcher, or else `title` (the name of what is focused). On the
/// right, what the keys do: `hints` is the keys and their actions, written
/// as `Key  Action` and separated by a middle dot.
pub fn footer(
    painter: &Painter,
    panel: Rect,
    radius: f32,
    alpha: f32,
    title: Option<&str>,
    message: Option<&str>,
    hints: &str,
) {
    let strip = Rect::from_min_max(
        Pos2::new(panel.left(), panel.bottom() - FOOTER),
        panel.max,
    );
    let corners = eframe::egui::CornerRadius {
        nw: 0,
        ne: 0,
        sw: radius as u8,
        se: radius as u8,
    };
    painter.rect_filled(strip, corners, Color32::from_black_alpha(70).gamma_multiply(alpha));
    let y = strip.center().y;

    let mut right = panel.right() - PAD;
    if message.is_none() {
        // Drawn from the right, last hint first.
        for hint in hints.rsplit("\u{b7}").map(str::trim).filter(|hint| !hint.is_empty()) {
            let (key, action) = hint.split_once("  ").unwrap_or(("", hint));
            let action = w::text(
                painter,
                Pos2::new(right, y),
                Align2::RIGHT_CENTER,
                action.trim(),
                w::font(12.5, Weight::Regular),
                MUTED.gamma_multiply(alpha),
            );
            right = action.left() - 7.0;
            if !key.is_empty() {
                let cap = w::text(
                    painter,
                    Pos2::new(right - 6.0, y),
                    Align2::RIGHT_CENTER,
                    key,
                    w::font(11.5, Weight::Semibold),
                    INK.gamma_multiply(alpha),
                )
                .expand2(Vec2::new(6.0, 3.0));
                painter.rect_stroke(
                    cap,
                    6.0,
                    Stroke::new(1.0, MUTED.gamma_multiply(alpha * 0.55)),
                    StrokeKind::Inside,
                );
                right = cap.left();
            }
            right -= 16.0;
        }
    }

    let (words, ink) = match (message, title) {
        (Some(message), _) => (message, INK),
        (None, Some(title)) => (title, INK),
        (None, None) => return,
    };
    w::text_elided(
        painter,
        Pos2::new(panel.left() + PAD, y),
        (right - panel.left() - PAD).max(60.0),
        words,
        w::font(14.0, Weight::Semibold),
        ink.gamma_multiply(alpha),
    );
}

/// The search field at the top of the Home tab. Returns its rectangle.
fn search_field(painter: &Painter, frame: &Frame<'_>, query: &str) -> Rect {
    let rect = Rect::from_min_size(frame.area.min, Vec2::new(frame.area.width(), 40.0));
    painter.rect_filled(rect, 20.0, frame.c(TILE));
    let left = Pos2::new(rect.left() + 18.0, rect.center().y);
    if query.is_empty() {
        w::text(
            painter,
            left,
            Align2::LEFT_CENTER,
            "Type to search games and apps",
            w::font(15.0, Weight::Regular),
            frame.c(MUTED),
        );
    } else {
        let drawn = w::text(
            painter,
            left,
            Align2::LEFT_CENTER,
            query,
            w::font(15.0, Weight::Regular),
            frame.c(INK),
        );
        // A caret after the text.
        painter.rect_filled(
            Rect::from_min_size(
                Pos2::new(drawn.right() + 2.0, rect.center().y - 9.0),
                Vec2::new(1.5, 18.0),
            ),
            0.0,
            frame.c(INK),
        );
    }
    rect
}

/// The Home tab: the search field, then either the two rows or the results.
#[allow(clippy::too_many_arguments)]
pub fn home(
    frame: &Frame<'_>,
    content: &Content,
    loaded: bool,
    focus: HomeFocus,
    query: &str,
    results: &[Found],
    result_focus: usize,
    images: &mut Images,
    springs: &mut Springs,
    hits: &mut Vec<Hit>,
) {
    let painter = frame.clipped();
    let field = search_field(&painter, &frame.stage(0), query);
    if !query.is_empty() {
        return search_results(
            &frame.stage(1),
            &painter,
            content,
            field.bottom() + 12.0,
            results,
            result_focus,
            images,
            springs,
            hits,
        );
    }
    let left = frame.area.left();
    let width = frame.area.width();
    // Where things sit once they have arrived; each section adds its own
    // rise on top of this while it comes in.
    let rest = frame.area.top() + 40.0;
    let rise = |stage: &Frame<'_>| stage.area.top() - frame.area.top();

    // Jump back in.
    let games = frame.stage(1);
    let games_label_y = rest + 22.0 + rise(&games);
    label(
        &painter,
        &games,
        Pos2::new(left, games_label_y),
        "Jump back in",
    );
    let gap = 12.0;
    let count = crate::content::HOME_GAMES as f32;
    let cover_w = (width - gap * (count - 1.0)) / count;
    let cover_h = cover_w * 1.5;
    // Far enough below the label that the focused cover's frame clears it.
    let covers_top = games_label_y + 16.0;
    if content.games.is_empty() && loaded {
        w::text(
            &painter,
            Pos2::new(left, covers_top + cover_h / 2.0),
            Align2::LEFT_CENTER,
            "No games found yet. Games installed through Steam appear here.",
            w::font(14.0, Weight::Regular),
            games.c(MUTED),
        );
    }
    for (index, game) in content.games.iter().enumerate() {
        let focused = focus.zone == Zone::Games && index == focus.game;
        let f = springs.value(
            w::key("home-game", index),
            if focused { 1.0 } else { 0.0 },
            frame.dt,
        );
        let base = Rect::from_min_size(
            Pos2::new(left + index as f32 * (cover_w + gap), covers_top),
            Vec2::new(cover_w, cover_h),
        );
        let rect = w::scaled(base, 1.0 + 0.05 * f);
        cover(&painter, &games, images, game, rect, w::lerp(0.78, 1.0, f));
        focus_frame(&painter, &games, rect, f);
        hits.push(Hit {
            rect: base,
            target: Target::Game(index),
        });
    }

    // Apps.
    let apps = frame.stage(2);
    let apps_label_y = rest + 38.0 + cover_h + 26.0 + rise(&apps);
    label(&painter, &apps, Pos2::new(left, apps_label_y), "Pinned apps");
    let columns = crate::content::HOME_APP_COLUMNS;
    let slots = columns as f32;
    let tile = (width - gap * (slots - 1.0)) / slots;
    let tiles_top = apps_label_y + 16.0;
    for (index, app) in content.apps.iter().enumerate() {
        let focused = focus.zone == Zone::Apps && index == focus.app;
        let f = springs.value(
            w::key("home-app", index),
            if focused { 1.0 } else { 0.0 },
            frame.dt,
        );
        // The pinned apps wrap onto a second row.
        let (column, row) = ((index % columns) as f32, (index / columns) as f32);
        let base = Rect::from_min_size(
            Pos2::new(left + column * (tile + gap), tiles_top + row * (tile + gap)),
            Vec2::splat(tile),
        );
        let rect = w::scaled(base, 1.0 + 0.06 * f);
        app_tile(&painter, &apps, images, app, rect);
        focus_frame(&painter, &apps, rect, f);
        hits.push(Hit {
            rect: base,
            target: Target::App(index),
        });
    }
}

/// How many search results are shown.
pub const MAX_RESULTS: usize = 7;

#[allow(clippy::too_many_arguments)]
fn search_results(
    frame: &Frame<'_>,
    painter: &Painter,
    content: &Content,
    top: f32,
    results: &[Found],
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
            "Nothing matches",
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
        painter.rect_filled(row, RADIUS, frame.c(lerp_color(GROUND, TILE, f)));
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
        };
        w::text_elided(
            painter,
            Pos2::new(row.left() + 68.0, row.center().y),
            row.width() - 150.0,
            name,
            w::font(16.0, Weight::Semibold),
            frame.c(INK),
        );
        w::text(
            painter,
            Pos2::new(row.right() - 18.0, row.center().y),
            Align2::RIGHT_CENTER,
            kind,
            w::font(13.0, Weight::Regular),
            frame.c(MUTED),
        );
        hits.push(Hit {
            rect: row,
            target: Target::Item(index),
        });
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

/// The Library tab: every game, hidden ones dimmed, and an Add tile.
pub fn library(
    frame: &Frame<'_>,
    games: &[Game],
    hidden: &[Game],
    pins: &[String],
    state: &mut GridState,
    images: &mut Images,
    springs: &mut Springs,
    hits: &mut Vec<Hit>,
) {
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

    let cover_size = Vec2::new(106.0, 159.0);
    let label_h = 26.0;
    let len = library_len(games, hidden);
    let (grid, scroll) = prepare_grid(
        frame,
        frame.area.top() + 26.0,
        state,
        len,
        Vec2::new(cover_size.x, cover_size.y + label_h),
        Vec2::new(13.6, 8.0),
        springs,
        "library-scroll",
    );
    let painter = frame.ui.painter().with_clip_rect(grid.view.expand(6.0));

    for index in 0..len {
        let cell = grid.rect(index, scroll);
        if cell.bottom() < grid.view.top() - 8.0 || cell.top() > grid.view.bottom() + 8.0 {
            continue;
        }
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
        let rect = w::scaled(base, 1.0 + 0.03 * f);
        let (name, dim_note) = match item {
            LibraryItem::Game(game) => {
                cover(&painter, frame, images, game, rect, w::lerp(0.82, 1.0, f));
                if pins.contains(&game.id) {
                    // A filled dot in the corner marks a game kept on Home.
                    painter.circle_filled(
                        rect.right_top() + Vec2::new(-11.0, 11.0),
                        4.0,
                        frame.c(INK),
                    );
                }
                (game.name.as_str(), game.missing.then_some("Not found"))
            }
            LibraryItem::Hidden(game) => {
                cover(&painter, frame, images, game, rect, 1.0);
                (game.name.as_str(), Some("Hidden"))
            }
            LibraryItem::Add => {
                painter.rect_filled(rect, RADIUS, frame.c(TILE));
                w::text(
                    &painter,
                    rect.center(),
                    Align2::CENTER_CENTER,
                    "+",
                    w::font(44.0, Weight::Regular),
                    frame.c(lerp_color(MUTED, INK, f)),
                );
                ("Add a game", None)
            }
        };
        if let Some(note) = dim_note {
            painter.rect_filled(
                rect,
                RADIUS,
                Color32::from_black_alpha(175).gamma_multiply(frame.alpha),
            );
            w::text(
                &painter,
                rect.center(),
                Align2::CENTER_CENTER,
                note,
                w::font(13.0, Weight::Semibold),
                frame.c(INK),
            );
        }
        focus_frame(&painter, frame, rect, f);
        w::text_elided(
            &painter,
            Pos2::new(base.left(), base.bottom() + 13.0),
            base.width(),
            name,
            w::font(12.0, Weight::Regular),
            frame.c(lerp_color(MUTED, INK, f)),
        );
        hits.push(Hit {
            rect: cell.intersect(grid.view),
            target: Target::Item(index),
        });
    }
}

/// The Apps tab: every app, with the ones shown on Home marked, then the
/// hidden ones dimmed, then a tile for adding one.
pub fn apps(
    frame: &Frame<'_>,
    apps: &[App],
    hidden: &[App],
    state: &mut GridState,
    images: &mut Images,
    springs: &mut Springs,
    hits: &mut Vec<Hit>,
) {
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

    let tile = 77.0;
    let label_h = 28.0;
    let (grid, scroll) = prepare_grid(
        frame,
        frame.area.top() + 26.0,
        state,
        apps.len() + hidden.len() + 1,
        Vec2::new(tile, tile + label_h),
        Vec2::new(12.5, 6.0),
        springs,
        "apps-scroll",
    );
    let painter = frame.ui.painter().with_clip_rect(grid.view.expand(6.0));

    for index in 0..apps.len() + hidden.len() + 1 {
        let cell = grid.rect(index, scroll);
        if cell.bottom() < grid.view.top() - 8.0 || cell.top() > grid.view.bottom() + 8.0 {
            continue;
        }
        let focused = index == state.focus;
        let f = springs.value(
            w::key("apps", index),
            if focused { 1.0 } else { 0.0 },
            frame.dt,
        );
        let base = Rect::from_min_size(cell.min, Vec2::splat(tile));
        let rect = w::scaled(base, 1.0 + 0.04 * f);
        let name = if let Some(app) = apps.get(index) {
            app_tile(&painter, frame, images, app, rect);
            if app.pinned {
                // A filled dot in the corner marks an app shown on Home.
                painter.circle_filled(rect.right_top() + Vec2::new(-10.0, 10.0), 3.5, frame.c(INK));
            }
            app.name.as_str()
        } else if let Some(app) = hidden.get(index - apps.len()) {
            app_tile(&painter, frame, images, app, rect);
            painter.rect_filled(
                rect,
                RADIUS,
                Color32::from_black_alpha(175).gamma_multiply(frame.alpha),
            );
            w::text(
                &painter,
                rect.center(),
                Align2::CENTER_CENTER,
                "Hidden",
                w::font(12.0, Weight::Semibold),
                frame.c(INK),
            );
            app.name.as_str()
        } else {
            painter.rect_filled(rect, RADIUS, frame.c(TILE));
            w::text(
                &painter,
                rect.center(),
                Align2::CENTER_CENTER,
                "+",
                w::font(32.0, Weight::Regular),
                frame.c(lerp_color(MUTED, INK, f)),
            );
            "Add an app"
        };
        focus_frame(&painter, frame, rect, f);
        w::text_elided(
            &painter,
            Pos2::new(base.left(), base.bottom() + 13.0),
            base.width(),
            name,
            w::font(12.0, Weight::Regular),
            frame.c(lerp_color(MUTED, INK, f)),
        );
        hits.push(Hit {
            rect: cell.intersect(grid.view),
            target: Target::Item(index),
        });
    }
}

/// The Power tab: a short list, with a second press asked for anything that
/// ends the session.
pub fn power(frame: &Frame<'_>, state: &PowerState, springs: &mut Springs, hits: &mut Vec<Hit>) {
    let painter = frame.ui.painter();
    let size = Vec2::new(420.0, 52.0);
    for (index, entry) in PowerEntry::ALL.iter().enumerate() {
        let focused = index == state.focus;
        let f = springs.value(
            w::key("power", index),
            if focused { 1.0 } else { 0.0 },
            frame.dt,
        );
        let rect = Rect::from_min_size(
            Pos2::new(
                frame.area.left(),
                frame.area.top() + 8.0 + index as f32 * (size.y + 8.0),
            ),
            size,
        );
        // The focused row is filled with ink and its text takes the ground
        // colour, so the choice reads at a glance.
        painter.rect_filled(rect, RADIUS, frame.c(lerp_color(TILE, INK, f)));
        let text = if state.confirming == Some(index) {
            entry.confirm_text()
        } else {
            entry.title()
        };
        w::text(
            painter,
            Pos2::new(rect.left() + 20.0, rect.center().y),
            Align2::LEFT_CENTER,
            text,
            w::font(16.0, Weight::Semibold),
            frame.c(lerp_color(INK, GROUND, f)),
        );
        hits.push(Hit {
            rect,
            target: Target::Item(index),
        });
    }
}

/// One row on the Desktop tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopRow {
    pub title: &'static str,
    /// For a switch, whether it is on. `None` for a button.
    pub on: Option<bool>,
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
    let size = Vec2::new(420.0, 52.0);
    let mut bottom = frame.area.top();
    for (index, row) in rows.iter().enumerate() {
        let focused = index == focus;
        let f = springs.value(
            w::key("desktop", index),
            if focused { 1.0 } else { 0.0 },
            frame.dt,
        );
        let rect = Rect::from_min_size(
            Pos2::new(
                frame.area.left(),
                frame.area.top() + 8.0 + index as f32 * (size.y + 8.0),
            ),
            size,
        );
        bottom = rect.bottom();
        painter.rect_filled(rect, RADIUS, frame.c(lerp_color(TILE, INK, f)));
        let ink = frame.c(lerp_color(INK, GROUND, f));
        w::text(
            painter,
            Pos2::new(rect.left() + 20.0, rect.center().y),
            Align2::LEFT_CENTER,
            row.title,
            w::font(16.0, Weight::Semibold),
            ink,
        );
        if let Some(on) = row.on {
            w::text(
                painter,
                Pos2::new(rect.right() - 20.0, rect.center().y),
                Align2::RIGHT_CENTER,
                if on { "On" } else { "Off" },
                w::font(15.0, if on { Weight::Bold } else { Weight::Regular }),
                ink,
            );
        }
        hits.push(Hit {
            rect,
            target: Target::Item(index),
        });
    }
    w::text(
        painter,
        Pos2::new(frame.area.left(), bottom + 30.0),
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
        painter.rect_filled(rect, RADIUS, frame.c(lerp_color(TILE, INK, f)));
        let ink = frame.c(lerp_color(INK, GROUND, f));
        let soft = frame.c(lerp_color(MUTED, Color32::from_gray(70), f));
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
    fn content_area_leaves_room_for_the_header_and_the_tabs() {
        let panel = Rect::from_min_size(Pos2::ZERO, Vec2::new(760.0, 600.0));
        let area = content_area(panel);
        assert_eq!(area.min, Pos2::new(28.0, 72.0));
        assert_eq!(area.max, Pos2::new(732.0, 548.0));
    }
}
