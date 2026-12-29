//! The song that is playing: beside the clock on the pill, and with its
//! buttons in the panel's top bar.

use eframe::egui::{self, Painter, Pos2, Rect, Vec2};

use super::PillApp;
use super::hit::{Hit, Target};
use super::state::Phase;
use crate::music::{News, Player, Press, Song};
use crate::pad::Nav;
use crate::ui::icons::{self, Icon};
use crate::ui::theme::{Theme, size};
use crate::ui::widgets::{self as w, Weight};

/// The song's place in the top bar, measured from the panel's right edge:
/// left of it Home asks for a search, right of it are the readings and the
/// clock.
pub(super) const LEFT: f32 = 554.0;
const RIGHT: f32 = 236.0;
/// The cover's side in the top bar and on the pill.
const COVER: f32 = 34.0;
const PILL_COVER: f32 = 20.0;
/// A button's side.
const BUTTON: f32 = 32.0;
/// The space between the cover, the words and the buttons.
const GAP: f32 = 10.0;
/// How much of a paused song's colour is left.
const PAUSED: f32 = 0.6;

/// What is known of the player while the pill or the panel is in use.
pub(super) struct Music {
    player: Player,
    pub song: Option<Song>,
    cover: Option<egui::TextureHandle>,
}

impl Music {
    fn take(&mut self, song: Option<Song>, ctx: &egui::Context) {
        let cover = |song: &Option<Song>| song.as_ref().and_then(|song| song.cover.clone());
        let new = cover(&song);
        if new != cover(&self.song) {
            self.cover = new.map(|cover| {
                let pixels = egui::ColorImage::from_rgba_unmultiplied([cover.side; 2], &cover.rgba);
                ctx.load_texture("song", pixels, egui::TextureOptions::LINEAR)
            });
        }
        self.song = song;
    }

    fn draw_cover(&self, painter: &Painter, theme: &Theme, rect: Rect, alpha: f32) {
        let radius = rect.width() / 6.0;
        match &self.cover {
            Some(cover) => w::image_fill(
                painter,
                cover,
                rect,
                radius,
                egui::Color32::WHITE.gamma_multiply(alpha),
            ),
            None => {
                painter.rect_filled(rect, radius, theme.line.gamma_multiply(alpha));
                icons::draw(
                    painter,
                    Icon::Sound,
                    rect.center(),
                    rect.width() * 0.55,
                    theme.mid.gamma_multiply(alpha),
                );
            }
        }
    }
}

/// The press that a step of the controller or a key stands for.
pub(super) fn press_of(nav: Nav) -> Option<Press> {
    match nav {
        Nav::SongBack => Some(Press::Previous),
        Nav::SongToggle => Some(Press::Toggle),
        Nav::SongNext => Some(Press::Next),
        _ => None,
    }
}

impl PillApp {
    /// Has the music thread there while the pill is under the pointer or
    /// the panel is on screen, and takes its news.
    pub(super) fn follow_song(&mut self, ctx: &egui::Context, now: f64) {
        let in_use = self.hovering || self.shell.phase() != Phase::Closed;
        let test_copy = self.launch.control.is_some();
        if !in_use || !self.settings.show_music || (test_copy && !self.made_up_songs) {
            self.music = None;
            return;
        }
        let music = self.music.get_or_insert_with(|| {
            let wake = ctx.clone();
            Music {
                player: Player::start(test_copy, move || wake.request_repaint()),
                song: None,
                cover: None,
            }
        });
        let mut refused = false;
        while let Ok(news) = music.player.news.try_recv() {
            match news {
                News::Song(song) => music.take(song, ctx),
                News::Refused => refused = true,
            }
        }
        if refused {
            self.say("The player did not do that", now);
        }
    }

    pub(super) fn song(&self) -> Option<&Song> {
        self.music.as_ref()?.song.as_ref()
    }

    /// Presses one of the player's buttons, if it takes that one now.
    pub(super) fn press_song(&self, press: Press) {
        if let Some(music) = &self.music
            && music.song.as_ref().is_some_and(|song| song.can(press))
        {
            music.player.press(press);
        }
    }

