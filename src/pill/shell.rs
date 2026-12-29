//! The panel's frame and its Home screen: the search line across the top,
//! the icon rail down the left, the list of recent games and pinned apps,
//! and the pane that presents whatever is in focus.

use eframe::egui::{Align2, Color32, Mesh, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Vec2};

use super::hit::{Hit, Target};
use super::open_row;
use super::panel::{self, Found, Frame, HomeFocus, Zone};
use crate::content::Content;
use crate::images::Images;
use crate::model::{App, Game, Source};
use crate::ui::icons::{self, Icon};
use crate::ui::screens::{Browse, Screen};
use crate::ui::theme::{Theme, radius, size, type_size};
use crate::ui::widgets::{self as w, Springs, Weight};

/// The screens the rail shows at its top: the ones used every day. Peek and
/// Spotifast's are shown only while they are there.
const PRIMARY: [Screen; 7] = [
    Screen::Home,
    Screen::Library,
    Screen::Apps,
    Screen::Sound,
    Screen::Tasks,
    Screen::Music,
    Screen::Peek,
];
/// The ones at its foot: set up once, then seldom opened. The Power button
/// sits below them, at the very foot.
const UTILITY: [Screen; 3] = [Screen::Desktop, Screen::Optimize, Screen::Settings];

fn icon_of(screen: Screen) -> Icon {
    match screen {
        Screen::Home => Icon::Home,
        Screen::Library => Icon::Library,
        Screen::Apps => Icon::Apps,
        Screen::Sound => Icon::Sound,
        Screen::Tasks => Icon::Tasks,
        Screen::Peek => Icon::Peek,
        Screen::Music => Icon::Music,
        Screen::Desktop => Icon::Desktop,
        Screen::Optimize => Icon::Optimize,
        Screen::Settings => Icon::Settings,
    }
}

/// Distance between the centres of neighbouring rail buttons.
const RAIL_STEP: f32 = size::RAIL_ICON + 4.0;

/// The Power button at the foot of the rail, which the Power menu opens
/// beside.
pub fn power_button_rect(panel: Rect) -> Rect {
    Rect::from_center_size(
        Pos2::new(
            panel.left() + size::RAIL / 2.0,
            panel.bottom() - 12.0 - size::RAIL_ICON / 2.0,
        ),
        Vec2::splat(size::RAIL_ICON),
    )
}

/// A hairline, one physical pixel thick whatever the display's scaling.
fn hairline(painter: &Painter, from: Pos2, to: Pos2, colour: Color32) {
    painter.line_segment([from, to], Stroke::new(1.0, colour));
}

/// A label in small capitals, the way sections and units are named.
pub(super) fn caps(painter: &Painter, pos: Pos2, anchor: Align2, text: &str, colour: Color32) -> Rect {
    w::text(
        painter,
        pos,
        anchor,
        &text.to_uppercase(),
        w::font(type_size::LABEL, Weight::Semibold),
        colour,
    )
}

