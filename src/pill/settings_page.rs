//! The sections of the Settings tab. Its choices are too many for one list,
//! so they are grouped: the sections stand on the left, and the choices of
//! the one in use on the right.

use eframe::egui::{Align2, Pos2, Rect, Vec2};

use super::hit::{Hit, Target};
use super::panel::{DesktopRow, Frame, lerp_color};
use super::{DesktopAction, PillApp};
use crate::ui::widgets::{self as w, Springs, Weight};

/// The width of the column of sections, and the gap after it.
const COLUMN: f32 = 190.0;
const GAP: f32 = 18.0;
/// From the top of one section to the next.
const STEP: f32 = 46.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Section {
    #[default]
    Look,
    Home,
    Games,
    Tasks,
    Peek,
    Startup,
    Help,
}

impl Section {
    pub(super) const ALL: [Self; 7] = [
        Self::Look,
        Self::Home,
        Self::Games,
        Self::Tasks,
        Self::Peek,
        Self::Startup,
        Self::Help,
    ];

    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Look => "Look and pill",
            Self::Home => "Home and Library",
            Self::Games => "During games",
            Self::Tasks => "Tasks",
            Self::Peek => "Peek and Music",
            Self::Startup => "Startup",
            Self::Help => "Updates and help",
        }
    }

    /// The line under the choices. The look has one of its own, which says
    /// whether the blur is running.
    fn about(self) -> Option<&'static str> {
        match self {
            Self::Look => None,
            Self::Home => Some("What Home shows, and how the Library is laid out."),
            Self::Games => Some("What the pill shows and says while you play."),
            Self::Tasks => Some("The Tasks tab, its shortcuts and how often it looks."),
            Self::Peek => Some("Web pages and Spotifast in the panel."),
            Self::Startup => Some("How Tiddy starts, and with which rights."),
            Self::Help => Some(concat!("Tiddy ", env!("CARGO_PKG_VERSION"))),
        }
    }

    /// The section a choice is in. `None` for what is not on the Settings
    /// tab, or is on its page of hidden items.
    pub(super) fn of(action: DesktopAction) -> Option<Self> {
        use DesktopAction as A;
        Some(match action {
            A::Look | A::Glass | A::Animation | A::HoverOpen | A::ShowMusic | A::TrayIcon => {
                Self::Look
            }
            A::OpenApps | A::LibraryOrder | A::CoverSize | A::HiddenItems => Self::Home,
            A::Readings
            | A::ShowGpuTemp
            | A::ShowCpuTemp
            | A::ShowGpuLoad
            | A::ShowFps
            | A::HideOverGames
            | A::HangNotice
            | A::OfferReopen => Self::Games,
            A::Tasks | A::TasksKey(_) | A::TasksRefresh => Self::Tasks,
            A::Peek | A::PeekKey(_) | A::PeekSize => Self::Peek,
            A::StartAtSignIn | A::RunAsAdmin | A::SteamAdmin | A::Extras => Self::Startup,
            A::Update
            | A::CheckUpdates
            | A::CheckNow
            | A::GoBack
            | A::DiagnosticLog
            | A::ShowDiagnostics => Self::Help,
            A::Tidy
            | A::PutBack
            | A::KeepTidy
            | A::HideTaskbar
            | A::ShowAgain(_)
            | A::MoreHidden => return None,
        })
    }

    /// The next section down, or up. It stops at the ends.
    pub(super) fn step(self, down: bool) -> Self {
        let at = Self::ALL
            .iter()
            .position(|section| *section == self)
            .unwrap_or(0);
        let to = if down { at + 1 } else { at.saturating_sub(1) };
        Self::ALL.get(to).copied().unwrap_or(self)
    }
}

/// The choices of `section` among `rows`, in their order. One that stood
/// under another that is in some other section is no longer set in.
pub(super) fn rows_of(
    section: Section,
    rows: Vec<(DesktopAction, DesktopRow)>,
) -> Vec<(DesktopAction, DesktopRow)> {
    let mut rows: Vec<_> = rows
        .into_iter()
        .filter(|(action, _)| Section::of(*action) == Some(section))
        .collect();
    let mut under_another = false;
    for (action, row) in &mut rows {
        let set_in = row.title.starts_with(' ');
        let alone = matches!(
            action,
            DesktopAction::OpenApps | DesktopAction::HangNotice | DesktopAction::OfferReopen
        );
        if set_in && (alone || !under_another) {
            row.title = row.title.trim_start().to_owned().into();
        } else {
            under_another = true;
        }
    }
    rows
}

