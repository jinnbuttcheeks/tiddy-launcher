//! "Others hear" on the Sound tab: what goes into the virtual microphone,
//! and the sign on the pill that something does. The volumes of what is
//! heard here are the tab's other page.

use eframe::egui::{self, Align2, Color32, Painter, Pos2, Rect, Vec2};

use super::PillApp;
use super::hit::{Hit, Target};
use super::panel::{Frame, lerp_color, row_edge};
use super::sound_tab::{
    GAP, HOLD, OUTPUTS_WIDTH, ROOM, ROW, ROW_STEP, TOP, TRACK_LEFT, TRACK_RIGHT, first_shown,
    name_parts, percent_at, stepped,
};
use crate::mixer::Line;
use crate::pad::Nav;
use crate::profiles::program_title;
use crate::router::may_send;
use crate::router::service::{Ready, Service, State};
use crate::sound::{Change, Level};
use crate::ui::icons::{self, Icon};
use crate::ui::theme::{radius, type_size};
use crate::ui::widgets::{self as w, Weight};

/// The colour that says others hear an app. No look uses it otherwise.
pub(super) const SENDING: Color32 = Color32::from_rgb(255, 128, 64);
/// The places of the two names at the top of the tab, among its targets.
const PAGES: [usize; 2] = [usize::MAX - 1, usize::MAX];
/// The switch at the end of a row.
const SWITCH: Vec2 = Vec2::new(34.0, 20.0);

