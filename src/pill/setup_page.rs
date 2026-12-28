//! A game's own page: what Tiddy changes while the game runs, and the notes
//! kept for it. It opens over Home or the Library for the focused game.

use std::sync::mpsc::{Receiver, channel};

use eframe::egui::{self, Align2, Key, Pos2, Rect, Stroke, StrokeKind, Vec2};

use super::hit::{Hit, Target};
use super::panel::{Frame, lerp_color, row_edge};
use super::{ItemRef, PillApp, is_paste_chord};
use crate::pad::Nav;
use crate::profiles::{NOTES_LIMIT, Output, Quieter, keeper, program_title};
use crate::ui::editor::{Editor, Step};
use crate::ui::screens::Screen;
use crate::ui::theme::{radius, type_size};
use crate::ui::widgets::{self as w, Weight};

/// The width of the notes.
const NOTES_WIDTH: f32 = 290.0;
/// The space between the switches and the notes.
const GAP: f32 = 24.0;
/// The height of a row, and from one to the next.
const ROW: f32 = 50.0;
const ROW_STEP: f32 = 56.0;
/// The space round the notes inside their box.
const NOTES_PAD: f32 = 14.0;
/// The least time between two saves while notes are being typed, in
/// seconds.
const SAVE_EVERY: f64 = 2.0;
/// The volume an app is turned down to when it is first chosen.
const FIRST_PERCENT: u8 = 45;

/// The outputs of this PC, and the programs that have sound open.
type Heard = (Vec<Output>, Vec<String>);

/// A part of the page the focus can be on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    Output,
    Quieter,
    Percent,
    Reference,
    Admin,
    Notes,
}

/// How one part of the page reads.
struct Row {
    part: Part,
    title: &'static str,
    note: String,
    value: String,
    /// Whether it does anything for this game.
    on: bool,
    /// Whether it can be changed here.
    usable: bool,
}

/// The page while it is open.
pub(super) struct Setup {
    /// The game's Library identifier.
    pub(super) game: String,
    name: String,
    focus: Part,
    editing: bool,
    notes: Editor,
    /// Where the notes were last drawn.
    notes_at: Rect,
    /// The notes have changed since they were last saved.
    unsaved: bool,
    saved_at: f64,
    heard: Heard,
    listening: Option<Receiver<Result<Heard, String>>>,
}

/// The value `step` places after `current` in `choices`, going round. One
/// that is not among them is followed by the first.
fn choice<T: PartialEq + Clone>(choices: &[T], current: &T, step: isize) -> T {
    let at = choices.iter().position(|choice| choice == current).unwrap_or(0) as isize;
    choices[(at + step).rem_euclid(choices.len() as isize) as usize].clone()
}

/// The percentage `step` places from `percent`, in fives from 0 to 95.
fn percent_step(percent: u8, step: isize) -> u8 {
    (isize::from(percent / 5) + step).clamp(0, 19) as u8 * 5
}

impl PillApp {
    /// Opens the focused game's page.
    pub(super) fn open_setup(&mut self, ctx: &egui::Context, now: f64) {
        let Some((_, ItemRef::Game(game))) = self.focused_item() else {
            return;
        };
        let (game, name) = (game.id.clone(), game.name.clone());
        let notes = self.profiles.get(&game).map_or("", |profile| &profile.notes);
        let (tell, listening) = channel();
        let wake = ctx.clone();
        crate::quiet::spawn("tiddy-outputs", move || {
            let heard = crate::sound::outputs().and_then(|outputs| {
                let mut programs: Vec<String> =
                    crate::sound::volumes()?.into_iter().map(|app| app.program).collect();
                programs.sort();
                programs.dedup();
                Ok((outputs, programs))
            });
            let _ = tell.send(heard);
            wake.request_repaint();
        });
        self.setup = Some(Setup {
            game,
            name,
            focus: Part::Output,
            editing: false,
            notes: Editor::new(notes),
            notes_at: Rect::NOTHING,
            unsaved: false,
            saved_at: now,
            heard: Heard::default(),
            listening: Some(listening),
        });
        self.moving_pin = false;
        self.springs.reset(w::key("tab-fade", 0), 0.0);
    }

    /// Closes the page, with the notes saved.
    pub(super) fn leave_setup(&mut self, now: f64) {
        self.rest_setup(now);
        if self.setup.take().is_some() {
            self.springs.reset(w::key("tab-fade", 0), 0.0);
        }
    }