/// The search line across the top of the panel. It is a line of text, not
/// a box: typing anywhere on Home fills it. On the right, the readings
/// (while a game is running) and the date; the clock sits after them and
/// is drawn by the caller, since it travels there from the pill. Without a
/// `date` its room is free. Returns where what is on the right begins.
pub fn header(
    painter: &Painter,
    panel: Rect,
    theme: &Theme,
    alpha: f32,
    query: &str,
    hint: &str,
    stats: Option<&str>,
    date: Option<&str>,
) -> f32 {
    let c = |colour: Color32| colour.gamma_multiply(alpha);
    let y = panel.top() + size::HEADER / 2.0;
    hairline(
        painter,
        Pos2::new(panel.left(), panel.top() + size::HEADER),
        Pos2::new(panel.right(), panel.top() + size::HEADER),
        c(theme.line),
    );
    icons::draw(
        painter,
        Icon::Search,
        Pos2::new(panel.left() + size::RAIL / 2.0, y),
        19.0,
        c(if query.is_empty() { theme.low } else { theme.ink }),
    );
    let left = Pos2::new(panel.left() + size::RAIL + size::PAD, y);
    if query.is_empty() {
        w::text(
            painter,
            left,
            Align2::LEFT_CENTER,
            hint,
            w::font(type_size::SEARCH, Weight::Regular),
            c(theme.low),
        );
    } else {
        let drawn = w::text(
            painter,
            left,
            Align2::LEFT_CENTER,
            query,
            w::font(type_size::SEARCH, Weight::Regular),
            c(theme.ink),
        );
        painter.rect_filled(
            Rect::from_min_size(Pos2::new(drawn.right() + 2.0, y - 10.0), Vec2::new(1.5, 20.0)),
            0.0,
            c(theme.ink),
        );
    }
    // Right to left from where the clock begins.
    let mut right = panel.right() - size::PAD - 78.0;
    if let Some(date) = date {
        let date = w::text(
            painter,
            Pos2::new(right, y),
            Align2::RIGHT_CENTER,
            date,
            w::font(type_size::SMALL, Weight::Regular),
            c(theme.low),
        );
        right = date.left() - 16.0;
    }
    if let Some(stats) = stats {
        right = w::text(
            painter,
            Pos2::new(right, y),
            Align2::RIGHT_CENTER,
            stats,
            w::font(type_size::SMALL, Weight::Semibold),
            c(theme.mid),
        )
        .left();
    }
    right
}

/// The icon rail: the everyday screens at the top, the seldom-used ones at
/// the foot, and the Power button below them. The current screen's icon
/// sits on a lifted square, and so does the Power button while its menu is
/// open over that screen.
pub fn rail(
    painter: &Painter,
    panel: Rect,
    theme: &Theme,
    alpha: f32,
    browse: &Browse,
    hits: &mut Vec<Hit>,
) {
    let c = |colour: Color32| colour.gamma_multiply(alpha);
    let (current, power_open) = (browse.screen, browse.power_open());
    let x = panel.left() + size::RAIL / 2.0;
    let top = panel.top() + size::HEADER;
    hairline(
        painter,
        Pos2::new(panel.left() + size::RAIL, top),
        Pos2::new(panel.left() + size::RAIL, panel.bottom()),
        c(theme.line),
    );
    let mut button = |icon: Icon, rect: Rect, on: bool, target: Target| {
        if on {
            painter.rect_filled(rect, radius::ROW, c(theme.selected));
        }
        icons::draw(
            painter,
            icon,
            rect.center(),
            18.0,
            c(if on { theme.ink } else { theme.low }),
        );
        hits.push(Hit { rect, target });
    };
    let at = |y: f32| Rect::from_center_size(Pos2::new(x, y), Vec2::splat(size::RAIL_ICON));
    let tab =
        |screen: Screen| Target::Tab(Screen::ALL.iter().position(|s| *s == screen).unwrap_or(0));
    let primary = PRIMARY.into_iter().filter(|screen| browse.has(*screen));
    for (index, screen) in primary.enumerate() {
        let rect = at(top + 12.0 + size::RAIL_ICON / 2.0 + index as f32 * RAIL_STEP);
        button(icon_of(screen), rect, screen == current, tab(screen));
    }
    let power = power_button_rect(panel);
    button(Icon::Power, power, power_open, Target::Power);
    for (index, screen) in UTILITY.into_iter().rev().enumerate() {
        let rect = at(power.center().y - (index + 1) as f32 * RAIL_STEP);
        button(icon_of(screen), rect, screen == current, tab(screen));
    }
}

/// Where a game came from, in a word or two.
pub fn source_label(game: &Game) -> &'static str {
    if game.id.starts_with("steam-shortcut:") {
        "Steam shortcut"
    } else if game.id.starts_with("app:") {
        "App"
    } else {
        match game.source {
            Source::Steam => "Steam",
            Source::Manual => "Added by you",
            Source::App => "App",
        }
    }
}

