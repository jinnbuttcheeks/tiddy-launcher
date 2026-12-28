//! The performance lab's bench: times Tiddy's own code on made-up
//! libraries of several sizes, and counts what it allocates.
//!
//! `cargo run --release --example lab` prints one line per measurement.
//! `cargo run --release --example lab -- --check docs/budgets.txt` also
//! compares the medians with the budgets in that file and fails if one is
//! over. It opens no window, and reads only files it made itself in a
//! temporary folder; with `--this-pc` it reads this PC's own games and apps too. It is an example, so none of it is in the program.

use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, Pos2, Rect, Vec2};
use tiddy::images::Images;
use tiddy::model::{App, Game, LaunchSpec, Source};
use tiddy::perf::Samples;
use tiddy::pill::panel::{self, Frame};
use tiddy::ui::screens::GridState;
use tiddy::ui::search;
use tiddy::ui::theme::Look;
use tiddy::ui::widgets::Springs;

/// Counts allocations on their way to the system's allocator.
struct Counting;

static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);

// SAFETY: every call is passed to the system allocator unchanged.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        unsafe { System.dealloc(at, layout) }
    }
    unsafe fn realloc(&self, at: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        unsafe { System.realloc(at, layout, size) }
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

/// The medians measured, by name, for checking against the budgets.
struct Lab {
    medians: Vec<(String, f64)>,
}

impl Lab {
    /// Runs `work` `times` times and prints how long it took.
    fn time<T>(&mut self, name: &str, times: usize, mut work: impl FnMut() -> T) {
        std::hint::black_box(work());
        let before = ALLOCATIONS.load(Ordering::Relaxed);
        let mut samples = Samples::default();
        // Room for the samples is not the work's doing.
        for _ in 0..times {
            let started = Instant::now();
            std::hint::black_box(work());
            samples.add(started.elapsed());
        }
        let allocations = (ALLOCATIONS.load(Ordering::Relaxed) - before) / times as u64;
        println!("{} allocs={allocations}", samples.line(name));
        self.medians
            .push((name.to_owned(), samples.percentile(50.0)));
    }
}

const FIRST: [&str; 12] = [
    "Star", "Dark", "Iron", "Project", "Super", "Call of", "The Last", "Grand", "Silent", "Neon",
    "Deep", "Red",
];
const SECOND: [&str; 10] = [
    "Wanderer", "Frontier", "Zomboid", "Protocol", "Horizon", "Kingdom", "Drive", "Legends",
    "Command", "Odyssey",
];

fn made_up_name(index: usize) -> String {
    format!(
        "{} {} {index}",
        FIRST[index % FIRST.len()],
        SECOND[(index / 5) % SECOND.len()]
    )
}

fn game(index: usize, cover: Option<&Path>) -> Game {
    Game {
        id: format!("steam:{index}"),
        source: Source::Steam,
        name: made_up_name(index),
        cover: cover.map(Path::to_path_buf),
        hero: None,
        logo: None,
        launch: LaunchSpec::SteamApp {
            appid: index as u32,
        },
        last_played: Some(1_700_000_000 + index as u64),
        install_dir: None,
        process_name: None,
        missing: false,
    }
}

fn app(index: usize) -> App {
    App {
        id: format!(r"c:\menu\app {index}.lnk"),
        name: format!("App {}", made_up_name(index)),
        shortcut: PathBuf::from(format!(r"C:\menu\App {index}.png")),
        pinned: index < 8,
        launches: 0,
    }
}

fn write(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().expect("a folder")).expect("the folder is made");
    std::fs::write(path, bytes).expect("the file is written");
}

/// A Steam folder holding `count` installed games with pictures.
fn made_up_steam(root: &Path, count: usize) {
    write(
        &root.join(r"steamapps\libraryfolders.vdf"),
        b"\"libraryfolders\"\n{\n}\n",
    );
    for index in 0..count {
        let id = 1000 + index;
        let text = format!(
            "\"AppState\"\n{{\n\"appid\" \"{id}\"\n\"name\" \"{}\"\n\"StateFlags\" \"4\"\n\"installdir\" \"g{id}\"\n\"LastPlayed\" \"{}\"\n}}\n",
            made_up_name(index),
            1_700_000_000 + index
        );
        write(
            &root.join(format!(r"steamapps\appmanifest_{id}.acf")),
            text.as_bytes(),
        );
        for picture in ["library_600x900.jpg", "library_hero.jpg", "logo.png"] {
            write(
                &root.join(format!(r"appcache\librarycache\{id}\{picture}")),
                b"x",
            );
        }
    }
}