/// A row of the list on the right.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Row {
    /// Whether anything is sent at all.
    Whole,
    /// Opens Windows' own settings, while the virtual microphone needs them.
    Fix,
    Voice,
    App(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Spot {
    /// The names of the two pages.
    Page,
    /// A microphone to be the voice, or none.
    Microphone(Option<String>),
    Row(Row),
}

/// The page, and the service behind it, which outlives the panel while
/// something is sent.
pub(super) struct Others {
    pub showing: bool,
    service: Option<Service>,
    watching: bool,
    state: State,
    focus: Spot,
    first: [usize; 2],
    held: Option<(Row, Level, f64)>,
    dragging: Option<Row>,
    tracks: Vec<(Row, Rect)>,
    /// Where a row's switch or speaker was last drawn.
    ends: Vec<(Row, Rect)>,
    /// The last trouble already told.
    told: u32,
    /// Trouble nobody could see yet, because the panel was closed.
    unsaid: Option<String>,
}

impl Default for Others {
    fn default() -> Self {
        Self {
            showing: false,
            service: None,
            watching: false,
            state: State::default(),
            focus: Spot::Row(Row::Whole),
            first: [0, 0],
            held: None,
            dragging: None,
            tracks: Vec::new(),
            ends: Vec::new(),
            told: 0,
            unsaid: None,
        }
    }
}

impl Others {
    pub(super) fn is_dragging(&self) -> bool {
        self.dragging.is_some()
    }

    /// Test hook: has a test copy act as if the virtual microphone were
    /// set up. It still sends nothing.
    pub(super) fn pretend_ready(&self) {
        if let Some(service) = &self.service {
            service.pretend_ready();
        }
    }

    /// Takes what the service has to say, and lets it go once it is of no
    /// more use. Why it ended by itself is kept in `unsaid` before that.
    fn take(&mut self, on_screen: bool) {
        let Some(service) = &self.service else {
            return;
        };
        self.state = service.state();
        if self.watching != on_screen {
            self.watching = on_screen;
            service.watch(on_screen);
        }
        let (count, why) = &self.state.trouble;
        if *count != self.told {
            self.told = *count;
            self.unsaid = Some(why.clone());
        }
        if !on_screen && !self.state.on {
            self.service = None;
        }
    }

    fn voices(&self) -> Vec<Option<String>> {
        let all = self.state.microphones.iter().map(|(id, _)| Some(id.clone()));
        std::iter::once(None).chain(all).collect()
    }

    fn level(&self, row: &Row, now: f64) -> Level {
        if let Some((held, level, until)) = &self.held
            && held == row
            && (now < *until || self.dragging.as_ref() == Some(row))
        {
            return *level;
        }
        match row {
            Row::App(program) => self.state.level(program),
            _ => self.state.voice_level,
        }
    }

    fn set(&mut self, row: Row, to: Level, now: f64) {
        if self.level(&row, now) == to {
            return;
        }
        let Some(service) = &self.service else { return };
        match &row {
            Row::Voice => service.voice_level(to),
            Row::App(program) => service.level(program.clone(), to),
            Row::Whole | Row::Fix => return,
        }
        self.held = Some((row, to, now + HOLD));
    }

    /// Moves the focus `step` rows; above the first are the pages' names.
    fn walk(&mut self, step: isize, rows: &[Row]) {
        let spots: Vec<Spot> = match &self.focus {
            Spot::Microphone(_) => self.voices().into_iter().map(Spot::Microphone).collect(),
            _ => rows.iter().cloned().map(Spot::Row).collect(),
        };
        let at = match self.focus {
            Spot::Page => 0,
            _ => 1 + spots.iter().position(|spot| *spot == self.focus).unwrap_or(0),
        };
        let to = at.saturating_add_signed(step).min(spots.len());
        self.focus = match to.checked_sub(1) {
            Some(place) => spots[place].clone(),
            None => Spot::Page,
        };
    }
}

/// The rows there are: first whether anything is sent, then the voice, then
/// every app that may be sent and has sound open, and those being sent.
fn rows(state: &State, programs: &[&str]) -> Vec<Row> {
    match state.ready {
        // What is on can always be turned off here.
        _ if state.on => {}
        Ready::Looking | Ready::Missing => return Vec::new(),
        Ready::Unmatched => return vec![Row::Fix],
        Ready::Yes => {}
    }
    let mut apps: Vec<&str> = programs
        .iter()
        .copied()
        .filter(|program| may_send(program))
        .chain(state.apps.iter().map(|app| app.program.as_str()))
        .collect();
    apps.sort_unstable();
    apps.dedup();
    let apps = apps.into_iter().map(|program| Row::App(program.to_owned()));
    [Row::Whole, Row::Voice].into_iter().chain(apps).collect()
}

/// What the pill says is sent, and whether an app is.
fn sign(state: &State) -> Option<(String, bool)> {
    if !state.on {
        return None;
    }
    let level = state.voice_level;
    let voice = state.voice.is_some() && !state.voice_gone && !level.muted && level.percent > 0;
    let text = match &state.apps[..] {
        _ if state.muted => "Others hear nothing".to_owned(),
        [] if !voice => "Others hear nothing".to_owned(),
        [] => "Microphone on".to_owned(),
        [one] => format!("Sending {}", program_title(&one.program)),
        more => format!("Sending {} apps", more.len()),
    };
    Some((text, state.apps_heard()))
}

fn title(row: &Row) -> String {
    match row {
        Row::Whole => "Send".to_owned(),
        Row::Fix => "Open the settings".to_owned(),
        Row::Voice => "Your voice".to_owned(),
        Row::App(program) => program_title(program),
    }
}

/// Windows' own window for microphones, where a format can be chosen.
fn open_windows_settings() -> Result<(), String> {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_owned());
    std::process::Command::new(format!(r"{root}\System32\control.exe"))
        .arg("mmsys.cpl,,1")
        .spawn()
        .map(drop)
        .map_err(|error| format!("Windows' sound settings could not be opened: {error}"))
}

impl PillApp {
    fn others_rows(&self) -> Vec<Row> {
        let mix = self.sound.as_ref().and_then(|tab| tab.mix.as_ref());
        let programs: Vec<&str> = mix
            .iter()
            .flat_map(|mix| &mix.lines)
            .filter_map(|(line, _)| match line {
                Line::App(program) => Some(program.as_str()),
                _ => None,
            })
            .collect();
        rows(&self.others.state, &programs)
    }