    /// Stops typing and saves the notes. The page stays as it is.
    pub(super) fn rest_setup(&mut self, now: f64) {
        if let Some(setup) = &mut self.setup {
            setup.editing = false;
        }
        self.save_notes(now);
    }

    /// Whether notes are being typed.
    pub(super) fn writing_notes(&self) -> bool {
        self.setup.as_ref().is_some_and(|setup| setup.editing)
    }

    fn save_notes(&mut self, now: f64) {
        let Some(setup) = self.setup.as_mut().filter(|setup| setup.unsaved) else {
            return;
        };
        setup.saved_at = now;
        let notes = setup.notes.text().trim_end().to_owned();
        self.profiles.change(&setup.game, |profile| profile.notes = notes);
        match self.profiles.save(&self.data_dir) {
            Ok(()) => setup.unsaved = false,
            Err(error) => self.complain(format!("The notes could not be saved: {error}"), now),
        }
    }

    /// Takes the outputs and apps once they have been read.
    pub(super) fn take_setup_news(&mut self, now: f64) {
        let Some(setup) = &mut self.setup else { return };
        let Some(heard) = setup.listening.as_ref().and_then(|news| news.try_recv().ok()) else {
            return;
        };
        setup.listening = None;
        match heard {
            Ok(heard) => setup.heard = heard,
            Err(error) => {
                self.complain(format!("This PC's sound outputs could not be read: {error}"), now);
            }
        }
    }

    /// The programs that can be turned down: those with sound open, the one
    /// chosen, and Discord if it is installed, since it opens its sound
    /// only in a call.
    fn quieter_choices(&self, setup: &Setup, chosen: Option<&Quieter>) -> Vec<Option<String>> {
        let own = ["tiddy.exe", "steam.exe"];
        let mut programs: Vec<String> = setup
            .heard
            .1
            .iter()
            .filter(|program| !own.contains(&program.as_str()))
            .cloned()
            .collect();
        programs.extend(chosen.map(|chosen| chosen.program.clone()));
        if self.content.all_apps.iter().any(|app| app.name == "Discord") {
            programs.push("discord.exe".to_owned());
        }
        programs.sort();
        programs.dedup();
        // Discord first, as the one most people want.
        programs.sort_by_key(|program| program != "discord.exe");
        std::iter::once(None).chain(programs.into_iter().map(Some)).collect()
    }

    fn setup_rows(&self) -> Vec<Row> {
        let Some(setup) = &self.setup else {
            return Vec::new();
        };
        let profile = self.profiles.get(&setup.game).cloned().unwrap_or_default();
        let row = |part, title, note: &str, value: String, on, usable| Row {
            part,
            title,
            note: note.to_owned(),
            value,
            on,
            usable,
        };
        let output = profile.output.as_ref();
        let missing = output.is_some_and(|chosen| {
            setup.listening.is_none() && !setup.heard.0.iter().any(|output| output.id == chosen.id)
        });
        let mut rows = vec![row(
            Part::Output,
            "Sound output",
            if missing { "Not connected now" } else { "Goes back when the game closes" },
            output.map_or("Leave as it is".to_owned(), |output| output.name.clone()),
            output.is_some(),
            true,
        )];
        let quieter = profile.quieter.as_ref();
        rows.push(row(
            Part::Quieter,
            "Turn an app down",
            "Only while the game runs",
            quieter.map_or("Off".to_owned(), |app| program_title(&app.program)),
            quieter.is_some(),
            true,
        ));
        if let Some(app) = quieter {
            rows.push(row(
                Part::Percent,
                "Its volume",
                "Never turned up, only down",
                format!("{}%", app.percent),
                true,
                true,
            ));
        }
        let peek = self.settings.peek;
        let reference = profile
            .reference
            .filter(|_| peek)
            .and_then(|id| self.peek.references.find(id))
            .map(|(_, reference)| reference.name.clone());
        rows.push(row(
            Part::Reference,
            "Show first in Peek",
            if peek { "When you open Peek during this game" } else { "Peek is off in Settings" },
            reference.clone().unwrap_or_else(|| "Off".to_owned()),
            reference.is_some(),
            peek,
        ));
        let through_steam = self.setup_game().is_some_and(|game| {
            matches!(
                game.launch,
                crate::model::LaunchSpec::SteamApp { .. } | crate::model::LaunchSpec::SteamShortcut { .. }
            )
        });
        let admin = self.admin_marks.contains(&setup.game);
        rows.push(row(
            Part::Admin,
            "Start as administrator",
            if through_steam {
                "Steam starts this game with its own rights"
            } else {
                "Uses the list you already approved"
            },
            if through_steam {
                "Through Steam"
            } else if admin {
                "On"
            } else {
                "Off"
            }
            .to_owned(),
            admin && !through_steam,
            !through_steam,
        ));
        rows.push(row(Part::Notes, "Notes for this game", "", String::new(), false, true));
        rows
    }