/// Draws one frame with `draw` in a panel-sized area, up to and including
/// the triangles the graphics card is given.
fn one_frame(ctx: &egui::Context, mut draw: impl FnMut(&Frame<'_>)) -> usize {
    let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(860.0, 600.0));
    let input = egui::RawInput {
        screen_rect: Some(screen),
        ..Default::default()
    };
    let output = ctx.run_ui(input, |ui| {
        draw(&Frame {
            ui,
            area: panel::content_area(screen),
            alpha: 1.0,
            enter: 1.0,
            fade: 1.0,
            dt: 1.0 / 240.0,
            icon_cache: Path::new("none"),
            theme: Look::Dark.theme(),
            accent: Color32::WHITE,
        });
    });
    ctx.tessellate(output.shapes, output.pixels_per_point).len()
}

fn search_lines(lab: &mut Lab) {
    for (games, apps) in [(10, 100), (100, 500), (500, 1000), (1000, 5000)] {
        let games: Vec<Game> = (0..games).map(|index| game(index, None)).collect();
        let apps: Vec<App> = (0..apps).map(app).collect();
        let index = search::Index::new(
            games.iter().map(|game| game.name.as_str()),
            apps.iter().map(|app| app.name.as_str()),
        );
        for query in ["s", "zom", "command 19", "zzzz"] {
            let name = format!("search {}+{} '{query}'", games.len(), apps.len());
            lab.time(&name, 400, || index.find(query, panel::MAX_RESULTS));
        }
    }
}

fn library_lines(lab: &mut Lab, scratch: &Path) {
    for count in [10, 100, 500, 1000] {
        let root = scratch.join(format!("steam-{count}"));
        made_up_steam(&root, count);
        let data = scratch.join(format!("data-{count}"));
        std::fs::create_dir_all(&data).expect("the folder is made");
        lab.time(&format!("read {count} Steam games"), 7, || {
            tiddy::library::split(&data, tiddy::library::read_steam(Some(&root)))
        });
    }
    for count in [500, 5000] {
        let menu = scratch.join(format!("menu-{count}"));
        for index in 0..count {
            write(
                &menu.join(format!(
                    r"Folder {}\App {}.lnk",
                    index % 40,
                    made_up_name(index)
                )),
                b"",
            );
        }
        lab.time(&format!("read {count} shortcuts"), 7, || {
            tiddy::apps::scan(std::slice::from_ref(&menu))
        });
        let more: Vec<App> = (0..count).map(app).collect();
        let scanned = tiddy::apps::scan(std::slice::from_ref(&menu));
        lab.time(&format!("merge {count} apps"), 7, || {
            let mut apps = scanned.clone();
            tiddy::apps::merge(&mut apps, more.clone());
            apps
        });
    }
    let games: Vec<Game> = (0..1000).map(|index| game(index, None)).collect();
    lab.time("sort 1000 games by last played", 50, || {
        tiddy::content::recent_first(games.clone(), &Default::default())
    });
}

/// Times reading the games and apps of this PC, whatever they are: the first
/// read, one after a change, and a look that finds nothing changed.
fn this_pc_lines(lab: &mut Lab, scratch: &Path) {
    let data = scratch.join("this-pc");
    std::fs::create_dir_all(&data).expect("the folder is made");
    let settings = tiddy::settings::Settings::default();
    let first = tiddy::content::load(&data, &settings);
    println!(
        "this PC: {} games, {} apps",
        first.all_games.len(),
        first.all_apps.len()
    );
    lab.time("this PC, first read", 7, || {
        tiddy::content::load(&data, &settings)
    });
    let mut reader = tiddy::content::Reader::default();
    reader.load(&data, &settings);
    lab.time("this PC, read again", 50, || reader.load(&data, &settings));
    lab.time("this PC, nothing changed", 50, || {
        assert!(reader.load_if_changed(&data, &settings).is_none());
    });
    // The pictures Home shows, as they load after having been let go of.
    let ctx = egui::Context::default();
    let mut pictures = |name: &str, size: u32, paths: Vec<PathBuf>| {
        if paths.is_empty() {
            return;
        }
        let name = format!("this PC, load {} {name}", paths.len());
        lab.time(&name, 7, || {
            let mut images = Images::default();
            load_all(&ctx, &mut images, &paths, size)
        });
    };
    let games = &first.games;
    pictures(
        "covers",
        480,
        games.iter().filter_map(|game| game.cover.clone()).collect(),
    );
    pictures(
        "backgrounds",
        900,
        games.iter().filter_map(|game| game.hero.clone()).collect(),
    );
    pictures(
        "background",
        900,
        games
            .iter()
            .filter_map(|game| game.hero.clone())
            .take(1)
            .collect(),
    );
    pictures(
        "logos",
        400,
        games.iter().filter_map(|game| game.logo.clone()).collect(),
    );
}