/// How long ago `then` was, seen from `now` (both seconds since 1970), in
/// the coarsest words that are still true.
pub fn ago(now: u64, then: u64) -> String {
    let seconds = now.saturating_sub(then);
    let (minute, hour, day) = (60, 3600, 86_400);
    match seconds {
        s if s < 2 * minute => "just now".to_owned(),
        s if s < hour => format!("{} min ago", s / minute),
        s if s < day => format!("{} h ago", s / hour),
        s if s < 2 * day => "yesterday".to_owned(),
        s if s < 14 * day => format!("{} days ago", s / day),
        s if s < 60 * day => format!("{} weeks ago", s / (7 * day)),
        s => format!("{} months ago", s / (30 * day)),
    }
}

fn meta(game: &Game, now: u64) -> String {
    match game.last_played.filter(|played| *played > 0) {
        Some(played) => format!("{} \u{b7} {}", source_label(game), ago(now, played)),
        None => source_label(game).to_owned(),
    }
}

/// A picture that fades into the ground at its foot.
fn fade_down(painter: &Painter, rect: Rect, ground: Color32, alpha: f32) {
    let clear = Color32::from_rgba_unmultiplied(ground.r(), ground.g(), ground.b(), 0);
    let solid = ground.gamma_multiply(alpha);
    let top = rect.top() + rect.height() * 0.35;
    let mut mesh = Mesh::default();
    mesh.colored_vertex(Pos2::new(rect.left(), top), clear);
    mesh.colored_vertex(Pos2::new(rect.right(), top), clear);
    mesh.colored_vertex(rect.right_bottom(), solid);
    mesh.colored_vertex(rect.left_bottom(), solid);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(Shape::mesh(mesh));
}

/// A picture filling `rect`, cropped as [`w::image_fill`] crops it, whole
/// at the top and fading to nothing at its foot over the same stretch as
/// [`fade_down`].
fn fading_picture(painter: &Painter, texture: &eframe::egui::TextureHandle, rect: Rect, tint: Color32) {
    let uv = w::cover_uv(texture, rect);
    let clear = Color32::TRANSPARENT;
    let start = 0.35;
    let mut mesh = Mesh::with_texture(texture.id());
    let mut corner = |x: f32, y: f32, colour: Color32| {
        mesh.vertices.push(eframe::egui::epaint::Vertex {
            pos: Pos2::new(rect.left() + rect.width() * x, rect.top() + rect.height() * y),
            uv: Pos2::new(uv.left() + uv.width() * x, uv.top() + uv.height() * y),
            color: colour,
        });
    };
    corner(0.0, 0.0, tint);
    corner(1.0, 0.0, tint);
    corner(1.0, start, tint);
    corner(0.0, start, tint);
    corner(1.0, 1.0, clear);
    corner(0.0, 1.0, clear);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    mesh.add_triangle(3, 2, 4);
    mesh.add_triangle(3, 4, 5);
    painter.add(Shape::mesh(mesh));
}

/// The pane's button: filled with the accent, dark words on it.
pub(super) fn action(painter: &Painter, rect: Rect, label: &str, accent: Color32, alpha: f32) {
    let ink = Color32::from_rgb(8, 8, 10).gamma_multiply(alpha);
    painter.rect_filled(rect, radius::ROW, accent.gamma_multiply(alpha));
    let words = w::text(
        painter,
        rect.center() + Vec2::new(9.0, 0.0),
        Align2::CENTER_CENTER,
        label,
        w::font(13.5, Weight::Semibold),
        ink,
    );
    icons::draw(painter, Icon::Play, Pos2::new(words.left() - 12.0, rect.center().y), 15.0, ink);
}

/// One line of the pane: what it is on the left, how it stands or which
/// key changes it on the right, a hairline above.
pub(super) fn fact(painter: &Painter, left: f32, right: f32, y: f32, name: &str, value: &str, theme: &Theme, alpha: f32) {
    hairline(
        painter,
        Pos2::new(left, y - 17.0),
        Pos2::new(right, y - 17.0),
        theme.line.gamma_multiply(alpha),
    );
    w::text(
        painter,
        Pos2::new(left, y),
        Align2::LEFT_CENTER,
        name,
        w::font(type_size::SMALL, Weight::Regular),
        theme.mid.gamma_multiply(alpha),
    );
    caps(painter, Pos2::new(right, y), Align2::RIGHT_CENTER, value, theme.ink.gamma_multiply(alpha));
}