    /// The game the page is for, if it is still in the Library.
    fn setup_game(&self) -> Option<&crate::model::Game> {
        let id = &self.setup.as_ref()?.game;
        let c = &self.content;
        c.all_games.iter().chain(&c.hidden_games).find(|game| game.id == *id)
    }

    /// The page's game while the focus is on its administrator switch.
    pub(super) fn setup_admin_item(&self) -> Option<(String, ItemRef<'_>)> {
        let setup = self.setup.as_ref().filter(|setup| setup.focus == Part::Admin)?;
        let game = self.setup_game()?;
        Some((format!("setup:{}", setup.game), ItemRef::Game(game)))
    }

    /// Changes the focused row by `step` choices.
    fn change_setup(&mut self, step: isize, now: f64) {
        let Some(setup) = &self.setup else { return };
        let game = setup.game.clone();
        let mut profile = self.profiles.get(&game).cloned().unwrap_or_default();
        match setup.focus {
            Part::Output => {
                if setup.listening.is_some() {
                    return;
                }
                let mut choices: Vec<Option<Output>> =
                    std::iter::once(None).chain(setup.heard.0.iter().cloned().map(Some)).collect();
                // One that is unplugged can be moved off, and back to until
                // then.
                let known = |choice: &Option<Output>| {
                    choice.as_ref().map(|output| &output.id) == profile.output.as_ref().map(|output| &output.id)
                };
                match choices.iter().position(known) {
                    Some(at) => choices[at].clone_from(&profile.output),
                    None => choices.push(profile.output.clone()),
                }
                profile.output = choice(&choices, &profile.output, step);
            }
            Part::Quieter => {
                let choices = self.quieter_choices(setup, profile.quieter.as_ref());
                let current = profile.quieter.as_ref().map(|app| app.program.clone());
                let percent = profile.quieter.as_ref().map_or(FIRST_PERCENT, |app| app.percent);
                profile.quieter = choice(&choices, &current, step)
                    .map(|program| Quieter { program, percent });
            }
            Part::Percent => {
                if let Some(app) = &mut profile.quieter {
                    app.percent = percent_step(app.percent, step);
                }
            }
            Part::Reference => {
                if !self.settings.peek {
                    return self.say("Turn Peek on in Settings first", now);
                }
                let shown = self.peek.references.shown_for(Some(&game));
                if shown.is_empty() {
                    return self.say("Add a page on the Peek tab first", now);
                }
                let choices: Vec<Option<u64>> = std::iter::once(None)
                    .chain(shown.into_iter().map(|(_, reference)| Some(reference.id)))
                    .collect();
                profile.reference = choice(&choices, &profile.reference, step);
            }
            Part::Admin => return self.admin_always(now),
            Part::Notes => return,
        }
        self.profiles.change(&game, |old| *old = profile);
        if let Err(error) = self.profiles.save(&self.data_dir) {
            self.complain(format!("The setup could not be saved: {error}"), now);
        }
        keeper::update(&self.data_dir, &self.profiles, &self.content.all_games);
    }

    /// One step or action while the page is open.
    pub(super) fn setup_act(&mut self, nav: Nav, now: f64) {
        if self.writing_notes() {
            if matches!(nav, Nav::Back | Nav::Accept) {
                self.rest_setup(now);
            }
            return;
        }
        let parts: Vec<Part> = self.setup_rows().iter().map(|row| row.part).collect();
        let Some(setup) = &mut self.setup else { return };
        let at = parts.iter().position(|part| *part == setup.focus).unwrap_or(0);
        match nav {
            Nav::Up => setup.focus = parts[at.saturating_sub(1)],
            Nav::Down => setup.focus = parts[(at + 1).min(parts.len() - 1)],
            Nav::Accept if setup.focus == Part::Notes => setup.editing = true,
            Nav::Accept => self.change_setup(1, now),
            // The administrator switch asks twice, so an arrow does not
            // press it.
            Nav::Left | Nav::Right if setup.focus == Part::Admin => {}
            Nav::Left => self.change_setup(-1, now),
            Nav::Right => self.change_setup(1, now),
            Nav::Back | Nav::Setup | Nav::Search => self.leave_setup(now),
            _ => {}
        }
    }

