//! A small multi-line text field: the text, where the caret is, and the
//! steps a keyboard or a pointer takes in it. How it looks is up to the
//! caller, which hands back the layout it drew so that the caret can move
//! by the lines that were on screen.

use std::sync::Arc;

use eframe::egui::text::CCursor;
use eframe::egui::{Galley, Rect, Vec2};

/// Where a key takes the caret.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Left,
    Right,
    Up,
    Down,
    /// The start of the line on screen.
    Home,
    /// The end of the line on screen.
    End,
}

/// The field's state.
#[derive(Default)]
pub struct Editor {
    text: String,
    /// The caret's place, in characters from the start.
    caret: usize,
    /// The place along the line the caret keeps to while it goes up and
    /// down past shorter lines.
    keep_x: Option<f32>,
    /// The text as last drawn.
    drawn: Option<Arc<Galley>>,
    /// How far the text is scrolled, in points.
    pub scroll: f32,
}

impl Editor {
    /// A field holding `text`, with the caret at its end.
    pub fn new(text: &str) -> Self {
        Self {
            caret: text.chars().count(),
            text: text.to_owned(),
            ..Self::default()
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// The byte position of character `at`.
    fn byte(&self, at: usize) -> usize {
        self.text
            .char_indices()
            .nth(at)
            .map_or(self.text.len(), |(byte, _)| byte)
    }

    /// Puts `typed` in at the caret, as far as `limit` characters allow.
    /// Line breaks stay, a tab becomes a space, and other control
    /// characters are left out.
    pub fn insert(&mut self, typed: &str, limit: usize) {
        let room = limit.saturating_sub(self.text.chars().count());
        let typed: String = typed
            .replace("\r\n", "\n")
            .chars()
            .map(|c| if c == '\t' { ' ' } else { c })
            .filter(|c| *c == '\n' || !c.is_control())
            .take(room)
            .collect();
        let at = self.byte(self.caret);
        self.text.insert_str(at, &typed);
        self.caret += typed.chars().count();
        self.keep_x = None;
    }

    /// Takes out the character before the caret.
    pub fn backspace(&mut self) {
        if self.caret > 0 {
            self.caret -= 1;
            self.delete();
        }
    }

    /// Takes out the character after the caret.
    pub fn delete(&mut self) {
        let at = self.byte(self.caret);
        if at < self.text.len() {
            self.text.remove(at);
        }
        self.keep_x = None;
    }

    pub fn step(&mut self, step: Step) {
        let count = self.text.chars().count();
        let here = CCursor::new(self.caret);
        // Going by lines needs the lines, which are known once drawn.
        let to = match (step, &self.drawn) {
            (Step::Left, _) => self.caret.saturating_sub(1),
            (Step::Right, _) => self.caret + 1,
            (Step::Up, Some(drawn)) => {
                let (to, x) = drawn.cursor_up_one_row(&here, self.keep_x);
                self.keep_x = x;
                to.index.into()
            }
            (Step::Down, Some(drawn)) => {
                let (to, x) = drawn.cursor_down_one_row(&here, self.keep_x);
                self.keep_x = x;
                to.index.into()
            }
            (Step::Home, Some(drawn)) => drawn.cursor_begin_of_row(&here).index.into(),
            (Step::End, Some(drawn)) => drawn.cursor_end_of_row(&here).index.into(),
            (_, None) => self.caret,
        };
        self.caret = to.min(count);
        if !matches!(step, Step::Up | Step::Down) {
            self.keep_x = None;
        }
    }

    /// Puts the caret nearest to `at`, a point measured from the top left
    /// of the text as drawn.
    pub fn click(&mut self, at: Vec2) {
        if let Some(drawn) = &self.drawn {
            let to: usize = drawn.cursor_from_pos(at).index.into();
            self.caret = to.min(self.text.chars().count());
            self.keep_x = None;
        }
    }

    /// Takes the layout about to be drawn in `height` points and returns
    /// the caret's rectangle within it. While `editing`, the text scrolls
    /// to keep the caret in view.
    pub fn show(&mut self, drawn: Arc<Galley>, height: f32, editing: bool) -> Rect {
        let caret = drawn.pos_from_cursor(CCursor::new(self.caret));
        if editing {
            self.scroll = self.scroll.min(caret.top()).max(caret.bottom() - height);
        }
        let most = (drawn.size().y - height).max(0.0);
        self.scroll = self.scroll.clamp(0.0, most);
        self.drawn = Some(drawn);
        caret
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_goes_in_at_the_caret_also_among_wide_characters() {
        let mut field = Editor::new("h\u{e9}llo");
        for _ in 0..3 {
            field.step(Step::Left);
        }
        field.insert("\u{1f47b}\n", 100);
        assert_eq!(field.text(), "h\u{e9}\u{1f47b}\nllo");
        field.backspace();
        field.backspace();
        assert_eq!(field.text(), "h\u{e9}llo");
        field.delete();
        assert_eq!(field.text(), "h\u{e9}lo");
    }

    #[test]
    fn the_ends_and_the_limit_hold() {
        let mut field = Editor::new("ab");
        field.delete();
        field.step(Step::Right);
        field.insert("cdef", 4);
        assert_eq!(field.text(), "abcd");
        for _ in 0..9 {
            field.step(Step::Left);
        }
        field.backspace();
        // Going by lines before anything was drawn stays where it is.
        field.step(Step::Down);
        field.insert("x", 9);
        assert_eq!(field.text(), "xabcd");
    }

    #[test]
    fn a_paste_keeps_its_lines_and_loses_control_characters() {
        let mut field = Editor::default();
        field.insert("one\r\ntwo\t2\u{7}", 100);
        assert_eq!(field.text(), "one\ntwo 2");
    }
}
