//! The Sound tab: which output this PC's sound comes out of, and the volume
//! of everything, of each app and of the microphone.

use eframe::egui::{self, Align2, Pos2, Rect, Vec2};

use super::PillApp;
use super::hit::{Hit, Target};
use super::panel::{Frame, lerp_color, row_edge};
use super::state::Phase;
use crate::mixer::{Line, Mix, Mixer, News};
use crate::pad::Nav;
use crate::profiles::program_title;
use crate::sound::{Change, Level};
use crate::ui::icons::{self, Icon};
use crate::ui::screens::Screen;
use crate::ui::theme::{radius, type_size};
use crate::ui::widgets::{self as w, Weight};

/// The width of the list of outputs, and the space beside it.
pub(super) const OUTPUTS_WIDTH: f32 = 300.0;
pub(super) const GAP: f32 = 20.0;
/// The height of a row, and from one to the next.
pub(super) const ROW: f32 = 50.0;
pub(super) const ROW_STEP: f32 = 56.0;
/// Where the rows begin, below the tab's name and the lists' labels.
pub(super) const TOP: f32 = 58.0;
/// The most rows a list shows at once; a longer one scrolls.
pub(super) const ROOM: usize = 7;
/// Set apart from the rest: the microphone is not something heard.
const MICROPHONE_GAP: f32 = 12.0;
/// The slider within a row: where it begins, and what it leaves free at
/// the end for the percentage and the speaker.
pub(super) const TRACK_LEFT: f32 = 134.0;
pub(super) const TRACK_RIGHT: f32 = 112.0;
/// One press of an arrow, in percent.
const STEP: u8 = 5;
/// How long a volume shows as it was set, before what Windows says counts
/// again, in seconds. Until then an older answer would pull it back.
pub(super) const HOLD: f64 = 0.4;

/// What the focus can be on.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Spot {
    /// An output, by its identifier.
    Output(String),
    Line(Line),
    /// The names of the tab's two pages.
    Page,
}

/// The tab while it is on screen.
pub(super) struct SoundTab {
    mixer: Mixer,
    /// How Windows last said it is. `None` until it has been read.
    pub(super) mix: Option<Mix>,
    /// The outputs in the order they were first shown, so that choosing one
    /// does not move it from under the pointer.
    order: Vec<String>,
    focus: Spot,
    /// The first row shown of each list.
    first: [usize; 2],
    /// A volume just set, and until when it is shown as set.
    held: Option<(Line, Level, f64)>,
    dragging: Option<Line>,
    /// Where the sliders and the speakers were last drawn.
    tracks: Vec<(Line, Rect)>,
    speakers: Vec<(Line, Rect)>,
}

impl SoundTab {
    pub(super) fn focus_page(&mut self) {
        self.focus = Spot::Page;
    }

    fn outputs(&self) -> impl Iterator<Item = &crate::profiles::Output> {
        let outputs = self.mix.as_ref().map_or(&[][..], |mix| &mix.outputs);
        self.order
            .iter()
            .filter_map(|id| outputs.iter().find(|output| output.id == *id))
    }

    fn lines(&self) -> impl Iterator<Item = &Line> {
        self.mix
            .iter()
            .flat_map(|mix| &mix.lines)
            .map(|(line, _)| line)
    }

    /// The level to show for `line`.
    fn level(&self, line: &Line, now: f64) -> Level {
        if let Some((held, level, until)) = &self.held
            && held == line
            && (now < *until || self.dragging.as_ref() == Some(line))
        {
            return *level;
        }
        self.mix
            .as_ref()
            .and_then(|mix| mix.level(line))
            .unwrap_or(Level {
                percent: 0,
                muted: false,
            })
    }

    /// Sets `line`, unless it is set so already.
    fn set(&mut self, line: Line, to: Level, now: f64) {
        if self.level(&line, now) == to {
            return;
        }
        self.mixer.set(line.clone(), to);
        self.held = Some((line, to, now + HOLD));
    }