    /// Takes the keyboard while notes are being typed. Returns whether it
    /// did, and nothing else may then use this frame's keys.
    pub(super) fn type_notes(&mut self, ctx: &egui::Context, now: f64) -> bool {
        let Some(setup) = self.setup.as_mut().filter(|setup| setup.editing) else {
            return false;
        };
        let mut done = false;
        let mut changed = false;
        let mut used = false;
        // In the order they came, so that fast typing stays in order.
        for event in ctx.input(|i| i.events.clone()) {
            let notes = &mut setup.notes;
            match event {
                egui::Event::Text(text) => notes.insert(&text, NOTES_LIMIT),
                egui::Event::Paste(text) => notes.insert(&text, NOTES_LIMIT),
                egui::Event::Key { key, pressed: true, repeat, modifiers, .. } => match key {
                    _ if is_paste_chord(key, modifiers) => {
                        if repeat {
                            continue;
                        }
                        if let Some(text) = crate::win::clipboard_text() {
                            notes.insert(&text, NOTES_LIMIT);
                        }
                    }
                    Key::Enter => notes.insert("\n", NOTES_LIMIT),
                    Key::Backspace => notes.backspace(),
                    Key::Delete => notes.delete(),
                    Key::Escape | Key::Tab => {
                        done = true;
                        continue;
                    }
                    _ => {
                        let step = match key {
                            Key::ArrowLeft => Step::Left,
                            Key::ArrowRight => Step::Right,
                            Key::ArrowUp => Step::Up,
                            Key::ArrowDown => Step::Down,
                            Key::Home => Step::Home,
                            Key::End => Step::End,
                            _ => continue,
                        };
                        notes.step(step);
                        used = true;
                        continue;
                    }
                },
                _ => continue,
            }
            changed = true;
        }
        setup.unsaved |= changed;
        let due = setup.unsaved && now - setup.saved_at >= SAVE_EVERY;
        if changed || used || done {
            self.pad_last = false;
        }
        if done {
            self.rest_setup(now);
        } else if due {
            self.save_notes(now);
        }
        true
    }

