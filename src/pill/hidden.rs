//! The page in Settings that lists the hidden games and apps, the one place
//! where they are still named, and brings them back.

use super::panel::DesktopRow;
use super::{DesktopAction, PillApp};
use crate::library;

/// How many are listed at once. With the rows above and below them they
/// fill two columns.
const PAGE: usize = 16;

/// A hidden game or app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct HiddenItem {
    game: bool,
    id: String,
    name: String,
}

/// Where the page after the one that begins at `from` begins, going round.
fn next_page(from: usize, count: usize) -> usize {
    let next = from + PAGE;
    if next < count { next } else { 0 }
}

/// The first item listed: `from`, or the start of the last page if fewer
/// are hidden now.
fn page_start(from: usize, count: usize) -> usize {
    from.min(count.saturating_sub(1) / PAGE * PAGE)
}

impl PillApp {
    /// Everything that is hidden: the games, then the apps.
    pub(super) fn hidden_items(&self) -> Vec<HiddenItem> {
        let games = self.content.hidden_games.iter().map(|game| HiddenItem {
            game: true,
            id: game.id.clone(),
            name: game.name.clone(),
        });
        let apps = self.content.hidden_apps.iter().map(|app| HiddenItem {
            game: false,
            id: app.id.clone(),
            name: app.name.clone(),
        });
        games.chain(apps).collect()
    }

    /// The rows of the page that begins at `from`.
    pub(super) fn hidden_rows(&self, from: usize) -> Vec<(DesktopAction, DesktopRow)> {
        let row = |title: String, value: Option<&'static str>| DesktopRow {
            title: title.into(),
            on: None,
            value: value.map(Into::into),
            disabled: false,
        };
        let items = self.hidden_items();
        let count = items.len();
        let from = page_start(from, count);
        let mut rows = vec![(DesktopAction::HiddenItems, row("Back to Settings".to_owned(), None))];
        rows.extend(items.into_iter().enumerate().skip(from).take(PAGE).map(|(index, item)| {
            (DesktopAction::ShowAgain(index), row(item.name, Some("Show again")))
        }));
        if count > PAGE {
            let last = (from + PAGE).min(count);
            let title = format!("More: {} to {last} of {count} shown", from + 1);
            rows.push((DesktopAction::MoreHidden, row(title, None)));
        }
        rows
    }

    pub(super) fn run_hidden(&mut self, action: DesktopAction, now: f64) {
        match action {
            DesktopAction::HiddenItems if self.hidden_page.is_some() => self.leave_hidden_page(),
            DesktopAction::HiddenItems => {
                self.hidden_page = Some(0);
                self.settings_focus = DesktopAction::ShowAgain(0);
            }
            DesktopAction::MoreHidden => {
                let count = self.hidden_items().len();
                let from = page_start(self.hidden_page.unwrap_or(0), count);
                self.hidden_page = Some(next_page(from, count));
            }
            DesktopAction::ShowAgain(index) => {
                let items = self.hidden_items();
                let Some(item) = items.get(index) else {
                    return;
                };
                if item.game {
                    library::set_hidden(&self.data_dir, &item.id, false);
                    self.content.hidden_games.retain(|game| game.id != item.id);
                } else {
                    crate::apps::set_hidden(&self.data_dir, &item.id, false);
                    self.content.hidden_apps.retain(|app| app.id != item.id);
                }
                self.say(format!("Showing {} again", item.name), now);
                // The list is read again, so the item is back in its place.
                self.reload = true;
                let left = items.len() - 1;
                if left == 0 {
                    self.leave_hidden_page();
                } else {
                    self.settings_focus = DesktopAction::ShowAgain(index.min(left - 1));
                }
            }
            _ => {}
        }
    }

    /// Goes back from the page to the rest of Settings.
    pub(super) fn leave_hidden_page(&mut self) {
        if self.hidden_page.take().is_some() {
            self.settings_focus = DesktopAction::HiddenItems;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pages_go_round() {
        assert_eq!(next_page(0, PAGE + 1), PAGE);
        assert_eq!(next_page(PAGE, PAGE + 1), 0);
        assert_eq!(next_page(0, PAGE), 0);
    }

    #[test]
    fn a_page_that_is_gone_gives_way_to_the_last_one() {
        assert_eq!(page_start(PAGE, PAGE + 1), PAGE);
        assert_eq!(page_start(PAGE, PAGE), 0);
        assert_eq!(page_start(PAGE, 0), 0);
    }
}
