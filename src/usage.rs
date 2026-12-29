//! Pins and launch counts, which decide what the home screen shows.

use std::collections::HashMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::model::App;
use crate::store;

const FILE: &str = "usage.json";

/// What the owner has pinned and how often things were opened.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Usage {
    /// App ids, in the order they were pinned.
    pub pins: Vec<String>,
    /// How many times each app was opened from the launcher.
    pub app_launches: HashMap<String, u32>,
    /// Unix time each game was last started from the launcher.
    pub game_launches: HashMap<String, u64>,
    /// Game ids kept at the front of Home's row, in the order they were pinned.
    pub game_pins: Vec<String>,
}

/// Loads the usage record.
pub fn load(dir: &Path) -> Usage {
    store::load(dir, FILE)
}

/// Counts one opening of app `id`.
pub fn record_app(dir: &Path, id: &str) {
    change(dir, |usage| {
        *usage.app_launches.entry(id.to_owned()).or_insert(0) += 1;
        true
    });
}

/// Records that game `id` was started at `unix_time`.
pub fn record_game(dir: &Path, id: &str, unix_time: u64) {
    change(dir, |usage| {
        let latest = usage.game_launches.entry(id.to_owned()).or_insert(0);
        *latest = (*latest).max(unix_time);
        true
    });
}

/// Pins or unpins app `id`. Pinning something already pinned keeps its place.
pub fn set_pin(dir: &Path, id: &str, pinned: bool) {
    change(dir, |usage| {
        let position = usage.pins.iter().position(|pin| pin == id);
        match (pinned, position) {
            (true, None) => usage.pins.push(id.to_owned()),
            (false, Some(index)) => {
                usage.pins.remove(index);
            }
            _ => return false,
        }
        true
    });
}

/// Has `with` change the record, and saves it if that returns true.
fn change(dir: &Path, with: impl FnOnce(&mut Usage) -> bool) {
    let _ = store::change(dir, FILE, with);
}

/// Replaces the usage record. Used once to seed pins on first run.
pub fn save(dir: &Path, usage: &Usage) {
    let _ = store::save(dir, FILE, usage);
}

/// True once a usage record has been written.
pub fn exists(dir: &Path) -> bool {
    dir.join(FILE).is_file()
}

/// Pins a game to Home, or takes it off.
pub fn set_game_pin(dir: &Path, id: &str, pinned: bool) {
    change(dir, |usage| {
        usage.game_pins.retain(|pin| pin != id);
        if pinned {
            usage.game_pins.push(id.to_owned());
        }
        true
    });
}

/// Moves the item at `from` so that it ends up at `to`, shifting the items
/// between along by one. Returns false, changing nothing, when either
/// position is outside `items` or they are the same.
pub fn move_item<T>(items: &mut Vec<T>, from: usize, to: usize) -> bool {
    if from >= items.len() || to >= items.len() || from == to {
        return false;
    }
    let item = items.remove(from);
    items.insert(to, item);
    true
}

/// Where an item taken from `from` ends up when it is dropped into the gap
/// before position `gap` (the gap after the last item is `len`): the gap
/// is counted with the item still in place, so a gap after it is one less
/// once it has been taken out.
pub fn drop_position(from: usize, gap: usize) -> usize {
    if gap > from { gap - 1 } else { gap }
}

/// The pins with the ones on Home put in the order `shown`. The slots that
/// held the pins now shown on Home take them in their new order; pins that
/// are not on Home (an app that is gone, or one past the last place) keep
/// their own slots, so they come back where they were.
pub fn reorder_pins(pins: &[String], shown: &[String]) -> Vec<String> {
    let mut next = shown.iter();
    pins.iter()
        .map(|pin| {
            if shown.contains(pin) {
                next.next().cloned().unwrap_or_else(|| pin.clone())
            } else {
                pin.clone()
            }
        })
        .collect()
}