    /// Has the service there while the page is on screen or something is
    /// sent, and takes what it has to say.
    pub(super) fn follow_others(&mut self, ctx: &egui::Context, now: f64) {
        let on_screen = self.others.showing && self.sound.is_some();
        if on_screen && self.others.service.is_none() {
            let wake = ctx.clone();
            self.others.service = Some(Service::start(
                self.launch.control.is_some(),
                &self.settings.mute_sent_hotkey,
                &self.others.state,
                move || wake.request_repaint(),
            ));
            self.others.watching = true;
            self.others.told = 0;
        }
        let others = &mut self.others;
        if !on_screen {
            others.dragging = None;
            others.held = None;
        }
        others.take(on_screen);
        // Messages are part of the panel, so one waits until it is open.
        if self.shell.wants_open()
            && let Some(why) = self.others.unsaid.take()
        {
            self.complain(why, now);
        }
        let others = &mut self.others;
        if others.service.is_none() {
            return;
        }
        if let Some((_, _, until)) = others.held {
            if now < until {
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(until - now + 0.01));
            } else if others.dragging.is_none() {
                others.held = None;
            }
        }
        // What had the focus may be gone.
        let rows = self.others_rows();
        let there = match &self.others.focus {
            Spot::Page => true,
            Spot::Microphone(id) => self.others.voices().contains(id),
            Spot::Row(row) => rows.contains(row),
        };
        if !there {
            self.others.focus = rows.first().cloned().map_or(Spot::Page, Spot::Row);
        }
        if let Some(row) = &self.others.dragging
            && !rows.contains(row)
        {
            self.others.dragging = None;
        }
    }

    /// What is sent, in a few words, and whether an app is.
    pub(super) fn sending_sign(&self) -> Option<(String, bool)> {
        self.others.service.as_ref()?;
        sign(&self.others.state)
    }

    /// Goes to the page of what others hear, or to that of what is heard
    /// here, with the focus on its name.
    pub(super) fn show_others(&mut self, showing: bool) {
        self.others.showing = showing;
        self.others.focus = Spot::Page;
        if let Some(tab) = &mut self.sound {
            tab.focus_page();
        }
    }

    pub(super) fn others_act(&mut self, nav: Nav, now: f64) {
        let rows = self.others_rows();
        let others = &mut self.others;
        match (nav, others.focus.clone()) {
            (Nav::Up, _) => others.walk(-1, &rows),
            (Nav::Down, _) => others.walk(1, &rows),
            (Nav::Left | Nav::Right | Nav::Accept, Spot::Page) => self.show_others(false),
            (Nav::Search, Spot::Microphone(_) | Spot::Page) | (Nav::Right, Spot::Microphone(_)) => {
                if let Some(first) = rows.first() {
                    others.focus = Spot::Row(first.clone());
                }
            }
            (Nav::Search, Spot::Row(_)) | (Nav::Left, Spot::Row(Row::Whole | Row::Fix)) => {
                others.focus = Spot::Microphone(others.state.voice.clone());
            }
            (Nav::Left | Nav::Right, Spot::Row(row @ (Row::Voice | Row::App(_)))) => {
                let percent = stepped(others.level(&row, now).percent, nav == Nav::Right);
                let to = Level {
                    percent,
                    muted: false,
                };
                others.set(row, to, now);
            }
            (Nav::Accept, Spot::Microphone(id)) => {
                if let Some(service) = &others.service {
                    service.voice(id);
                }
            }
            (Nav::Accept, Spot::Row(row)) => self.others_press(row, now),
            _ => {}
        }
    }

    fn others_press(&mut self, row: Row, now: f64) {
        let others = &mut self.others;
        let Some(service) = &others.service else {
            return;
        };
        match row {
            // Muted, it says so, and the first press is to be heard again.
            Row::Whole if others.state.on && others.state.muted => service.mute(),
            Row::Whole if others.state.on => service.turn_off(),
            Row::Whole => service.turn_on(),
            Row::Voice => {
                let to = others.level(&row, now).after(Change::Mute);
                others.set(row, to, now);
            }
            Row::App(program) if others.state.sent(&program).is_some() => service.unsend(program),
            Row::App(program) if others.state.on => service.send(program),
            Row::App(_) => self.say("Turn on Send first", now),
            Row::Fix if self.launch.control.is_some() => {
                self.say("A test copy does not open Windows' settings", now);
            }
            Row::Fix => match open_windows_settings() {
                // Out of the way of the window that opens.
                Ok(()) => self.close(false),
                Err(error) => self.complain(error, now),
            },
        }
    }

    /// M: the focused sound, or all of it, off or on for others.
    pub(super) fn others_mute(&mut self, now: f64) {
        let others = &mut self.others;
        match others.focus.clone() {
            Spot::Row(row @ (Row::Voice | Row::App(_))) => {
                let to = others.level(&row, now).after(Change::Mute);
                others.set(row, to, now);
            }
            _ => {
                if let Some(service) = &others.service {
                    service.mute();
                }
            }
        }
    }

    pub(super) fn others_pointer(
        &mut self,
        ctx: &egui::Context,
        target: Option<Target>,
        touched: bool,
        clicked: bool,
        now: f64,
    ) {
        let (pos, pressed, down) = ctx.input(|i| {
            (
                i.pointer.latest_pos(),
                i.pointer.primary_pressed(),
                i.pointer.primary_down(),
            )
        });
        let others = &mut self.others;
        let Some(pos) = pos else {
            others.dragging = None;
            return;
        };
        if pressed && target.is_some() {
            let reach = Vec2::new(10.0, 20.0);
            let on = others
                .tracks
                .iter()
                .find(|(_, track)| track.expand2(reach).contains(pos));
            others.dragging = on.map(|(row, _)| row.clone());
        }
        if let Some(row) = others.dragging.clone() {
            if let Some((_, track)) = others.tracks.iter().find(|(known, _)| *known == row) {
                let percent = percent_at(*track, pos.x);
                others.focus = Spot::Row(row.clone());
                let to = Level {
                    percent,
                    muted: false,
                };
                others.set(row, to, now);
            }
            if !down {
                others.dragging = None;
            }
            return;
        }
        let Some(Target::Item(index)) = target.filter(|_| touched) else {
            return;
        };
        let voices = others.voices();
        let (spot, act) = if let Some(id) = voices.get(index) {
            (Spot::Microphone(id.clone()), true)
        } else {
            let Some(row) = self.others_rows().get(index - voices.len()).cloned() else {
                return;
            };
            let on_end = self
                .others
                .ends
                .iter()
                .any(|(known, end)| *known == row && end.contains(pos));
            let act = on_end || matches!(row, Row::Whole | Row::Fix);
            (Spot::Row(row), act)
        };
        self.others.focus = spot;
        if clicked && act {
            self.others_act(Nav::Accept, now);
        }
    }

    pub(super) fn others_hints(&self) -> Vec<(&'static str, &'static str, &'static str)> {
        let close = ("B", "Esc", "Close");
        let state = &self.others.state;
        let volume = ("D-pad", "\u{2190} \u{2192}", "Volume");
        match &self.others.focus {
            Spot::Page => vec![("A", "Enter", "You hear"), close],
            Spot::Microphone(_) => vec![("A", "Enter", "Use this microphone"), close],
            Spot::Row(Row::Fix) => vec![("A", "Enter", "Open"), close],
            Spot::Row(Row::Whole) if state.on && state.muted => {
                vec![("A", "Enter", "Be heard again"), close]
            }
            Spot::Row(Row::Whole) if state.on => {
                vec![("A", "Enter", "Stop sending"), ("", "M", "Mute all"), close]
            }
            Spot::Row(Row::Whole) => vec![("A", "Enter", "Start sending"), close],
            Spot::Row(Row::Voice) => vec![volume, ("A", "M", "Mute"), close],
            Spot::Row(Row::App(program)) => {
                let does = if state.sent(program).is_some() {
                    "Stop sending it"
                } else {
                    "Send it"
                };
                vec![volume, ("A", "Enter", does), close]
            }
        }
        .into_iter()
        .filter(|(pad, _, _)| !(self.pad_last && pad.is_empty()))
        .collect()
    }

    pub(super) fn others_focused_name(&self) -> Option<String> {
        let others = &self.others;
        let state = &others.state;
        Some(match &others.focus {
            Spot::Page => "Others hear".to_owned(),
            Spot::Microphone(id) => {
                let known = |(known, _): &&(String, String)| Some(known) == id.as_ref();
                let name = state.microphones.iter().find(known);
                let name = name.map_or("No voice", |(_, name)| name);
                let used = if state.voice == *id { " (in use)" } else { "" };
                format!("Voice {name}{used}")
            }
            Spot::Row(Row::Whole) => format!("Send on={} muted={}", state.on, state.muted),
            Spot::Row(Row::Fix) => title(&Row::Fix),
            Spot::Row(row) => {
                let level = others.level(row, self.time);
                let muted = if level.muted { ", muted" } else { "" };
                let sent = match row {
                    Row::App(program) => state.sent(program).is_some(),
                    _ => state.on,
                };
                format!("{} {}%{muted} sent={sent}", title(row), level.percent)
            }
        })
    }

    /// The names of the tab's two pages, at the right of its top line.
    pub(super) fn draw_sound_pages(&mut self, frame: &Frame<'_>, focused: bool) {
        let painter = frame.clipped();
        let theme = frame.theme;
        let size = Vec2::new(112.0, 30.0);
        let y = frame.area.top() + 14.0;
        for (place, name) in ["You hear", "Others hear"].into_iter().enumerate() {
            let right = frame.area.right() - (1 - place) as f32 * (size.x + 6.0);
            let rect = Rect::from_min_size(Pos2::new(right - size.x, y - size.y / 2.0), size);
            let chosen = self.others.showing == (place == 1);
            let f = if chosen { 1.0 } else { 0.0 };
            painter.rect_filled(
                rect,
                radius::ROW,
                frame.c(lerp_color(theme.raised, theme.selected, f)),
            );
            row_edge(&painter, frame, rect, if chosen && focused { 1.0 } else { 0.0 });
            w::text(
                &painter,
                rect.center(),
                Align2::CENTER_CENTER,
                name,
                w::font(type_size::NOTE, Weight::Semibold),
                frame.c(if chosen { theme.ink } else { theme.mid }),
            );
            if place == 1 && self.others.state.apps_heard() {
                let dot = Pos2::new(rect.right() - 9.0, rect.top() + 8.0);
                painter.circle_filled(dot, 3.0, frame.c(SENDING));
            }
            self.hits.push(Hit {
                rect,
                target: Target::Item(PAGES[place]),
            });
        }
    }

    /// The page a target among the names stands for: whether it is that of
    /// what others hear.
    pub(super) fn sound_page_at(target: Option<Target>) -> Option<bool> {
        match target {
            Some(Target::Item(index)) => PAGES.iter().position(|at| *at == index).map(|at| at == 1),
            _ => None,
        }
    }

    pub(super) fn draw_others(&mut self, frame: &Frame<'_>, now: f64) {
        let painter = frame.clipped();
        let theme = frame.theme;
        let area = frame.area;
        let small = || w::font(type_size::SMALL, Weight::Regular);
        let left = Rect::from_min_size(area.min, Vec2::new(OUTPUTS_WIDTH, area.height()));
        let right = Rect::from_min_max(Pos2::new(left.right() + GAP, area.top()), area.max);
        let rows = self.others_rows();
        let others = &mut self.others;
        others.tracks.clear();
        others.ends.clear();
        let state = others.state.clone();
        let say = |at: Pos2, room: f32, text: &str, colour: Color32| {
            w::text_elided(&painter, at, room, text, small(), frame.c(colour));
        };
        let label = |rect: Rect, text: &str| {
            let at = Pos2::new(rect.left(), area.top() + 38.0);
            say(at, rect.width(), text, theme.mid);
        };
        let voices = others.voices();
        let (at_voice, at_row) = match &others.focus {
            Spot::Page => (None, None),
            Spot::Microphone(id) => (voices.iter().position(|known| known == id), None),
            Spot::Row(row) => (None, rows.iter().position(|known| known == row)),
        };
        others.first = [
            first_shown(others.first[0], at_voice, voices.len()),
            first_shown(others.first[1], at_row, rows.len()),
        ];
        label(left, "Your voice comes from");
        label(right, "Others hear");

        let mut ground = |index: usize, rect: Rect, focused: bool| {
            let f = self.springs.value(
                w::key("others", index),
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
        let place = |list: Rect, row: usize| {
            Rect::from_min_size(
                Pos2::new(list.left(), area.top() + TOP + row as f32 * ROW_STEP),
                Vec2::new(list.width(), ROW),
            )
        };

        for (row, (index, id)) in voices
            .iter()
            .enumerate()
            .skip(others.first[0])
            .take(ROOM)
            .enumerate()
        {
            let rect = place(left, row);
            ground(index, rect, at_voice == Some(index));
            let known = state
                .microphones
                .iter()
                .find(|(known, _)| Some(known) == id.as_ref());
            let (name, note) = known.map_or(("No voice", "Only apps are sent"), |(_, name)| {
                name_parts(name)
            });
            let used = state.voice == *id;
            let words = Pos2::new(rect.left() + 14.0, rect.center().y);
            let room = rect.width() - 28.0 - if used { 56.0 } else { 0.0 };
            w::text_elided(
                &painter,
                words - Vec2::new(0.0, if note.is_empty() { 0.0 } else { 9.0 }),
                room,
                name,
                w::font(type_size::BODY, Weight::Semibold),
                frame.c(theme.ink),
            );
            say(words + Vec2::new(0.0, 10.0), room, note, theme.mid);
            if used {
                w::text(
                    &painter,
                    Pos2::new(rect.right() - 14.0, rect.center().y),
                    Align2::RIGHT_CENTER,
                    "In use",
                    w::font(type_size::SMALL, Weight::Semibold),
                    frame.c(theme.ink),
                );
            }
        }

        let choose = format!("3.  Under Advanced, choose {}.", state.format);
        let help: &[&str] = match state.ready {
            Ready::Yes => &[],
            Ready::Looking => &["Looking for a virtual microphone\u{2026}"],
            Ready::Missing => &[
                "This PC has no virtual microphone.",
                "Tiddy can use the one that comes with Steam (Steam Streaming",
                "Microphone) or VB-CABLE. It installs neither by itself.",
            ],
            Ready::Unmatched => &[
                "The virtual microphone needs one setting changed, once:",
                "1.  Open the settings with the button below.",
                "2.  Double-click Steam Streaming Microphone.",
                &choose,
                "4.  Press OK, then come back here.",
            ],
        };
        for (line, text) in help.iter().enumerate() {
            let at = Pos2::new(right.left(), area.top() + TOP + 12.0 + line as f32 * 24.0);
            let colour = if line == 0 { theme.ink } else { theme.mid };
            say(at, right.width(), text, colour);
        }
        let below = if help.is_empty() {
            0.0
        } else {
            help.len() as f32 * 24.0 + 14.0
        };

        for (at, (index, row)) in rows
            .iter()
            .enumerate()
            .skip(others.first[1])
            .take(ROOM)
            .enumerate()
        {
            let rect = place(right, at).translate(Vec2::new(0.0, below));
            ground(voices.len() + index, rect, at_row == Some(index));
            let middle = rect.center().y;
            let sent = match row {
                Row::App(program) => state.sent(program).is_some(),
                Row::Voice => state.on && state.voice.is_some() && !state.voice_gone,
                Row::Whole => state.on,
                Row::Fix => true,
            };
            w::text_elided(
                &painter,
                Pos2::new(rect.left() + 14.0, middle),
                if *row == Row::Fix { rect.width() } else { TRACK_LEFT } - 28.0,
                &title(row),
                w::font(type_size::BODY, Weight::Semibold),
                frame.c(if sent || *row == Row::Whole { theme.ink } else { theme.mid }),
            );
            let end = Rect::from_center_size(
                Pos2::new(rect.right() - 14.0 - SWITCH.x / 2.0, middle),
                SWITCH,
            );
            let words = Pos2::new(rect.left() + TRACK_LEFT, middle);
            match row {
                Row::Fix => continue,
                Row::Whole => {
                    let text = match (state.on, state.muted) {
                        (false, _) => "Off. Others hear nothing from here.",
                        (true, true) => "Muted. Others hear nothing.",
                        (true, false) => "On",
                    };
                    say(words, end.left() - 10.0 - words.x, text, theme.mid);
                }
                Row::Voice | Row::App(_) => {
                    let level = others.level(row, now);
                    let live = sent && !level.muted && !state.muted;
                    let track = Rect::from_min_max(
                        Pos2::new(words.x, middle - 2.0),
                        Pos2::new(rect.right() - TRACK_RIGHT, middle + 2.0),
                    );
                    let along = |part: f32| track.left() + track.width() * part.clamp(0.0, 1.0);
                    let x = along(f32::from(level.percent) / 100.0);
                    painter.rect_filled(track, 2.0, frame.c(theme.line));
                    painter.rect_filled(
                        Rect::from_min_max(track.min, Pos2::new(x, track.bottom())),
                        2.0,
                        frame.c(if live { frame.accent } else { theme.low }),
                    );
                    if !level.muted {
                        let knob = if sent { theme.ink } else { theme.mid };
                        painter.circle_filled(Pos2::new(x, middle), 7.0, frame.c(knob));
                    }
                    let (peak, silent) = match row {
                        Row::App(program) => state
                            .sent(program)
                            .map_or((0.0, false), |app| (app.peak, app.silent_here)),
                        _ => (state.voice_peak, false),
                    };
                    // What is being heard of it, below its slider.
                    if live && peak > 0.0 {
                        let to = Pos2::new(along(peak.sqrt()), middle + 14.0);
                        let meter = Rect::from_min_max(Pos2::new(track.left(), middle + 12.0), to);
                        painter.rect_filled(meter, 1.0, frame.c(SENDING));
                    }
                    let said = if silent {
                        "Silent".to_owned()
                    } else if level.muted {
                        "Muted".to_owned()
                    } else {
                        format!("{}%", level.percent)
                    };
                    w::text(
                        &painter,
                        Pos2::new(end.left() - 8.0, middle),
                        Align2::RIGHT_CENTER,
                        &said,
                        small(),
                        frame.c(if sent { theme.ink } else { theme.mid }),
                    );
                    others.tracks.push((row.clone(), track));
                }
            }
            if *row == Row::Voice {
                let muted = others.level(row, now).muted;
                let ink = if muted { theme.low } else { theme.ink };
                icons::draw(&painter, Icon::Microphone, end.center(), 18.0, frame.c(ink));
            } else {
                switch(&painter, frame, end, sent, *row == Row::Whole && state.muted);
            }
            others.ends.push((row.clone(), end.expand2(Vec2::new(10.0, 15.0))));
        }

        let foot = if state.ready != Ready::Yes {
            String::new()
        } else if !state.on {
            format!("Then choose \u{201c}{}\u{201d} as the microphone in Discord or a game.", state.cable)
        } else if let Some(gone) = state.apps.iter().find(|app| app.silent_here) {
            let name = program_title(&gone.program);
            format!("{name} is muted or at 0% here, so Windows has no sound of it to send.")
        } else if let Some(shortcut) = &state.shortcut {
            format!("{shortcut} mutes all of this, in any program. You still hear everything.")
        } else {
            "The shortcut that mutes all of this is taken by another program.".to_owned()
        };
        let at = Pos2::new(area.left(), area.bottom() - 8.0);
        say(at, area.width(), &foot, theme.mid);
    }

    /// What is sent, on the pill, left of the clock, which begins at `right`.
    pub(super) fn draw_pill_sign(
        painter: &Painter,
        ink: Color32,
        pill: Rect,
        right: f32,
        (text, app): &(String, bool),
        alpha: f32,
    ) {
        let dot = Pos2::new(pill.left() + 20.0, pill.center().y);
        let colour = if *app { SENDING } else { ink };
        painter.circle_filled(dot, 4.0, colour.gamma_multiply(alpha));
        let left = dot.x + 12.0;
        w::text_elided(
            painter,
            Pos2::new(left, pill.center().y),
            right - left,
            text,
            w::font(13.0, Weight::Regular),
            ink.gamma_multiply(alpha),
        );
    }
}

fn switch(painter: &Painter, frame: &Frame<'_>, rect: Rect, on: bool, muted: bool) {
    let theme = frame.theme;
    let ground = match (on, muted) {
        (true, false) => SENDING,
        (true, true) => theme.low,
        (false, _) => theme.line,
    };
    let round = rect.height() / 2.0;
    painter.rect_filled(rect, round, frame.c(ground));
    let x = if on { rect.right() - round } else { rect.left() + round };
    let knob = if on { Color32::WHITE } else { theme.mid };
    painter.circle_filled(Pos2::new(x, rect.center().y), round - 3.0, frame.c(knob));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::router::service::Sent;

    fn sending(apps: &[&str]) -> State {
        State {
            ready: Ready::Yes,
            on: true,
            voice: Some("microphone".to_owned()),
            apps: apps
                .iter()
                .map(|program| Sent {
                    program: (*program).to_owned(),
                    silent_here: false,
                    peak: 0.0,
                })
                .collect(),
            ..State::default()
        }
    }

    #[test]
    fn only_what_may_be_sent_is_listed_and_what_is_sent_stays_listed() {
        let state = sending(&["spotifast.exe"]);
        let app = |name: &str| Row::App(name.to_owned());
        assert_eq!(
            rows(&state, &["discord.exe", "game.exe"]),
            [Row::Whole, Row::Voice, app("game.exe"), app("spotifast.exe")]
        );
        assert_eq!(rows(&state, &["spotifast.exe"]).len(), 3);
        let unmatched = State {
            ready: Ready::Unmatched,
            ..State::default()
        };
        assert_eq!(rows(&unmatched, &["game.exe"]), [Row::Fix]);
    }

    #[test]
    fn the_pill_says_what_is_sent_and_marks_only_what_is_heard() {
        assert_eq!(sign(&State::default()), None);
        assert_eq!(sign(&sending(&[])), Some(("Microphone on".to_owned(), false)));
        let mut state = sending(&["spotifast.exe"]);
        assert_eq!(sign(&state), Some(("Sending Spotifast".to_owned(), true)));
        state.muted = true;
        assert_eq!(sign(&state), Some(("Others hear nothing".to_owned(), false)));
        let two = sending(&["spotifast.exe", "game.exe"]);
        assert_eq!(sign(&two), Some(("Sending 2 apps".to_owned(), true)));
    }

    #[test]
    fn the_pill_does_not_say_that_a_silent_microphone_is_on() {
        let nothing = Some(("Others hear nothing".to_owned(), false));
        let silent = |change: fn(&mut State)| {
            let mut state = sending(&[]);
            change(&mut state);
            sign(&state)
        };
        assert_eq!(silent(|state| state.voice = None), nothing);
        assert_eq!(silent(|state| state.voice_gone = true), nothing);
        assert_eq!(silent(|state| state.voice_level.muted = true), nothing);
        assert_eq!(silent(|state| state.voice_level.percent = 0), nothing);
    }

    #[test]
    fn what_is_on_can_be_turned_off_however_the_virtual_microphone_is() {
        for ready in [Ready::Looking, Ready::Missing, Ready::Unmatched, Ready::Yes] {
            let state = State {
                ready,
                ..sending(&["game.exe"])
            };
            assert!(rows(&state, &[]).contains(&Row::Whole), "{ready:?}");
        }
    }

    #[test]
    fn why_sending_ended_is_kept_while_the_panel_is_closed() {
        let ended = State {
            trouble: (1, "It went away".to_owned()),
            ..State::default()
        };
        let mut others = Others {
            service: Some(Service::silent(ended)),
            ..Others::default()
        };
        others.take(false);
        assert!(others.service.is_none());
        assert_eq!(others.unsaid.as_deref(), Some("It went away"));
        // It is told once.
        others.unsaid = None;
        others.take(false);
        assert_eq!(others.unsaid, None);
    }

    #[test]
    fn above_the_first_row_are_the_names_of_the_pages() {
        let mut others = Others::default();
        let rows = [Row::Whole, Row::Voice];
        others.walk(1, &rows);
        assert_eq!(others.focus, Spot::Row(Row::Voice));
        others.walk(1, &rows);
        assert_eq!(others.focus, Spot::Row(Row::Voice));
        others.walk(-1, &rows);
        others.walk(-1, &rows);
        assert_eq!(others.focus, Spot::Page);
        others.walk(1, &rows);
        assert_eq!(others.focus, Spot::Row(Row::Whole));
    }
}
