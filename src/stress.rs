//! Long random runs over the parts of Tiddy that hold no window and touch
//! nothing on the PC. Every run starts from a fixed number, so one that fails
//! fails again. The places of the pill have a run of their own in
//! [`crate::placement`].

use std::sync::Arc;

use crate::pad::Nav;
use crate::pill::state::{Phase, Shell};
use crate::tasks::{Facts, Key, Load, Process, Sort, Window};
use crate::ui::screens::{Browse, Bumper, Screen};
use crate::ui::{grid, search};

struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % limit as u64) as usize
    }

    fn one_in(&mut self, many: usize) -> bool {
        self.below(many) == 0
    }
}

#[test]
fn ten_thousand_openings_and_closings_end_where_they_should() {
    let mut random = Random(0x9E37_79B9_7F4A_7C15);
    let mut shell = Shell::new();
    for step in 0..10_000 {
        let wanted = match random.below(3) {
            0 => {
                shell.open();
                true
            }
            1 => {
                shell.close();
                false
            }
            _ => {
                let wanted = !shell.wants_open();
                shell.toggle();
                wanted
            }
        };
        assert_eq!(shell.wants_open(), wanted, "step {step}");
        // Some frames of the animation, which may be cut short by the next.
        for _ in 0..random.below(4) {
            shell.tick(false);
            assert_eq!(shell.wants_open(), wanted);
        }
        if random.one_in(2) {
            shell.tick(true);
            let rest = if wanted { Phase::Open } else { Phase::Closed };
            assert_eq!(shell.phase(), rest, "step {step}");
        }
        assert_eq!(shell.accepts_input(), wanted);
        assert!(shell.window_open() || !wanted);
    }
}

#[test]
fn ten_thousand_changes_of_screen_never_lead_nowhere() {
    let mut random = Random(0xD1B5_4A32_D192_ED03);
    let mut browse = Browse::default();
    for step in 0..10_000 {
        // The tabs that can be switched off come and go.
        if random.one_in(50) {
            browse.peek = random.one_in(2);
            browse.music = random.one_in(2);
            browse.tasks = random.one_in(2);
            if !browse.has(browse.screen) {
                browse.go(Screen::Home);
            }
        }
        match random.below(6) {
            0 => browse.open_power(),
            1 => browse.close_power(),
            _ => match browse.bumper(random.one_in(2)) {
                Bumper::Go(screen) => browse.go(screen),
                Bumper::OpenPower => browse.open_power(),
            },
        }
        assert!(
            browse.has(browse.screen),
            "step {step}: {:?}",
            browse.screen
        );
        if let Some(power) = &mut browse.power {
            power.move_by(random.below(9) as i32 - 4);
            // Nothing is ever chosen by the first press that has to be
            // confirmed.
            let _ = power.back();
        }
    }
    // Going one way passes every screen there is and comes round.
    browse = Browse {
        peek: true,
        music: true,
        tasks: true,
        ..Browse::default()
    };
    let mut seen = std::collections::HashSet::new();
    for _ in 0..Screen::ALL.len() + 1 {
        match browse.bumper(true) {
            Bumper::Go(screen) => {
                browse.go(screen);
                seen.insert(screen.title());
            }
            Bumper::OpenPower => browse.open_power(),
        }
    }
    assert_eq!(seen.len(), Screen::ALL.len());
}

#[test]
fn ten_thousand_steps_through_grids_of_any_size_stay_on_a_tile() {
    let mut random = Random(0xA076_1D64_78BD_642F);
    let steps = [Nav::Up, Nav::Down, Nav::Left, Nav::Right];
    let (mut at, mut length, mut columns) = (0, 500, 6);
    for _ in 0..10_000 {
        // The list may change under the focus, as after a search.
        if random.one_in(20) {
            length = random.below(700);
            columns = 1 + random.below(12);
        }
        at = grid::step(at, length, columns, steps[random.below(4)]);
        assert!(at < length.max(1), "{at} of {length}");
    }
}

#[test]
fn ten_thousand_searches_among_hundreds_give_only_what_is_there() {
    let mut random = Random(0xE703_7ED1_A0B4_28DB);
    let letters: Vec<char> = "abcdeghilmnoprstuvwz 0123-:'"
        .chars()
        .chain([
            '\u{e9}',
            '\u{df}',
            '\u{130}',
            '\u{30b2}',
            '\u{1f3ae}',
            '\u{301}',
        ])
        .collect();
    let mut word = |most: usize| -> String {
        let length = random.below(most + 1);
        (0..length)
            .map(|_| letters[random.below(letters.len())])
            .collect()
    };
    let names: Vec<String> = (0..900).map(|_| word(30)).collect();
    let index = search::Index::new(
        names[..400].iter().map(String::as_str),
        names[400..].iter().map(String::as_str),
    );
    let mut hits = 0;
    for number in 0..10_000 {
        // Some are the beginning of a name, as somebody types it.
        let query = if number % 4 == 0 {
            names[number % names.len()].chars().take(4).collect()
        } else {
            word(6)
        };
        let found = index.find(&query, 8);
        hits += found.len();
        assert!(found.len() <= 8 && found.iter().all(|&at| at < names.len()));
        let once: std::collections::HashSet<_> = found.iter().collect();
        assert_eq!(once.len(), found.len(), "{query:?} gives one twice");
        assert_eq!(found, index.find(&query, 8));
    }
    assert!(hits > 5_000, "{hits}");
}