impl PillApp {
    /// Changes the section. The focus stays on the sections.
    pub(super) fn show_section(&mut self, section: Section) {
        self.section = section;
        self.on_sections = true;
    }

    /// Whether the sections are on screen: not beside the page of hidden
    /// items, which needs the room.
    pub(super) fn has_sections(&self) -> bool {
        self.browse.screen == crate::ui::screens::Screen::Settings && self.hidden_page.is_none()
    }

    pub(super) fn section_line(&self, look: &str) -> String {
        self.section.about().unwrap_or(look).to_owned()
    }
}

/// Draws the sections and returns the room that is left for the choices.
/// `news` is the section that has something new to say.
pub(super) fn draw(
    frame: &Frame<'_>,
    section: Section,
    focused: bool,
    news: Option<Section>,
    springs: &mut Springs,
    hits: &mut Vec<Hit>,
) -> Rect {
    let painter = frame.ui.painter();
    let area = frame.area;
    for (index, each) in Section::ALL.into_iter().enumerate() {
        let chosen = each == section;
        let target = match (chosen, focused) {
            (true, true) => 1.0,
            (true, false) => 0.55,
            _ => 0.0,
        };
        let f = springs.value(w::key("section", index), target, frame.dt);
        let rect = Rect::from_min_size(
            Pos2::new(area.left(), area.top() + 8.0 + index as f32 * STEP),
            Vec2::new(COLUMN, STEP - 6.0),
        );
        if f > 0.01 {
            painter.rect_filled(
                rect,
                super::panel::ROW_RADIUS,
                frame.c(frame.theme.selected.gamma_multiply(f)),
            );
        }
        if chosen {
            let bar = Rect::from_center_size(
                Pos2::new(rect.left() + 7.0, rect.center().y),
                Vec2::new(3.0, 18.0),
            );
            painter.rect_filled(bar, 1.5, frame.c(frame.accent));
        }
        w::text(
            painter,
            Pos2::new(rect.left() + 18.0, rect.center().y),
            Align2::LEFT_CENTER,
            each.title(),
            w::font(
                15.0,
                if chosen {
                    Weight::Semibold
                } else {
                    Weight::Regular
                },
            ),
            frame.c(lerp_color(
                frame.theme.mid,
                frame.theme.ink,
                if chosen { 1.0 } else { 0.0 },
            )),
        );
        if news == Some(each) {
            let dot = Pos2::new(rect.right() - 14.0, rect.center().y);
            painter.circle_filled(dot, 4.0, frame.c(frame.accent));
        }
        hits.push(Hit {
            rect,
            target: Target::Section(index),
        });
    }
    Rect::from_min_max(Pos2::new(area.left() + COLUMN + GAP, area.top()), area.max)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(title: &'static str) -> DesktopRow {
        DesktopRow {
            title: title.into(),
            on: None,
            value: None,
            disabled: false,
        }
    }

    #[test]
    fn the_steps_reach_every_section_and_stop_at_the_ends() {
        let mut at = Section::Look;
        assert_eq!(at.step(false), at);
        for section in &Section::ALL[1..] {
            at = at.step(true);
            assert_eq!(at, *section);
        }
        assert_eq!(at.step(true), at);
    }

    #[test]
    fn a_section_has_its_own_choices_only_in_their_order() {
        let all = vec![
            (DesktopAction::Update, row("Update to Tiddy 9")),
            (DesktopAction::Readings, row("Readings in games")),
            (DesktopAction::ShowFps, row("   Frame rate")),
            (DesktopAction::Tasks, row("Tasks")),
            (DesktopAction::HangNotice, row("   Say when a game hangs")),
            (DesktopAction::OpenApps, row("   Open apps on Home")),
        ];
        let titles = |section| -> Vec<String> {
            rows_of(section, all.clone())
                .into_iter()
                .map(|(_, row)| row.title.into_owned())
                .collect()
        };
        // What was set in under a choice of another section stands alone.
        assert_eq!(
            titles(Section::Games),
            [
                "Readings in games",
                "   Frame rate",
                "Say when a game hangs"
            ]
        );
        assert_eq!(titles(Section::Home), ["Open apps on Home"]);
        assert_eq!(titles(Section::Tasks), ["Tasks"]);
        assert_eq!(titles(Section::Help), ["Update to Tiddy 9"]);
        assert!(titles(Section::Peek).is_empty());
    }

    #[test]
    fn the_desktop_tabs_choices_are_in_no_section() {
        assert_eq!(Section::of(DesktopAction::Tidy), None);
        assert_eq!(Section::of(DesktopAction::ShowAgain(3)), None);
        assert_eq!(Section::of(DesktopAction::Update), Some(Section::Help));
    }
}