    /// The pointer while the page is open: `touched` when it moved or
    /// pressed something, `back` for a right click.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn setup_pointer(
        &mut self,
        target: Option<Target>,
        pos: Option<Pos2>,
        touched: bool,
        clicked: bool,
        back: bool,
        scroll: f32,
        now: f64,
    ) {
        let rows = self.setup_rows();
        let Some(setup) = &mut self.setup else { return };
        let over_notes = pos.is_some_and(|pos| setup.notes_at.contains(pos));
        if scroll != 0.0 && over_notes {
            setup.notes.scroll -= scroll;
        }
        let part = match target {
            Some(Target::Item(index)) => rows.get(index).map(|row| row.part),
            _ => None,
        };
        if setup.editing {
            // Moving the pointer must not take the caret away; a click
            // places it, or ends the typing.
            match (part, pos) {
                (Some(Part::Notes), Some(pos)) if clicked => click_notes(setup, pos),
                _ if clicked || back => self.rest_setup(now),
                _ => {}
            }
            return;
        }
        let Some(part) = part.filter(|_| touched) else {
            return;
        };
        setup.focus = part;
        if part == Part::Notes {
            if clicked && let Some(pos) = pos {
                setup.editing = true;
                click_notes(setup, pos);
            }
        } else if clicked {
            self.change_setup(1, now);
        } else if back && part != Part::Admin {
            self.change_setup(-1, now);
        }
    }

    /// The keys that work on the page, for the footer.
    pub(super) fn setup_hints(&self) -> Vec<(&'static str, &'static str, &'static str)> {
        let Some(setup) = &self.setup else {
            return Vec::new();
        };
        let back = ("B", "Esc", "Back");
        match setup.focus {
            Part::Notes if setup.editing => vec![("B", "Esc", "Done")],
            Part::Notes => vec![("A", "Enter", "Write"), back],
            Part::Admin => vec![("A", "Enter", "Change"), back],
            _ => vec![("D-pad", "\u{2190} \u{2192}", "Change"), back],
        }
    }

    /// What has the focus, for the control hook's report.
    pub(super) fn setup_focused_name(&self) -> Option<String> {
        let setup = self.setup.as_ref()?;
        if setup.focus == Part::Notes {
            return Some(format!("Setup of {}: notes, editing {}", setup.name, setup.editing));
        }
        self.setup_rows()
            .into_iter()
            .find(|row| row.part == setup.focus)
            .map(|row| format!("Setup of {}: {} ({})", setup.name, row.title, row.value))
    }

    pub(super) fn draw_setup(&mut self, frame: &Frame<'_>) {
        let rows = self.setup_rows();
        let Some(setup) = &mut self.setup else { return };
        let painter = frame.clipped();
        let theme = frame.theme;
        let area = frame.area;
        let left = Rect::from_min_max(
            area.min,
            Pos2::new(area.right() - NOTES_WIDTH - GAP, area.bottom()),
        );
        w::text_elided(
            &painter,
            Pos2::new(left.left(), left.top() + 14.0),
            left.width(),
            &setup.name,
            w::font(type_size::TITLE, Weight::Semibold),
            frame.c(theme.ink),
        );
        let on = rows.iter().filter(|row| row.on && row.part != Part::Percent).count();
        let said = keeper::news(&setup.game).unwrap_or_else(|| match on {
            0 => "Nothing changes until you turn it on".to_owned(),
            on => format!("{on} of 4 on"),
        });
        w::text_elided(
            &painter,
            Pos2::new(left.left(), left.top() + 38.0),
            left.width(),
            &said,
            w::font(type_size::SMALL, Weight::Regular),
            frame.c(theme.mid),
        );
        let top = left.top() + 58.0;
        for (index, row) in rows.iter().enumerate().filter(|(_, row)| row.part != Part::Notes) {
            let rect = Rect::from_min_size(
                Pos2::new(left.left(), top + index as f32 * ROW_STEP),
                Vec2::new(left.width(), ROW),
            );
            let focused = row.part == setup.focus;
            let f = self
                .springs
                .value(w::key("setup", row.part as usize), if focused { 1.0 } else { 0.0 }, frame.dt);
            painter.rect_filled(rect, radius::ROW, frame.c(lerp_color(theme.raised, theme.selected, f)));
            row_edge(&painter, frame, rect, f);
            let ink = if row.usable { theme.ink } else { theme.low };
            let value_room = 190.0;
            let words = Pos2::new(rect.left() + 14.0, rect.center().y);
            let room = rect.width() - value_room - 34.0;
            w::text_elided(
                &painter,
                words - Vec2::new(0.0, 9.0),
                room,
                row.title,
                w::font(type_size::BODY, Weight::Semibold),
                frame.c(ink),
            );
            w::text_elided(
                &painter,
                words + Vec2::new(0.0, 10.0),
                room,
                &row.note,
                w::font(type_size::SMALL, Weight::Regular),
                frame.c(theme.mid),
            );
            // The value, held between two arrows while it can be stepped.
            let font = w::font(type_size::SMALL, if row.on { Weight::Semibold } else { Weight::Regular });
            let colour = if row.on && row.usable { theme.ink } else { theme.mid };
            let steps = focused && row.usable && row.part != Part::Admin;
            let mut job =
                egui::text::LayoutJob::simple_singleline(row.value.clone(), font.clone(), frame.c(colour));
            job.wrap = egui::text::TextWrapping::truncate_at_width(value_room - 28.0);
            let value = painter.layout_job(job);
            let right = rect.right() - 14.0 - if steps { 14.0 } else { 0.0 };
            let at = Pos2::new(right - value.size().x, rect.center().y - value.size().y / 2.0);
            if steps {
                for (x, arrow) in [(at.x - 10.0, "\u{2039}"), (right + 10.0, "\u{203a}")] {
                    w::text(
                        &painter,
                        Pos2::new(x, rect.center().y - 1.0),
                        Align2::CENTER_CENTER,
                        arrow,
                        w::font(type_size::BODY, Weight::Semibold),
                        frame.c(frame.accent),
                    );
                }
            }
            painter.galley(at, value, frame.c(colour));
            self.hits.push(Hit { rect, target: Target::Item(index) });
        }
        let foot = w::font(type_size::SMALL, Weight::Regular);
        w::text_elided(
            &painter,
            Pos2::new(left.left(), area.bottom() - 10.0),
            left.width(),
            "Everything goes back when the game closes, or when Tiddy does.",
            foot.clone(),
            frame.c(theme.mid),
        );

        // The notes.
        let x = area.right() - NOTES_WIDTH;
        w::text(
            &painter,
            Pos2::new(x, left.top() + 38.0),
            Align2::LEFT_CENTER,
            "Notes for this game",
            foot.clone(),
            frame.c(theme.mid),
        );
        w::text(
            &painter,
            Pos2::new(x, area.bottom() - 10.0),
            Align2::LEFT_CENTER,
            "Saved on this PC only.",
            foot,
            frame.c(theme.mid),
        );
        let sheet = Rect::from_min_max(Pos2::new(x, top), Pos2::new(area.right(), area.bottom() - 28.0));
        let focused = setup.focus == Part::Notes;
        painter.rect_filled(
            sheet,
            radius::ROW,
            frame.c(if focused { theme.selected } else { theme.raised }),
        );
        if setup.editing {
            painter.rect_stroke(
                sheet,
                radius::ROW,
                Stroke::new(1.5, frame.c(frame.accent)),
                StrokeKind::Inside,
            );
        } else if focused {
            row_edge(&painter, frame, sheet, 1.0);
        }
        let page = sheet.shrink(NOTES_PAD);
        let font = w::font(type_size::BODY, Weight::Regular);
        let empty = setup.notes.text().is_empty();
        if empty && !setup.editing {
            let hint = painter.layout(
                "Nothing yet. Click here to write.".to_owned(),
                font.clone(),
                frame.c(theme.low),
                page.width(),
            );
            painter.galley(page.min, hint, frame.c(theme.low));
        }
        let text = painter.layout(setup.notes.text().to_owned(), font, frame.c(theme.ink), page.width());
        let caret = setup.notes.show(text.clone(), page.height(), setup.editing);
        setup.notes_at = page;
        let inside = painter.with_clip_rect(painter.clip_rect().intersect(page.expand2(Vec2::new(4.0, 2.0))));
        let origin = page.min - Vec2::new(0.0, setup.notes.scroll);
        inside.galley(origin, text, frame.c(theme.ink));
        if setup.editing {
            let caret = Rect::from_min_size(
                origin + caret.min.to_vec2(),
                Vec2::new(1.5, caret.height().max(16.0)),
            );
            inside.rect_filled(caret, 0.0, frame.c(theme.ink));
        }
        if let Some(index) = rows.iter().position(|row| row.part == Part::Notes) {
            self.hits.push(Hit { rect: sheet, target: Target::Item(index) });
        }
    }

    /// Whether the page can be opened from here: a game has the focus on
    /// Home or in the Library.
    pub(super) fn setup_offered(&self) -> bool {
        self.setup.is_none()
            && matches!(self.browse.screen, Screen::Home | Screen::Library)
            && matches!(self.focused_item(), Some((_, ItemRef::Game(_))))
    }
}