    fn take(&mut self, mix: Mix) {
        if self.mix.is_none() {
            // The one in use first, beside the first volume.
            let in_use = |id: &String| *id != mix.in_use[1];
            self.order = mix.outputs.iter().map(|output| output.id.clone()).collect();
            self.order.sort_by_key(in_use);
        }
        for output in &mix.outputs {
            if !self.order.contains(&output.id) {
                self.order.push(output.id.clone());
            }
        }
        self.mix = Some(mix);
        // What had the focus may be gone.
        let there = match &self.focus {
            Spot::Output(id) => self.outputs().any(|output| output.id == *id),
            Spot::Line(line) => self.lines().any(|known| known == line),
            Spot::Page => true,
        };
        if !there {
            let first = self.lines().next().cloned().map(Spot::Line);
            let first = first.or_else(|| {
                self.outputs()
                    .next()
                    .map(|output| Spot::Output(output.id.clone()))
            });
            self.focus = first.unwrap_or(Spot::Line(Line::Everything));
        }
        if let Some(line) = &self.dragging
            && !self.lines().any(|known| known == line)
        {
            self.dragging = None;
        }
    }

    /// Moves the focus `step` rows within its list. Above the first are the
    /// names of the pages.
    fn walk(&mut self, step: isize) {
        let place =
            |at: usize, len: usize| at.saturating_add_signed(step).min(len.saturating_sub(1));
        match &self.focus {
            Spot::Output(id) => {
                let ids: Vec<String> = self.outputs().map(|output| output.id.clone()).collect();
                let at = ids.iter().position(|known| known == id).unwrap_or(0);
                if at == 0 && step < 0 {
                    return self.focus = Spot::Page;
                }
                if let Some(id) = ids.get(place(at, ids.len())) {
                    self.focus = Spot::Output(id.clone());
                }
            }
            Spot::Line(line) => {
                let lines: Vec<Line> = self.lines().cloned().collect();
                let at = lines.iter().position(|known| known == line).unwrap_or(0);
                if at == 0 && step < 0 {
                    return self.focus = Spot::Page;
                }
                if let Some(line) = lines.get(place(at, lines.len())) {
                    self.focus = Spot::Line(line.clone());
                }
            }
            Spot::Page if step > 0 => self.cross(),
            Spot::Page => {}
        }
    }

    /// Moves the focus to the other list: to its first row, or the output
    /// in use.
    fn cross(&mut self) {
        let to = match self.focus {
            Spot::Output(_) | Spot::Page => self.lines().next().cloned().map(Spot::Line),
            Spot::Line(_) => {
                let used = self
                    .mix
                    .as_ref()
                    .map(|mix| mix.in_use[1].clone())
                    .unwrap_or_default();
                let id = self
                    .outputs()
                    .map(|output| &output.id)
                    .find(|id| **id == used);
                id.or_else(|| self.outputs().map(|output| &output.id).next())
                    .cloned()
                    .map(Spot::Output)
            }
        };
        if let Some(to) = to {
            self.focus = to;
        }
    }
}

/// The percentage one press up or down leads to: the next multiple of five.
pub(super) fn stepped(percent: u8, up: bool) -> u8 {
    if up {
        ((percent / STEP + 1) * STEP).min(100)
    } else {
        percent.div_ceil(STEP).saturating_sub(1) * STEP
    }
}

/// The percentage at `x` on a slider.
pub(super) fn percent_at(track: Rect, x: f32) -> u8 {
    ((x - track.left()) / track.width() * 100.0)
        .round()
        .clamp(0.0, 100.0) as u8
}

/// The first row to show so that `focus` is among the `ROOM` shown, moving
/// no further than needed.
pub(super) fn first_shown(first: usize, focus: Option<usize>, len: usize) -> usize {
    let first = match focus {
        Some(focus) => first.min(focus).max((focus + 1).saturating_sub(ROOM)),
        None => first,
    };
    first.min(len.saturating_sub(ROOM))
}

/// An output's name in two parts: what it is called, and what tells it
/// apart. Windows writes "Speakers (Yeti Classic)" for sound hardware, and
/// "2 - ASUS VG249 (AMD Audio Device)" for a display.
pub(super) fn name_parts(name: &str) -> (&str, &str) {
    /// Without a number put before it, as in "2 - " or "2- ".
    fn plain(text: &str) -> &str {
        let rest = text.trim_start_matches(|c: char| c.is_ascii_digit());
        if rest.len() == text.len() {
            return text;
        }
        rest.trim_start()
            .strip_prefix("- ")
            .map_or(text, str::trim_start)
    }
    let Some((kind, device)) = name
        .strip_suffix(')')
        .and_then(|name| name.split_once(" ("))
    else {
        return (name, "");
    };
    let shown = plain(kind);
    if shown.len() < kind.len() {
        (shown, plain(device))
    } else {
        (plain(device), kind)
    }
}