/// What the Home screen needs beyond the frame.
pub struct HomeView<'a> {
    pub theme: &'a Theme,
    /// The colour the focused game lends, or the theme's own.
    pub accent: Color32,
    /// The whole panel, which the pane is laid out against.
    pub panel: Rect,
    pub content: &'a Content,
    pub loaded: bool,
    pub focus: HomeFocus,
    pub query: &'a str,
    pub results: &'a [Found],
    pub result_focus: usize,
    /// The commands among the results.
    pub commands: &'a [crate::commands::Row],
    /// The focused command waits for a second press.
    pub confirming: bool,
    /// Seconds since 1970, for "2 h ago".
    pub now: u64,
    /// True when a controller was used last, so its buttons are named.
    pub pad: bool,
    /// The focused pin is picked up, and the arrows or the D-pad move it.
    pub moving: bool,
    /// A pin the pointer is dragging, if any.
    pub drag: Option<PinDrag>,
    /// The ids of the games and apps that start with administrator rights.
    pub admin: &'a std::collections::HashSet<String>,
    /// The games' own setups and notes.
    pub profiles: &'a crate::profiles::Profiles,
    /// The apps that are open, if they are to be shown.
    pub open: Option<open_row::OpenView<'a>>,
}

/// A pinned app being dragged to a new place on Home.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PinDrag {
    /// The pin being dragged, by position.
    pub from: usize,
    /// The gap it would drop into: 0 is before the first pin.
    pub gap: usize,
    /// Where the pointer is.
    pub at: Pos2,
}

/// The pane's rectangle: the right of the panel, under the search line.
pub fn pane_rect(panel: Rect) -> Rect {
    Rect::from_min_max(
        Pos2::new(panel.right() - size::PANE, panel.top() + size::HEADER),
        panel.max,
    )
}