    /// The song on the pill, left of the clock, which begins at `right`.
    pub(super) fn draw_pill_song(
        &self,
        painter: &Painter,
        theme: &Theme,
        pill: Rect,
        right: f32,
        alpha: f32,
    ) {
        let Some((music, song)) = self
            .music
            .as_ref()
            .and_then(|music| Some((music, music.song.as_ref()?)))
        else {
            return;
        };
        let alpha = alpha * if song.playing { 1.0 } else { PAUSED };
        let cover = Rect::from_min_size(
            Pos2::new(pill.left() + 15.0, pill.center().y - PILL_COVER / 2.0),
            Vec2::splat(PILL_COVER),
        );
        music.draw_cover(painter, theme, cover, alpha);
        let left = cover.right() + 9.0;
        w::text_elided(
            painter,
            Pos2::new(left, pill.center().y),
            right - left,
            &song.title,
            w::font(13.0, Weight::Regular),
            theme.ink.gamma_multiply(alpha),
        );
    }

    /// The song and its buttons in the panel's top bar, ending before
    /// `limit`, where the readings or the clock begin.
    pub(super) fn draw_song(
        &mut self,
        painter: &Painter,
        theme: &Theme,
        panel: Rect,
        limit: f32,
        alpha: f32,
    ) {
        let Some((music, song)) = self
            .music
            .as_ref()
            .and_then(|music| Some((music, music.song.as_ref()?)))
        else {
            return;
        };
        let y = panel.top() + size::HEADER / 2.0;
        let left = panel.right() - LEFT;
        let right = (panel.right() - RIGHT).min(limit - GAP);
        let words = alpha * if song.playing { 1.0 } else { PAUSED };
        let cover = Rect::from_min_size(Pos2::new(left, y - COVER / 2.0), Vec2::splat(COVER));

        let buttons = right - BUTTON * 3.0 - 8.0;
        // Only Spotifast can be asked for its window.
        if song.spotifast {
            let rect = Rect::from_min_max(
                Pos2::new(left - 6.0, y - COVER / 2.0 - 4.0),
                Pos2::new(buttons - GAP / 2.0, y + COVER / 2.0 + 4.0),
            );
            if self.last_pointer.is_some_and(|pos| rect.contains(pos)) {
                painter.rect_filled(rect, 8.0, theme.ink.gamma_multiply(0.10 * alpha));
            }
            self.hits.push(Hit { rect, target: Target::SongPlayer });
        }
        music.draw_cover(painter, theme, cover, words);
        let text = cover.right() + GAP;
        // A song without an artist has its name in the middle.
        let lines = if song.artist.is_empty() {
            vec![(&song.title, 0.0, 13.5, Weight::Semibold, theme.ink)]
        } else {
            vec![
                (&song.title, -8.5, 13.5, Weight::Semibold, theme.ink),
                (&song.artist, 8.5, 12.5, Weight::Regular, theme.mid),
            ]
        };
        for (line, down, points, weight, colour) in lines {
            w::text_elided(
                painter,
                Pos2::new(text, y + down),
                buttons - GAP - text,
                line,
                w::font(points, weight),
                colour.gamma_multiply(words),
            );
        }

        let toggle = if song.playing {
            Icon::Pause
        } else {
            Icon::Play
        };
        for (place, (press, icon)) in [
            (Press::Previous, Icon::SongBack),
            (Press::Toggle, toggle),
            (Press::Next, Icon::SongNext),
        ]
        .into_iter()
        .enumerate()
        {
            let centre = Pos2::new(buttons + BUTTON / 2.0 + place as f32 * (BUTTON + 4.0), y);
            let rect = Rect::from_center_size(centre, Vec2::splat(BUTTON));
            let can = song.can(press);
            let under = can && self.last_pointer.is_some_and(|pos| rect.contains(pos));
            let ground = match (press == Press::Toggle, under) {
                (true, true) => 0.22,
                (true, false) | (false, true) => 0.12,
                (false, false) => 0.0,
            };
            if ground > 0.0 {
                painter.circle_filled(
                    centre,
                    BUTTON / 2.0,
                    theme.ink.gamma_multiply(ground * alpha),
                );
            }
            let ink = theme
                .ink
                .gamma_multiply(alpha * if can { 1.0 } else { 0.3 });
            icons::draw(painter, icon, centre, 18.0, ink);
            if can {
                self.hits.push(Hit {
                    rect,
                    target: Target::Song(press),
                });
            }
        }
    }
}