fn drawing_lines(lab: &mut Lab) {
    let nobody = HashSet::new();
    for count in [10, 1000, 5000] {
        let ctx = egui::Context::default();
        ctx.set_fonts(tiddy::ui::fonts::definitions());
        let games: Vec<Game> = (0..count).map(|index| game(index, None)).collect();
        let apps: Vec<App> = (0..count).map(app).collect();
        let (mut images, mut springs, mut hits) =
            (Images::default(), Springs::default(), Vec::new());
        springs.set_response(None);
        let mut state = GridState::default();
        lab.time(&format!("draw Library, {count} games"), 400, || {
            hits.clear();
            one_frame(&ctx, |frame| {
                panel::library(
                    frame,
                    &games,
                    &[],
                    &[],
                    &nobody,
                    false,
                    "All",
                    &mut state,
                    &mut images,
                    &mut springs,
                    &mut hits,
                );
            })
        });
        let mut state = GridState::default();
        lab.time(&format!("draw Apps, {count} apps"), 400, || {
            hits.clear();
            one_frame(&ctx, |frame| {
                panel::apps(
                    frame,
                    &apps,
                    &[],
                    &nobody,
                    &mut state,
                    &mut images,
                    &mut springs,
                    &mut hits,
                );
            })
        });
    }
}

/// Waits until every picture asked for has been decoded or has failed.
fn load_all(ctx: &egui::Context, images: &mut Images, paths: &[PathBuf], size: u32) -> usize {
    let give_up = Instant::now() + Duration::from_secs(60);
    loop {
        let ready = paths
            .iter()
            .filter(|path| images.get(ctx, path, size).is_some())
            .count();
        if images.idle() || Instant::now() > give_up {
            return ready;
        }
        std::thread::sleep(Duration::from_micros(200));
    }
}

fn picture_lines(lab: &mut Lab, scratch: &Path) {
    let folder = scratch.join("pictures");
    std::fs::create_dir_all(&folder).expect("the folder is made");
    let covers: Vec<PathBuf> = (0..24)
        .map(|index| {
            let path = folder.join(format!("cover-{index}.jpg"));
            image::RgbImage::from_fn(600, 900, |x, y| {
                image::Rgb([(x ^ y) as u8, (x + index) as u8, (y * 3) as u8])
            })
            .save(&path)
            .expect("the picture is saved");
            path
        })
        .collect();
    let ctx = egui::Context::default();
    lab.time("load 24 covers, 600x900", 7, || {
        let mut images = Images::default();
        assert_eq!(load_all(&ctx, &mut images, &covers, 480), covers.len());
    });
    // Pictures that are missing, empty, cut short or not pictures at all
    // must fail quietly, and only once.
    let whole = std::fs::read(&covers[0]).expect("the picture is there");
    let bad: Vec<PathBuf> = [
        ("missing.jpg", None),
        ("empty.jpg", Some(&whole[..0])),
        ("short.jpg", Some(&whole[..200])),
        ("text.png", Some(&b"not a picture"[..])),
    ]
    .into_iter()
    .map(|(name, bytes)| {
        let path = folder.join(name);
        if let Some(bytes) = bytes {
            write(&path, bytes);
        }
        path
    })
    .collect();
    lab.time("load 4 broken pictures", 7, || {
        let mut images = Images::default();
        assert_eq!(load_all(&ctx, &mut images, &bad, 480), 0);
    });
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let scratch = tempfile::tempdir().expect("a temporary folder");
    let mut lab = Lab {
        medians: Vec::new(),
    };
    search_lines(&mut lab);
    library_lines(&mut lab, scratch.path());
    if args.iter().any(|arg| arg == "--this-pc") {
        this_pc_lines(&mut lab, scratch.path());
    }
    drawing_lines(&mut lab);
    picture_lines(&mut lab, scratch.path());

    let Some(budgets) = args
        .iter()
        .position(|arg| arg == "--check")
        .and_then(|at| args.get(at + 1))
    else {
        return;
    };
    // Each line is a name, a tab and the most microseconds its median may
    // take. Lines that start with `#` are notes.
    let budgets = std::fs::read_to_string(budgets).expect("the budgets can be read");
    let mut over = 0;
    for line in budgets.lines().filter(|line| !line.starts_with('#')) {
        let Some((name, most)) = line.split_once('\t') else {
            continue;
        };
        let most: f64 = most.trim().parse().expect("a budget is a number");
        match lab.medians.iter().find(|(have, _)| have == name) {
            Some((_, took)) if *took <= most => {}
            Some((_, took)) => {
                over += 1;
                println!("OVER BUDGET: {name}: {took:.1} us, at most {most:.1}");
            }
            None => {
                over += 1;
                println!("NOT MEASURED: {name}");
            }
        }
    }
    println!("{over} over budget");
    std::process::exit(i32::from(over > 0));
}