/// The Home screen: recent games as rows, pinned apps as a grid of bare
/// icons, and the pane. With something typed, the matches instead.
pub fn home(
    frame: &Frame<'_>,
    view: &HomeView<'_>,
    images: &mut Images,
    springs: &mut Springs,
    hits: &mut Vec<Hit>,
) {
    let painter = frame.clipped();
    let theme = view.theme;
    if !view.query.is_empty() {
        return panel::search_results(
            frame,
            &painter,
            view.content,
            frame.area.top() + 6.0,
            view.results,
            view.commands,
            view.confirming,
            view.result_focus,
            images,
            springs,
            hits,
        );
    }
    let pane = pane_rect(view.panel);
    let left = frame.area.left();
    let right = pane.left() - 12.0;
    let mut y = frame.area.top() + 12.0;

    caps(&painter, Pos2::new(left, y), Align2::LEFT_CENTER, "Continue", frame.c(theme.low));
    y += 16.0;
    if view.content.games.is_empty() && view.loaded {
        w::text(
            &painter,
            Pos2::new(left, y + 24.0),
            Align2::LEFT_CENTER,
            "No games found yet. Games installed through Steam appear here.",
            w::font(type_size::BODY, Weight::Regular),
            frame.c(theme.mid),
        );
        y += size::ROW;
    }
    // The games move closer together to make room for the open apps.
    let tall = if view.open.is_some() { size::ROW_CLOSE } else { size::ROW };
    for (index, game) in view.content.games.iter().enumerate() {
        let focused = view.focus.zone == Zone::Games && index == view.focus.game;
        let row = Rect::from_min_max(Pos2::new(left - 10.0, y), Pos2::new(right, y + tall));
        if focused {
            painter.rect_filled(row, radius::ROW, frame.c(theme.selected));
            painter.rect_stroke(
                row,
                radius::ROW,
                Stroke::new(1.0, frame.c(view.accent).gamma_multiply(0.42)),
                StrokeKind::Inside,
            );
        }
        let thumb = Rect::from_min_size(Pos2::new(left, row.center().y - 19.5), Vec2::new(26.0, 39.0));
        panel::cover(&painter, frame, images, game, thumb, if focused { 1.0 } else { 0.82 });
        let mut end = row.right() - 12.0;
        if focused {
            let chip = caps(
                &painter,
                Pos2::new(end - 6.0, row.center().y),
                Align2::RIGHT_CENTER,
                if view.pad { "A" } else { "Enter" },
                frame.c(view.accent),
            )
            .expand2(Vec2::new(6.0, 3.0));
            painter.rect_stroke(
                chip,
                5.0,
                Stroke::new(1.0, frame.c(view.accent).gamma_multiply(0.5)),
                StrokeKind::Inside,
            );
            end = chip.left() - 12.0;
        }
        let mut words = caps(
            &painter,
            Pos2::new(end, row.center().y),
            Align2::RIGHT_CENTER,
            &meta(game, view.now),
            frame.c(theme.low),
        );
        if view.admin.contains(&game.id) {
            // The game starts with administrator rights.
            let tag = caps(
                &painter,
                Pos2::new(words.left() - 12.0, row.center().y),
                Align2::RIGHT_CENTER,
                "Admin",
                frame.c(view.accent),
            );
            words = words.union(tag);
        }
        w::text_elided(
            &painter,
            Pos2::new(thumb.right() + 13.0, row.center().y),
            (words.left() - thumb.right() - 26.0).max(40.0),
            &game.name,
            w::font(type_size::BODY, if focused { Weight::Semibold } else { Weight::Regular }),
            frame.c(if focused { theme.ink } else { theme.mid }),
        );
        hits.push(Hit {
            rect: row,
            target: Target::Game(index),
        });
        y += tall;
    }

    y += if view.open.is_some() { 16.0 } else { 18.0 };
    caps(&painter, Pos2::new(left, y), Align2::LEFT_CENTER, "Pinned", frame.c(theme.low));
    y += 14.0;
    let columns = crate::content::HOME_APP_COLUMNS;
    let cell = ((right - left + 10.0) / columns as f32).min(48.0);
    let tile_at = |index: usize| {
        Rect::from_min_size(
            Pos2::new(
                left - 7.0 + (index % columns) as f32 * cell,
                y + (index / columns) as f32 * cell,
            ),
            Vec2::splat(cell - 2.0),
        )
    };
    for (index, app) in view.content.apps.iter().enumerate() {
        let focused = view.focus.zone == Zone::Apps && index == view.focus.app;
        let tile = tile_at(index);
        if focused {
            painter.rect_filled(tile, radius::ROW + 1.0, frame.c(theme.selected));
            if view.moving {
                // Picked up: the arrows or the D-pad move it.
                painter.rect_stroke(
                    tile,
                    radius::ROW + 1.0,
                    Stroke::new(size::FOCUS_RING, frame.c(view.accent)),
                    StrokeKind::Inside,
                );
            }
        }
        let dragged = view.drag.is_some_and(|drag| drag.from == index);
        let tint = if dragged {
            Color32::WHITE.gamma_multiply(size::DRAGGED)
        } else {
            Color32::WHITE
        };
        if let Some(texture) = images.icon(frame.ui.ctx(), &app.shortcut, frame.icon_cache) {
            let icon = Rect::from_center_size(tile.center(), Vec2::splat(size::APP_ICON));
            w::image_fill(&painter, &texture, icon, 0.0, frame.c(tint));
        }
        if view.admin.contains(&app.id) {
            panel::admin_tag(&painter, frame, tile, 1.0, 7.0);
        }
        hits.push(Hit {
            rect: tile,
            target: Target::App(index),
        });
    }
    if let Some(open) = &view.open {
        let rows = view.content.apps.len().div_ceil(columns);
        let at = Pos2::new(left, y + rows as f32 * cell + 14.0);
        open_row::draw(frame, &painter, view, open, at, right, images, hits);
    }
    if let Some(drag) = view.drag {
        // A bar in the gap the pin will drop into: before the tile there, or
        // after the last tile of a row.
        let gap = drag.gap;
        let (beside, x) = if gap > 0 && gap % columns == 0 && gap >= view.content.apps.len() {
            let tile = tile_at(gap - 1);
            (tile, tile.right() + 1.0)
        } else {
            let tile = tile_at(gap);
            (tile, tile.left() - 1.0)
        };
        // The pin itself follows the pointer, under the bar so the bar is
        // never hidden.
        if let Some(app) = view.content.apps.get(drag.from)
            && let Some(texture) = images.icon(frame.ui.ctx(), &app.shortcut, frame.icon_cache)
        {
            let icon = Rect::from_center_size(drag.at, Vec2::splat(size::APP_ICON));
            w::image_fill(
                frame.ui.painter(),
                &texture,
                icon,
                0.0,
                frame.c(Color32::WHITE),
            );
        }
        // The first tile sits just past the clip at the area's edge, so the
        // bar is drawn without it.
        let mark = Rect::from_center_size(
            Pos2::new(x, beside.center().y),
            Vec2::new(size::DROP_MARK, beside.height()),
        );
        let unclipped = frame.ui.painter();
        unclipped.rect_filled(mark, size::DROP_MARK / 2.0, frame.c(view.accent));
    }

    let pane_painter = frame.ui.painter().with_clip_rect(pane);
    match view.focus.zone {
        Zone::Games => {
            if let Some(game) = view.content.games.get(view.focus.game) {
                game_pane(&pane_painter, frame, view, pane, game, images, hits);
            }
        }
        Zone::Apps => {
            if let Some(app) = view.content.apps.get(view.focus.app) {
                app_pane(&pane_painter, frame, view, pane, app, images, hits);
            }
        }
        Zone::Open => {
            if let Some(open) = &view.open {
                open_row::pane(&pane_painter, frame, view, open, pane, images, hits);
            }
        }
    }
}