fn click_notes(setup: &mut Setup, pos: Pos2) {
    let at = pos - setup.notes_at.min + Vec2::new(0.0, setup.notes.scroll);
    setup.notes.click(at);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_go_round_both_ways() {
        let choices = [None, Some(1), Some(2)];
        assert_eq!(choice(&choices, &None, 1), Some(1));
        assert_eq!(choice(&choices, &None, -1), Some(2));
        assert_eq!(choice(&choices, &Some(2), 1), None);
        // One that has gone counts as the first.
        assert_eq!(choice(&choices, &Some(9), 1), Some(1));
    }

    #[test]
    fn a_volume_steps_in_fives_and_stops_at_the_ends() {
        assert_eq!(percent_step(45, 1), 50);
        assert_eq!(percent_step(45, -1), 40);
        assert_eq!(percent_step(0, -1), 0);
        assert_eq!(percent_step(95, 1), 95);
    }

    #[test]
    fn the_rows_and_the_notes_fit_the_panel() {
        let panel = Rect::from_min_size(Pos2::ZERO, super::super::geometry::PANEL);
        let area = super::super::panel::content_area(panel);
        // Five rows at most, above the line at the foot.
        assert!(58.0 + 4.0 * ROW_STEP + ROW < area.height() - 20.0);
        assert!(area.width() - NOTES_WIDTH - GAP > 400.0);
    }
}