/// Programs that start, end, and take over the numbers of others.
#[test]
fn a_thousand_changes_of_what_runs_lose_no_process() {
    let mut random = Random(0x5899_65CC_7537_4CC3);
    let programs = ["game.exe", "helper.exe", "explorer.exe", "chat.exe", ""];
    let mut born = 1;
    let mut running: Vec<Process> = Vec::new();
    for step in 0..1_000 {
        for _ in 0..random.below(12) {
            born += 1;
            let program = programs[random.below(programs.len())];
            let id = 4 * (1 + random.below(400)) as u32;
            running.retain(|one| one.key.id != id);
            running.push(Process {
                key: Key {
                    id,
                    // Windows does not always say.
                    born: if random.one_in(10) { 0 } else { born },
                },
                parent: 4 * random.below(401) as u32,
                facts: Arc::new(Facts {
                    path: if program.is_empty() {
                        String::new()
                    } else {
                        format!("C:\\{program}")
                    },
                    program: program.to_owned(),
                    ..Facts::default()
                }),
                cpu: [None, Some(0.0), Some(12.5), Some(f32::NAN)][random.below(4)],
                memory: random.one_in(2).then_some(random.below(1 << 30) as u64),
                io: None,
                gpu: None,
            });
        }
        while random.one_in(2) && !running.is_empty() {
            running.swap_remove(random.below(running.len()));
        }
        let windows: Vec<(u32, Window)> = (0..random.below(30))
            .map(|handle| {
                // Some belong to a process that is gone already.
                let id = 4 * random.below(401) as u32;
                let window = Window {
                    handle: handle as isize + 1,
                    holder: id,
                    title: String::new(),
                    hung: false,
                    minimized: false,
                };
                (id, window)
            })
            .collect();
        let (mut apps, rest) = crate::tasks::group(running.clone(), windows);
        let count: usize = apps
            .iter()
            .chain(&rest)
            .map(|app| app.processes.len())
            .sum();
        assert_eq!(count, running.len(), "step {step}");
        assert!(rest.iter().all(|app| app.windows.is_empty()));
        apps.extend(rest);
        for app in &apps {
            assert!(!app.processes.is_empty());
        }
        // In any order there is, forwards and backwards.
        let mut sort = Sort::Cpu;
        for turn in 0..14 {
            let mut rows: Vec<(String, Load, u64)> = apps
                .iter()
                .map(|app| (app.name().to_owned(), app.load(), app.main().key.born))
                .collect();
            rows.sort_by(|a, b| {
                crate::tasks::order(
                    sort,
                    turn % 2 == 1,
                    (a.0.as_str(), &a.1, a.2),
                    (b.0.as_str(), &b.1, b.2),
                )
            });
            sort = sort.next();
        }
    }
}

/// Saved data that is broken in every way chance finds is read as something,
/// and never stops Tiddy.
#[test]
fn a_thousand_damaged_files_are_survived() {
    let mut random = Random(0x1D8E_4E27_C47D_124F);
    let dir = tempfile::tempdir().unwrap();
    let settings = crate::settings::Settings::default();
    crate::store::save(dir.path(), "settings.json", &settings).unwrap();
    let good = std::fs::read(dir.path().join("settings.json")).unwrap();
    let usage = crate::usage::Usage {
        pins: (0..300).map(|number| format!("app{number}")).collect(),
        ..Default::default()
    };
    crate::store::save(dir.path(), "usage.json", &usage).unwrap();
    let list = std::fs::read(dir.path().join("usage.json")).unwrap();
    for _ in 0..1_000 {
        for (file, whole) in [("settings.json", &good), ("usage.json", &list)] {
            let mut bytes = whole.clone();
            match random.below(4) {
                0 => bytes.truncate(random.below(bytes.len())),
                1 => {
                    for _ in 0..1 + random.below(8) {
                        let at = random.below(bytes.len());
                        bytes[at] = random.below(256) as u8;
                    }
                }
                2 => bytes.fill(0),
                _ => {
                    let from = random.below(bytes.len());
                    let to = from + random.below(bytes.len() - from);
                    bytes.drain(from..to);
                }
            }
            std::fs::write(dir.path().join(file), bytes).unwrap();
        }
        let _: crate::settings::Settings = crate::store::load(dir.path(), "settings.json");
        let _ = crate::usage::load(dir.path());
    }
    // What is put aside does not pile up.
    let files = std::fs::read_dir(dir.path()).unwrap().count();
    assert!(files < 40, "{files} files");
}