/// The pane's ground: a step above the panel, lit from the top by the
/// accent, with a hairline at its left.
pub(super) fn pane_ground(painter: &Painter, frame: &Frame<'_>, view: &HomeView<'_>, pane: Rect) {
    let theme = view.theme;
    let corners = eframe::egui::CornerRadius {
        nw: 0,
        ne: 0,
        sw: 0,
        // The pane fills the panel's lower right corner, so it takes the
        // panel's own curve there.
        se: theme.form.panel_radius as u8,
    };
    painter.rect_filled(pane, corners, frame.c(theme.raised));
    let glow = Color32::from_rgba_unmultiplied(
        view.accent.r(),
        view.accent.g(),
        view.accent.b(),
        (46.0 * frame.alpha) as u8,
    );
    let clear = Color32::from_rgba_unmultiplied(view.accent.r(), view.accent.g(), view.accent.b(), 0);
    let foot = pane.top() + pane.height() * 0.6;
    let mut mesh = Mesh::default();
    mesh.colored_vertex(pane.left_top(), glow);
    mesh.colored_vertex(pane.right_top(), glow);
    mesh.colored_vertex(Pos2::new(pane.right(), foot), clear);
    mesh.colored_vertex(Pos2::new(pane.left(), foot), clear);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(Shape::mesh(mesh));
    hairline(painter, pane.left_top(), pane.left_bottom(), frame.c(theme.line));
}