/// Saves the order of the pins on Home: `shown` is their app ids, in the
/// order the owner arranged them.
pub fn set_pin_order(dir: &Path, shown: &[String]) {
    change(dir, |usage| {
        let reordered = reorder_pins(&usage.pins, shown);
        let changed = reordered != usage.pins;
        usage.pins = reordered;
        changed
    });
}

/// Up to `n` apps for the home screen: the apps the owner pinned, in pin
/// order, and nothing else. Until something is pinned, the most opened
/// apps stand in. The returned apps carry their `pinned` flag and launch
/// count.
pub fn home_apps(apps: &[App], usage: &Usage, n: usize) -> Vec<App> {
    let with_usage = |app: &App| App {
        pinned: usage.pins.contains(&app.id),
        launches: usage.app_launches.get(&app.id).copied().unwrap_or(0),
        ..app.clone()
    };
    let mut home: Vec<App> = usage
        .pins
        .iter()
        .filter_map(|pin| apps.iter().find(|app| &app.id == pin))
        .map(with_usage)
        .collect();
    if home.is_empty() {
        home = apps
            .iter()
            .filter(|app| {
                usage.app_launches.get(&app.id).is_some_and(|&n| n > 0)
                    && !usage.pins.contains(&app.id)
            })
            .map(with_usage)
            .collect();
        home.sort_by_cached_key(|app| {
            (std::cmp::Reverse(app.launches), app.name.to_lowercase())
        });
    }
    home.truncate(n);
    home
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn app(id: &str) -> App {
        App {
            id: id.to_owned(),
            name: id.to_uppercase(),
            shortcut: PathBuf::from(format!("{id}.lnk")),
            pinned: false,
            launches: 0,
        }
    }

    fn ids(apps: &[App]) -> Vec<&str> {
        apps.iter().map(|a| a.id.as_str()).collect()
    }

    #[test]
    fn home_apps_are_the_pinned_ones_in_pin_order_and_nothing_else() {
        let apps = [app("a"), app("b"), app("c"), app("d")];
        let usage = Usage {
            pins: vec!["c".into(), "a".into()],
            app_launches: HashMap::from([("b".into(), 9), ("d".into(), 2)]),
            ..Usage::default()
        };
        let home = home_apps(&apps, &usage, 3);
        assert_eq!(ids(&home), ["c", "a"]);
        assert!(home[0].pinned && home[1].pinned);
        assert_eq!(ids(&home_apps(&apps, &usage, 1)), ["c"]);
    }

    #[test]
    fn until_something_is_pinned_the_most_opened_apps_stand_in() {
        let apps = [app("a"), app("b"), app("c"), app("d")];
        let usage = Usage {
            app_launches: HashMap::from([("b".into(), 9), ("d".into(), 2)]),
            ..Usage::default()
        };
        let home = home_apps(&apps, &usage, 3);
        assert_eq!(ids(&home), ["b", "d"]);
        assert_eq!(home[0].launches, 9);
    }

    #[test]
    fn home_apps_never_repeats_a_pinned_app() {
        let apps = [app("a"), app("b")];
        let usage = Usage {
            pins: vec!["a".into()],
            app_launches: HashMap::from([("a".into(), 50), ("b".into(), 1)]),
            ..Usage::default()
        };
        assert_eq!(ids(&home_apps(&apps, &usage, 5)), ["a"]);
    }

    #[test]
    fn home_apps_skips_pins_for_apps_that_are_gone_and_unopened_apps() {
        let apps = [app("a"), app("b")];
        let usage = Usage {
            pins: vec!["uninstalled".into(), "a".into()],
            ..Usage::default()
        };
        assert_eq!(ids(&home_apps(&apps, &usage, 5)), ["a"]);
    }

    #[test]
    fn record_app_increments_and_persists() {
        let dir = tempfile::tempdir().unwrap();
        record_app(dir.path(), "a");
        record_app(dir.path(), "a");
        assert_eq!(load(dir.path()).app_launches.get("a"), Some(&2));
    }

    #[test]
    fn record_game_keeps_the_latest_time() {
        let dir = tempfile::tempdir().unwrap();
        record_game(dir.path(), "steam:570", 100);
        record_game(dir.path(), "steam:570", 200);
        assert_eq!(load(dir.path()).game_launches.get("steam:570"), Some(&200));
    }

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    #[test]
    fn moving_an_item_shifts_the_ones_between() {
        let mut items = vec!["a", "b", "c", "d"];
        assert!(move_item(&mut items, 0, 2));
        assert_eq!(items, ["b", "c", "a", "d"]);
        assert!(move_item(&mut items, 3, 0));
        assert_eq!(items, ["d", "b", "c", "a"]);
        assert!(move_item(&mut items, 1, 2));
        assert_eq!(items, ["d", "c", "b", "a"]);
    }

    #[test]
    fn moving_nowhere_or_out_of_range_changes_nothing() {
        let mut items = vec!["a", "b", "c"];
        assert!(!move_item(&mut items, 1, 1));
        assert!(!move_item(&mut items, 3, 0));
        assert!(!move_item(&mut items, 0, 3));
        assert!(!move_item(&mut Vec::<u8>::new(), 0, 0));
        assert_eq!(items, ["a", "b", "c"]);
    }

    #[test]
    fn a_drop_into_a_gap_lands_where_the_gap_is() {
        // Taking the second of four and dropping it before the first.
        assert_eq!(drop_position(1, 0), 0);
        // Dropping it into the gaps either side of itself leaves it put.
        assert_eq!(drop_position(1, 1), 1);
        assert_eq!(drop_position(1, 2), 1);
        // Dropping it after the third, and after the last.
        assert_eq!(drop_position(1, 3), 2);
        assert_eq!(drop_position(1, 4), 3);
        let mut items = vec!["a", "b", "c", "d"];
        move_item(&mut items, 1, drop_position(1, 4));
        assert_eq!(items, ["a", "c", "d", "b"]);
    }

    #[test]
    fn reordering_puts_the_shown_pins_in_their_new_order() {
        let pins = strings(&["a", "b", "c"]);
        assert_eq!(
            reorder_pins(&pins, &strings(&["c", "a", "b"])),
            ["c", "a", "b"]
        );
    }

    #[test]
    fn pins_not_on_home_keep_their_slots() {
        // "gone" is pinned but no longer installed, so Home shows a, b, c.
        let pins = strings(&["a", "gone", "b", "c"]);
        assert_eq!(
            reorder_pins(&pins, &strings(&["b", "c", "a"])),
            ["b", "gone", "c", "a"]
        );
        // Nothing moved: the pins come back exactly as they were.
        assert_eq!(reorder_pins(&pins, &strings(&["a", "b", "c"])), pins);
    }

    #[test]
    fn the_pin_order_is_saved_and_an_old_record_loads_in_its_own_order() {
        let dir = tempfile::tempdir().unwrap();
        // A record written before pins could be moved.
        std::fs::write(
            dir.path().join(FILE),
            r#"{ "pins": ["a", "b", "c"], "app_launches": { "a": 3 } }"#,
        )
        .unwrap();
        assert_eq!(load(dir.path()).pins, ["a", "b", "c"]);
        set_pin_order(dir.path(), &strings(&["c", "a", "b"]));
        let usage = load(dir.path());
        assert_eq!(usage.pins, ["c", "a", "b"]);
        // Everything else in the record is kept.
        assert_eq!(usage.app_launches.get("a"), Some(&3));
        // Home shows them in the new order.
        let apps = [app("a"), app("b"), app("c")];
        assert_eq!(ids(&home_apps(&apps, &usage, 5)), ["c", "a", "b"]);
    }

    #[test]
    fn set_pin_adds_once_and_removes() {
        let dir = tempfile::tempdir().unwrap();
        set_pin(dir.path(), "a", true);
        set_pin(dir.path(), "b", true);
        set_pin(dir.path(), "a", true);
        assert_eq!(load(dir.path()).pins, ["a", "b"]);
        set_pin(dir.path(), "a", false);
        assert_eq!(load(dir.path()).pins, ["b"]);
    }
}
