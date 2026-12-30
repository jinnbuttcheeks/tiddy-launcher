//! The Music tab: Spotifast's own window in the panel, shown through a hole
//! in it as Peek's pages are. See [`crate::spotifast_window`].

use std::path::{Path, PathBuf};

use eframe::egui::{self, Align2, Pos2, Rect, Vec2};

use super::PillApp;
use super::hit::{Hit, Target};
use super::panel::Frame;
use super::peek_screen::contrast_ink;
use crate::peek::dock::{self, Placed, Step, View};
use crate::peek::window;
use crate::spotifast_window::{Service, Status};
use crate::ui::screens::Screen;
use crate::ui::theme::{size, type_size};
use crate::ui::widgets::{self as w, Weight};

/// Where the header's own words end.
const AFTER_TITLE: f32 = 70.0;
const CHIP: f32 = 28.0;

#[derive(Default)]
pub(super) struct MusicTab {
    service: Option<Service>,
    /// Where the window was last asked to be.
    sent: Option<Placed>,
    /// The owner came to the tab, or asked for the window: Spotifast may be
    /// started for it.
    may_open: bool,
    /// The window is there but the keyboard is elsewhere, so a button
    /// offers to give it.
    offer_typing: bool,
}

impl MusicTab {
    /// The tab at Tiddy's start. The thread that moves the window runs already
    /// if the last Tiddy left the window behind.
    pub(super) fn resume(ctx: &egui::Context, own: isize, data_dir: &Path) -> Self {
        Self {
            service: Service::resume(ctx.clone(), own, data_dir.to_owned()),
            ..Self::default()
        }
    }

    fn status(&self) -> Status {
        self.service.as_ref().map(Service::status).unwrap_or_default()
    }

    /// Asks for the window anew, starting Spotifast for it with `may_open`.
    pub(super) fn ask(&mut self, may_open: bool) {
        self.may_open = may_open;
        if let Some(service) = &self.service {
            service.forget_closed();
        }
    }

    /// Brings the window in line with `view`. `return_to` gets the keyboard
    /// if the window had it when it is put away.
    fn sync(&mut self, mut view: View, return_to: isize, shortcut: Option<PathBuf>) {
        let status = self.status();
        view.closed = status.closed.is_some();
        view.reference = Some(0);
        if view.closed || status.docked.is_some() {
            self.may_open = false;
        }
        match dock::step(self.sent, dock::wanted(view)) {
            Step::Nothing => {}
            Step::Show(placed) => {
                if let Some(service) = &self.service {
                    service.show(placed.page, shortcut.filter(|_| self.may_open));
                    self.sent = Some(placed);
                }
            }
            Step::Park => self.park(return_to),
        }
    }

    pub(super) fn park(&mut self, return_to: isize) {
        if self.sent.take().is_some()
            && let Some(service) = &self.service
        {
            service.park(return_to);
        }
    }

    /// The window's rectangle on the desktop, once it is there.
    fn hole(&self) -> Option<window::Rect> {
        let sent = self.sent?;
        (self.status().docked == Some(sent.page)).then_some(sent.page)
    }

    /// Whether the pointer is on the window, or drags something on it.
    pub(super) fn pointer_on_page(&self) -> bool {
        self.sent.is_some() && self.status().over
    }

    /// Whether the panel stays open although Tiddy lost the keyboard: the
    /// window in it has it, or is being opened and comes with it.
    pub(super) fn keeps_panel_open(&self) -> bool {
        if self.sent.is_none() {
            return false;
        }
        let status = self.status();
        status.opening || (status.window != 0 && window::front_as(status.window) == status.window)
    }

    pub(super) fn report(&self) -> String {
        let status = self.status();
        format!(
            "music_window={}\nmusic_docked={:?}\nmusic_opening={}\nmusic_closed={:?}\nmusic_over={}\nmusic_keyboard={}\nmusic_offer_typing={}\n",
            status.window,
            status.docked,
            status.opening,
            status.closed,
            status.over,
            status.keyboard,
            self.offer_typing,
        )
    }