/// The focused game: its wide picture (or its cover) with its logo or
/// name, where it came from, the button that starts it, and what can be
/// done with it.
fn game_pane(
    painter: &Painter,
    frame: &Frame<'_>,
    view: &HomeView<'_>,
    pane: Rect,
    game: &Game,
    images: &mut Images,
    hits: &mut Vec<Hit>,
) {
    let theme = view.theme;
    pane_ground(painter, frame, view, pane);
    let art = Rect::from_min_size(pane.min, Vec2::new(pane.width(), size::PANE_ART));
    let picture = game.hero.as_deref().or(game.cover.as_deref());
    let texture = picture.and_then(|path| images.get(frame.ui.ctx(), path, 900));
    if theme.raised.a() == u8::MAX {
        if let Some(texture) = &texture {
            w::image_fill(painter, texture, art, 0.0, frame.c(Color32::WHITE));
        }
        fade_down(painter, art, theme.raised, frame.alpha);
    } else if let Some(texture) = &texture {
        // A see-through pane has no solid colour to fade the picture
        // into, so the picture itself fades out.
        fading_picture(painter, texture, art, frame.c(Color32::WHITE));
    }
    hairline(painter, pane.left_top(), pane.left_bottom(), frame.c(theme.line));

    let left = pane.left() + size::PAD;
    let right = pane.right() - size::PAD;
    let logo_box = Rect::from_min_max(
        Pos2::new(left, art.bottom() - 78.0),
        Pos2::new(left + 190.0, art.bottom() - 14.0),
    );
    let logo = game
        .logo
        .as_deref()
        .and_then(|path| images.get(frame.ui.ctx(), path, 400));
    match logo {
        Some(texture) => {
            let fitted = w::fit_left(&texture, logo_box);
            // Sit it on the box's floor, not its middle.
            let fitted = fitted.translate(Vec2::new(0.0, logo_box.bottom() - fitted.bottom()));
            w::image_fill(painter, &texture, fitted, 0.0, frame.c(Color32::WHITE));
        }
        None => {
            w::text_elided(
                painter,
                Pos2::new(left, art.bottom() - 26.0),
                right - left,
                &game.name,
                w::font(type_size::TITLE, Weight::Semibold),
                frame.c(theme.ink),
            );
        }
    }

    let mut y = art.bottom() + 16.0;
    caps(painter, Pos2::new(left, y), Align2::LEFT_CENTER, &meta(game, view.now), frame.c(theme.low));
    y += 18.0;
    let button = Rect::from_min_max(Pos2::new(left, y), Pos2::new(right, y + 38.0));
    action(painter, button, "Play", view.accent, frame.alpha);
    hits.push(Hit {
        rect: button,
        target: Target::Game(view.focus.game),
    });
    y = button.bottom() + 30.0;
    let pinned = view.content.game_pins.contains(&game.id);
    let mut keys: Vec<(&str, &str)> = if view.pad {
        vec![("On Home", if pinned { "Pinned  \u{2261}" } else { "Recent  \u{2261}" }), ("Hide", "X"), ("Library", "RB")]
    } else {
        vec![("On Home", if pinned { "Pinned  Del" } else { "Recent  Del" }), ("Hide", "F2"), ("Library", "Tab")]
    };
    let through_steam = matches!(
        game.launch,
        crate::model::LaunchSpec::SteamApp { .. } | crate::model::LaunchSpec::SteamShortcut { .. }
    );
    if through_steam {
        // Steam starts its games with its own rights.
        keys.push(("As administrator", "Through Steam"));
    } else {
        keys.extend(admin_keys(view.pad, view.admin.contains(&game.id)));
    }
    let own = view.profiles.get(&game.id).is_some();
    let open = match (view.pad, own) {
        (true, true) => "In use  Y",
        (true, false) => "Y",
        (false, true) => "In use  F6",
        (false, false) => "F6",
    };
    keys.insert(0, ("Setup and notes", open));
    hits.push(Hit {
        rect: Rect::from_min_max(Pos2::new(left, y - 17.0), Pos2::new(right, y + 17.0)),
        target: Target::Setup,
    });
    for (name, value) in keys {
        fact(painter, left, right, y, name, value, theme, frame.alpha);
        y += 34.0;
    }
}

/// The pane's rows for starting the focused item as administrator: once,
/// and always (`always` says whether it does now).
fn admin_keys(pad: bool, always: bool) -> [(&'static str, &'static str); 2] {
    let (once, toggle) = match (pad, always) {
        (true, true) => ("RT", "On  LT"),
        (true, false) => ("RT", "Off  LT"),
        (false, true) => ("Ctrl+Enter", "On  Ctrl+Del"),
        (false, false) => ("Ctrl+Enter", "Off  Ctrl+Del"),
    };
    [("Run as administrator", once), ("Always as administrator", toggle)]
}