fn title(line: &Line) -> String {
    match line {
        Line::Everything => "Everything".to_owned(),
        Line::App(program) => program_title(program),
        Line::Microphone => "Microphone".to_owned(),
    }
}

impl PillApp {
    /// Starts and ends the tab's thread as the tab comes and goes, and takes
    /// what it has to say.
    pub(super) fn follow_sound(&mut self, ctx: &egui::Context, now: f64) {
        let showing = self.browse.screen == Screen::Sound && self.shell.phase() != Phase::Closed;
        if !(showing && self.shell.wants_open()) {
            self.sound = None;
            return;
        }
        let pretend = self.launch.control.is_some();
        let tab = self.sound.get_or_insert_with(|| {
            let wake = ctx.clone();
            SoundTab {
                mixer: Mixer::start(pretend, move || wake.request_repaint()),
                mix: None,
                order: Vec::new(),
                focus: Spot::Line(Line::Everything),
                first: [0, 0],
                held: None,
                dragging: None,
                tracks: Vec::new(),
                speakers: Vec::new(),
            }
        });
        let mut failed = None;
        while let Ok(news) = tab.mixer.news.try_recv() {
            match news {
                News::Mix(mix) => tab.take(mix),
                News::Failed(error) => {
                    // Show how it is, not how it was meant to be.
                    tab.held = None;
                    failed = Some(error);
                }
            }
        }
        if let Some((_, _, until)) = tab.held {
            if now < until {
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(until - now + 0.01));
            } else if tab.dragging.is_none() {
                tab.held = None;
            }
        }
        if let Some(error) = failed {
            self.complain(error, now);
        }
    }

    /// Whether a slider is being dragged, which keeps the panel open.
    pub(super) fn dragging_volume(&self) -> bool {
        self.sound
            .as_ref()
            .is_some_and(|tab| tab.dragging.is_some())
            || self.others.is_dragging()
    }

    /// One step or action on the tab.
    pub(super) fn sound_act(&mut self, nav: Nav, now: f64) {
        if nav == Nav::Back {
            return self.close(true);
        }
        if self.others.showing {
            return self.others_act(nav, now);
        }
        let Some(tab) = self.sound.as_mut().filter(|tab| tab.mix.is_some()) else {
            return;
        };
        match (nav, tab.focus.clone()) {
            (Nav::Left | Nav::Right | Nav::Accept, Spot::Page) => self.show_others(true),
            (Nav::Up, _) => tab.walk(-1),
            (Nav::Down, _) => tab.walk(1),
            (Nav::Search, _) | (Nav::Right, Spot::Output(_)) => tab.cross(),
            (Nav::Left | Nav::Right, Spot::Line(line)) => {
                let percent = stepped(tab.level(&line, now).percent, nav == Nav::Right);
                tab.set(
                    line,
                    Level {
                        percent,
                        muted: false,
                    },
                    now,
                );
            }
            (Nav::Accept, Spot::Line(line)) => {
                let to = tab.level(&line, now).after(Change::Mute);
                tab.set(line, to, now);
            }
            (Nav::Accept, Spot::Output(id))
                if tab
                    .mix
                    .as_ref()
                    .is_some_and(|mix| mix.in_use.iter().any(|used| *used != id)) =>
            {
                tab.mixer.use_output(id);
            }
            _ => {}
        }
    }

    /// M: the focused volume off or on.
    pub(super) fn sound_mute(&mut self, now: f64) {
        if self.others.showing {
            return self.others_mute(now);
        }
        if self
            .sound
            .as_ref()
            .is_some_and(|tab| matches!(tab.focus, Spot::Line(_)))
        {
            self.sound_act(Nav::Accept, now);
        }
    }

    /// The pointer on the tab.
    pub(super) fn sound_pointer(
        &mut self,
        ctx: &egui::Context,
        target: Option<Target>,
        touched: bool,
        clicked: bool,
        now: f64,
    ) {
        if self.sound.is_none() {
            return;
        }
        if let Some(showing) = Self::sound_page_at(target)
            && !self.dragging_volume()
        {
            if clicked {
                self.show_others(showing);
            }
            return;
        }
        if self.others.showing {
            return self.others_pointer(ctx, target, touched, clicked, now);
        }
        let Some(tab) = &mut self.sound else { return };
        // Not only within the window: a slider follows the pointer past it.
        let (pos, pressed, down) = ctx.input(|i| {
            (
                i.pointer.latest_pos(),
                i.pointer.primary_pressed(),
                i.pointer.primary_down(),
            )
        });
        let Some(pos) = pos else {
            tab.dragging = None;
            return;
        };
        if pressed && target.is_some() {
            let reach = Vec2::new(10.0, 20.0);
            let on = tab
                .tracks
                .iter()
                .find(|(_, track)| track.expand2(reach).contains(pos));
            tab.dragging = on.map(|(line, _)| line.clone());
        }
        if let Some(line) = tab.dragging.clone() {
            if let Some((_, track)) = tab.tracks.iter().find(|(known, _)| *known == line) {
                let percent = percent_at(*track, pos.x);
                tab.focus = Spot::Line(line.clone());
                tab.set(
                    line,
                    Level {
                        percent,
                        muted: false,
                    },
                    now,
                );
            }
            if !down {
                tab.dragging = None;
            }
            return;
        }
        let Some(Target::Item(index)) = target.filter(|_| touched) else {
            return;
        };
        let outputs = tab.outputs().count();
        let spot = if index < outputs {
            tab.outputs()
                .nth(index)
                .map(|output| Spot::Output(output.id.clone()))
        } else {
            tab.lines().nth(index - outputs).cloned().map(Spot::Line)
        };
        let Some(spot) = spot else { return };
        let act = clicked
            && match &spot {
                Spot::Output(_) | Spot::Page => true,
                Spot::Line(line) => tab
                    .speakers
                    .iter()
                    .any(|(known, speaker)| known == line && speaker.contains(pos)),
            };
        tab.focus = spot;
        if act {
            self.sound_act(Nav::Accept, now);
        }
    }

    /// The keys that work on the tab, for the footer.
    pub(super) fn sound_hints(&self) -> Vec<(&'static str, &'static str, &'static str)> {
        if self.others.showing {
            return self.others_hints();
        }
        let close = ("B", "Esc", "Close");
        match self.sound.as_ref().map(|tab| &tab.focus) {
            Some(Spot::Output(_)) => {
                vec![
                    ("A", "Enter", "Use this output"),
                    ("Y", "\u{2192}", "Volumes"),
                    close,
                ]
            }
            Some(Spot::Line(_)) => vec![
                ("D-pad", "\u{2190} \u{2192}", "Volume"),
                ("A", "M", "Mute"),
                ("Y", "F5", "Outputs"),
                close,
            ],
            Some(Spot::Page) => vec![("A", "Enter", "Others hear"), close],
            None => vec![close],
        }
    }

    /// What has the focus, for the control hook's report.
    pub(super) fn sound_focused_name(&self) -> Option<String> {
        if self.others.showing {
            return self.others_focused_name();
        }
        let tab = self.sound.as_ref()?;
        let mix = tab.mix.as_ref()?;
        Some(match &tab.focus {
            Spot::Page => "You hear".to_owned(),
            Spot::Output(id) => {
                let name = mix
                    .outputs
                    .iter()
                    .find(|output| output.id == *id)
                    .map(|output| &output.name);
                let used = if mix.in_use[1] == *id {
                    " (in use)"
                } else {
                    ""
                };
                format!("Output {}{used}", name.map_or("", String::as_str))
            }
            Spot::Line(line) => {
                let level = tab.level(line, self.time);
                let muted = if level.muted { ", muted" } else { "" };
                format!("{} {}%{muted}", title(line), level.percent)
            }
        })
    }

    pub(super) fn draw_sound(&mut self, frame: &Frame<'_>, now: f64) {
        let painter = frame.clipped();
        let theme = frame.theme;
        let area = frame.area;
        let small = || w::font(type_size::SMALL, Weight::Regular);
        let left = Rect::from_min_size(area.min, Vec2::new(OUTPUTS_WIDTH, area.height()));
        let right = Rect::from_min_max(Pos2::new(left.right() + GAP, area.top()), area.max);
        w::text(
            &painter,
            Pos2::new(area.left(), area.top() + 14.0),
            Align2::LEFT_CENTER,
            "Sound",
            w::font(type_size::TITLE, Weight::Semibold),
            frame.c(theme.ink),
        );
        let on_name = self.sound.as_ref().is_some_and(|tab| tab.focus == Spot::Page);
        self.draw_sound_pages(frame, on_name);
        if self.others.showing {
            return self.draw_others(frame, now);
        }
        let Some(tab) = &mut self.sound else { return };
        tab.tracks.clear();
        tab.speakers.clear();
        let Some(mix) = tab.mix.clone() else {
            return;
        };
        let outputs: Vec<_> = tab.outputs().cloned().collect();
        let place = |spot: &Spot| match spot {
            Spot::Output(id) => (outputs.iter().position(|output| output.id == *id), None),
            Spot::Page => (None, None),
            Spot::Line(line) => (None, mix.lines.iter().position(|(known, _)| known == line)),
        };
        let (at_output, at_line) = place(&tab.focus);
        tab.first = [
            first_shown(tab.first[0], at_output, outputs.len()),
            first_shown(tab.first[1], at_line, mix.lines.len()),
        ];
        let label = |x: f32, text: &str, len: usize| {
            let text = if len > ROOM {
                format!("{text} \u{b7} {len}, more below or above")
            } else {
                text.to_owned()
            };
            let at = Pos2::new(x, area.top() + 38.0);
            w::text(
                &painter,
                at,
                Align2::LEFT_CENTER,
                &text,
                small(),
                frame.c(theme.mid),
            );
        };
        label(left.left(), "Comes out of", outputs.len());
        label(right.left(), "Volume", mix.lines.len());

        let mut ground = |index: usize, rect: Rect, focused: bool| {
            let f = self.springs.value(
                w::key("sound", index),
                if focused { 1.0 } else { 0.0 },
                frame.dt,
            );
            painter.rect_filled(
                rect,
                radius::ROW,
                frame.c(lerp_color(theme.raised, theme.selected, f)),
            );
            row_edge(&painter, frame, rect, f);
            self.hits.push(Hit {
                rect,
                target: Target::Item(index),
            });
        };

        for (row, (index, output)) in outputs
            .iter()
            .enumerate()
            .skip(tab.first[0])
            .take(ROOM)
            .enumerate()
        {
            let rect = Rect::from_min_size(
                Pos2::new(left.left(), area.top() + TOP + row as f32 * ROW_STEP),
                Vec2::new(left.width(), ROW),
            );
            ground(index, rect, at_output == Some(index));
            let used = mix.in_use[1] == output.id;
            let state = if used {
                "In use"
            } else if mix.in_use[2] == output.id {
                "For calls"
            } else {
                ""
            };
            let (name, note) = name_parts(&output.name);
            let words = Pos2::new(rect.left() + 14.0, rect.center().y);
            let room = rect.width() - 28.0 - if state.is_empty() { 0.0 } else { 66.0 };
            let (name_at, note_at) = if note.is_empty() {
                (0.0, 0.0)
            } else {
                (-9.0, 10.0)
            };
            w::text_elided(
                &painter,
                words + Vec2::new(0.0, name_at),
                room,
                name,
                w::font(type_size::BODY, Weight::Semibold),
                frame.c(theme.ink),
            );
            w::text_elided(
                &painter,
                words + Vec2::new(0.0, note_at),
                room,
                note,
                small(),
                frame.c(theme.mid),
            );
            w::text(
                &painter,
                Pos2::new(rect.right() - 14.0, rect.center().y),
                Align2::RIGHT_CENTER,
                state,
                w::font(type_size::SMALL, Weight::Semibold),
                frame.c(theme.ink),
            );
        }

        let mut y = area.top() + TOP;
        for (index, (line, _)) in mix.lines.iter().enumerate().skip(tab.first[1]).take(ROOM) {
            if *line == Line::Microphone && index > tab.first[1] {
                y += MICROPHONE_GAP;
            }
            let rect =
                Rect::from_min_size(Pos2::new(right.left(), y), Vec2::new(right.width(), ROW));
            y += ROW_STEP;
            ground(outputs.len() + index, rect, at_line == Some(index));
            let level = tab.level(line, now);
            let ink = if level.muted { theme.low } else { theme.ink };
            let middle = rect.center().y;
            w::text_elided(
                &painter,
                Pos2::new(rect.left() + 14.0, middle),
                TRACK_LEFT - 28.0,
                &title(line),
                w::font(type_size::BODY, Weight::Semibold),
                frame.c(ink),
            );
            let track = Rect::from_min_max(
                Pos2::new(rect.left() + TRACK_LEFT, middle - 2.0),
                Pos2::new(rect.right() - TRACK_RIGHT, middle + 2.0),
            );
            let x = track.left() + track.width() * f32::from(level.percent.min(100)) / 100.0;
            painter.rect_filled(track, 2.0, frame.c(theme.line));
            let filled = Rect::from_min_max(track.min, Pos2::new(x, track.bottom()));
            painter.rect_filled(
                filled,
                2.0,
                frame.c(if level.muted { theme.low } else { frame.accent }),
            );
            if !level.muted {
                painter.circle_filled(Pos2::new(x, middle), 7.0, frame.c(theme.ink));
            }
            let said = if level.muted {
                "Muted".to_owned()
            } else {
                format!("{}%", level.percent)
            };
            w::text(
                &painter,
                Pos2::new(rect.right() - 48.0, middle),
                Align2::RIGHT_CENTER,
                &said,
                small(),
                frame.c(ink),
            );
            let speaker = Pos2::new(rect.right() - 23.0, middle);
            let icon = match (line, level.muted) {
                (Line::Microphone, _) => Icon::Microphone,
                (_, true) => Icon::Muted,
                (_, false) => Icon::Sound,
            };
            icons::draw(&painter, icon, speaker, 18.0, frame.c(ink));
            tab.tracks.push((line.clone(), track));
            tab.speakers.push((
                line.clone(),
                Rect::from_center_size(speaker, Vec2::new(44.0, ROW)),
            ));
        }
        let foot = if outputs.is_empty() {
            "This PC has no sound output that is on."
        } else {
            "Apps show here while they have sound open."
        };
        w::text(
            &painter,
            Pos2::new(area.left(), area.bottom() - 8.0),
            Align2::LEFT_CENTER,
            foot,
            small(),
            frame.c(theme.mid),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_press_moves_a_volume_to_the_next_multiple_of_five() {
        assert_eq!([stepped(62, true), stepped(62, false)], [65, 60]);
        assert_eq!([stepped(60, true), stepped(60, false)], [65, 55]);
        assert_eq!([stepped(100, true), stepped(98, true)], [100, 100]);
        assert_eq!([stepped(0, false), stepped(3, false)], [0, 0]);
    }

    #[test]
    fn a_slider_follows_the_pointer_and_stops_at_its_ends() {
        let track = Rect::from_min_size(Pos2::new(100.0, 0.0), Vec2::new(200.0, 4.0));
        assert_eq!(percent_at(track, 200.0), 50);
        assert_eq!(percent_at(track, 20.0), 0);
        assert_eq!(percent_at(track, 900.0), 100);
    }

    #[test]
    fn a_long_list_scrolls_only_as_far_as_the_focus_needs() {
        assert_eq!(first_shown(0, Some(3), 5), 0);
        assert_eq!(first_shown(0, Some(6), 12), 0);
        assert_eq!(first_shown(0, Some(7), 12), 1);
        assert_eq!(first_shown(4, Some(5), 12), 4);
        assert_eq!(first_shown(4, Some(2), 12), 2);
        // The list became shorter.
        assert_eq!(first_shown(5, None, 8), 1);
        assert_eq!(first_shown(5, None, 3), 0);
    }

    #[test]
    fn an_output_is_named_by_what_tells_it_apart() {
        assert_eq!(
            name_parts("Speakers (MOONDROP Rays)"),
            ("MOONDROP Rays", "Speakers")
        );
        assert_eq!(
            name_parts("2 - ASUS VG249Q1A (2- AMD High Definition Audio Device)"),
            ("ASUS VG249Q1A", "AMD High Definition Audio Device")
        );
        assert_eq!(
            name_parts("Speakers (2- USB Audio)"),
            ("USB Audio", "Speakers")
        );
        assert_eq!(name_parts("Unnamed output"), ("Unnamed output", ""));
        assert_eq!(name_parts("3D Sound (Card)"), ("Card", "3D Sound"));
    }

    #[test]
    fn a_full_list_with_a_microphone_fits_above_the_foot() {
        let panel = Rect::from_min_size(Pos2::ZERO, super::super::geometry::PANEL);
        let area = super::super::panel::content_area(panel);
        let bottom = TOP + (ROOM - 1) as f32 * ROW_STEP + ROW + MICROPHONE_GAP;
        assert!(
            bottom <= area.height() - 18.0,
            "{bottom} of {}",
            area.height()
        );
        assert!(area.width() - OUTPUTS_WIDTH - GAP - TRACK_LEFT - TRACK_RIGHT > 150.0);
    }
}