    /// Draws what is there while the window is not, and the line in the
    /// header: `message`, or the button that gives the window the keyboard.
    fn draw(&self, frame: &Frame<'_>, card: Rect, page: Rect, message: Option<&str>, hits: &mut Vec<Hit>) {
        let theme = frame.theme;
        let painter = frame.ui.painter().with_clip_rect(card);
        painter.rect_filled(page, 10.0, frame.c(theme.tile));

        let left = Pos2::new(
            card.left() + size::RAIL + size::PAD + AFTER_TITLE,
            card.top() + size::HEADER / 2.0,
        );
        let small = w::font(type_size::SMALL, Weight::Semibold);
        if let Some(message) = message {
            w::text(&painter, left, Align2::LEFT_CENTER, message, small, frame.c(theme.mid));
        } else if self.offer_typing {
            let words = "Type in Spotifast";
            let width = painter.layout_no_wrap(words.to_owned(), small.clone(), theme.ink).size().x;
            let chip = Rect::from_min_size(left - Vec2::new(0.0, CHIP / 2.0), Vec2::new(width + 24.0, CHIP));
            painter.rect_filled(chip, CHIP / 2.0, frame.c(theme.selected));
            w::text(&painter, chip.center(), Align2::CENTER_CENTER, words, small, frame.c(theme.ink));
            hits.push(Hit { rect: chip, target: Target::Item(0) });
        }

        if self.hole().is_some() {
            return;
        }
        let status = self.status();
        let title = match &status.closed {
            Some(why) => why.as_str(),
            None if status.opening => "Opening Spotifast\u{2026}",
            None => return,
        };
        let centre = page.center();
        w::text(
            &painter,
            centre - Vec2::new(0.0, 20.0),
            Align2::CENTER_CENTER,
            title,
            w::font(type_size::TITLE, Weight::Semibold),
            frame.c(theme.ink),
        );
        if status.closed.is_some() {
            let words = "Open it here";
            let font = w::font(type_size::BODY, Weight::Semibold);
            let width = painter.layout_no_wrap(words.to_owned(), font.clone(), theme.ink).size().x;
            let button = Rect::from_center_size(centre + Vec2::new(0.0, 24.0), Vec2::new(width + 40.0, 38.0));
            painter.rect_filled(button, 10.0, frame.c(frame.accent));
            let ink = frame.c(contrast_ink(frame.accent));
            w::text(&painter, button.center(), Align2::CENTER_CENTER, words, font, ink);
            hits.push(Hit { rect: button, target: Target::Item(0) });
        }
    }
}

impl PillApp {
    /// Opens the tab: the thread that moves the window starts with the
    /// first time.
    pub(super) fn enter_music(&mut self, ctx: &egui::Context, may_open: bool) {
        if self.music_tab.service.is_none()
            && let Some(own) = self.win.as_ref().map(crate::win::Win::raw)
        {
            self.music_tab.service = Service::start(ctx.clone(), own, self.data_dir.clone());
        }
        self.music_tab.ask(may_open);
    }

    /// Follows the apps on this PC: the tab is there while Spotifast is.
    pub(super) fn look_for_music(&mut self) {
        self.browse.music = self.spotifast().is_some();
        if !self.browse.music && self.browse.screen == Screen::Music {
            self.put_page_away();
            self.browse.go(Screen::Home);
        }
    }

    /// The tab's one action: gives the window the keyboard, or opens it.
    pub(super) fn music_accept(&mut self) {
        if self.music_tab.hole().is_some() {
            if let Some(service) = &self.music_tab.service {
                service.give_keyboard();
            }
        } else if self.music_tab.status().closed.is_some() {
            self.music_tab.ask(true);
        }
    }

    /// Shows, moves or puts away the window for this frame and draws the
    /// tab. Returns whether there is to be a hole at `page`.
    pub(super) fn draw_music(
        &mut self,
        frame: &Frame<'_>,
        card: Rect,
        page: Rect,
        view: View,
        message: Option<&str>,
    ) -> bool {
        let return_to = self.win.as_ref().map_or(0, crate::win::Win::previous_foreground);
        let shortcut = self.spotifast().map(|app| app.shortcut.clone());
        self.music_tab.sync(view, return_to, shortcut);
        let shown = self.music_tab.hole().is_some();
        let own = self.win.as_ref().map_or(0, crate::win::Win::raw);
        let front = window::foreground();
        // Pressing the button puts Tiddy in front before the press is over;
        // the button stays until then.
        let pressing = self.music_tab.offer_typing && frame.ui.input(|input| input.pointer.any_down());
        self.music_tab.offer_typing =
            shown && !self.music_tab.status().keyboard && (front != own || pressing);
        self.music_tab.draw(frame, card, page, message, &mut self.hits);
        shown
    }
}