/// The focused app: its icon, its name, the button that opens it.
fn app_pane(
    painter: &Painter,
    frame: &Frame<'_>,
    view: &HomeView<'_>,
    pane: Rect,
    app: &App,
    images: &mut Images,
    hits: &mut Vec<Hit>,
) {
    let theme = view.theme;
    pane_ground(painter, frame, view, pane);
    let left = pane.left() + size::PAD;
    let right = pane.right() - size::PAD;
    let icon = Rect::from_min_size(Pos2::new(left, pane.top() + 96.0), Vec2::splat(64.0));
    if let Some(texture) = images.icon(frame.ui.ctx(), &app.shortcut, frame.icon_cache) {
        w::image_fill(painter, &texture, icon, 0.0, frame.c(Color32::WHITE));
    }
    w::text_elided(
        painter,
        Pos2::new(left, icon.bottom() + 28.0),
        right - left,
        &app.name,
        w::font(type_size::TITLE, Weight::Semibold),
        frame.c(theme.ink),
    );
    let mut y = icon.bottom() + 54.0;
    caps(
        painter,
        Pos2::new(left, y),
        Align2::LEFT_CENTER,
        if app.pinned { "App \u{b7} pinned" } else { "App" },
        frame.c(theme.low),
    );
    y += 18.0;
    let button = Rect::from_min_max(Pos2::new(left, y), Pos2::new(right, y + 38.0));
    action(painter, button, "Open", view.accent, frame.alpha);
    hits.push(Hit {
        rect: button,
        target: Target::App(view.focus.app),
    });
    y = button.bottom() + 30.0;
    let mut keys: Vec<(&str, &str)> = if view.pad {
        vec![("Take off Home", "\u{2261}"), ("All apps", "RB RB")]
    } else {
        vec![("Take off Home", "Del"), ("All apps", "Tab Tab")]
    };
    if app.pinned && app.id != crate::content::FILES_ID {
        let keys_to_move = if view.pad {
            "L3"
        } else {
            "Alt+\u{2190} \u{2192}"
        };
        keys.insert(1, ("Move", keys_to_move));
    }
    if app.shortcut.to_string_lossy().to_lowercase().starts_with("shell:") {
        keys.push(("As administrator", "Not for Store apps"));
    } else if app.id != crate::content::FILES_ID {
        keys.extend(admin_keys(view.pad, view.admin.contains(&app.id)));
    }
    for (name, value) in keys {
        fact(painter, left, right, y, name, value, theme, frame.alpha);
        y += 34.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_since_is_said_in_the_coarsest_true_words() {
        let now = 10_000_000;
        assert_eq!(ago(now, now - 30), "just now");
        assert_eq!(ago(now, now - 25 * 60), "25 min ago");
        assert_eq!(ago(now, now - 2 * 3600 - 5), "2 h ago");
        assert_eq!(ago(now, now - 30 * 3600), "yesterday");
        assert_eq!(ago(now, now - 3 * 86_400), "3 days ago");
        assert_eq!(ago(now, now - 21 * 86_400), "3 weeks ago");
        assert_eq!(ago(now, now - 90 * 86_400), "3 months ago");
        // A clock set back never gives a negative time.
        assert_eq!(ago(now, now + 500), "just now");
    }

    #[test]
    fn the_pane_is_the_right_of_the_panel_under_the_search_line() {
        let panel = Rect::from_min_size(Pos2::ZERO, Vec2::new(size::PANEL[0], size::PANEL[1]));
        let pane = pane_rect(panel);
        assert_eq!(pane.width(), size::PANE);
        assert_eq!(pane.top(), size::HEADER);
        assert_eq!(pane.right_bottom(), panel.right_bottom());
    }

    #[test]
    fn every_screen_is_on_the_rail_exactly_once() {
        let mut on_rail: Vec<Screen> = PRIMARY.into_iter().chain(UTILITY).collect();
        assert_eq!(on_rail.len(), Screen::ALL.len());
        on_rail.dedup();
        for screen in Screen::ALL {
            assert!(on_rail.contains(&screen));
        }
    }

    #[test]
    fn the_power_button_sits_at_the_foot_of_the_rail() {
        let panel = Rect::from_min_size(Pos2::ZERO, Vec2::new(size::PANEL[0], size::PANEL[1]));
        let button = power_button_rect(panel);
        assert!(button.right() <= panel.left() + size::RAIL);
        assert_eq!(button.bottom(), panel.bottom() - 12.0);
    }
}
