#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;

use tiddy::pill::{PillApp, PillLaunch};
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, GetLastError};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_SHIFT};
use windows::core::w;

fn main() -> eframe::Result {
    // A copy of Tiddy started only to open one thing as the owner, without
    // administrator rights, when Explorer's desktop is not there to do it.
    // Handled before anything else so that no other flag can be read from
    // what it is asked to open.
    let raw: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    if raw
        .first()
        .is_some_and(|flag| flag == tiddy::as_user::OPEN_FLAG)
    {
        std::process::exit(tiddy::as_user::serve_open(&raw[1..]) as i32);
    }
    // Peek's browser: a process of its own, without administrator rights,
    // that holds one web page and nothing of Tiddy's interface.
    if raw
        .first()
        .is_some_and(|flag| flag == tiddy::peek::browser::FLAG)
    {
        std::process::exit(tiddy::peek::host::run(&raw[1..]));
    }
    // Measure the screen in real pixels from the start. The desktop's icon
    // positions are in real pixels, and so is everything Tiddy compares
    // them with.
    // SAFETY: the call takes a constant and has no preconditions. It fails
    // harmlessly if awareness has already been set.
    unsafe {
        let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        );
    }
    tiddy::start::at_ordinary_priority();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |flag: &str| args.iter().any(|a| a == flag);
    let value_of = |flag: &str| {
        args.iter()
            .position(|a| a == flag)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };

    // Tiddy is a windowed program, so it has no console of its own. When it
    // is run with a flag from a terminal, borrow that terminal so the
    // flag's output is visible there.
    if tiddy::start::prints(&args) {
        // SAFETY: the call takes a constant. It fails harmlessly when there
        // is no parent console or output is already redirected.
        unsafe {
            let _ = windows::Win32::System::Console::AttachConsole(
                windows::Win32::System::Console::ATTACH_PARENT_PROCESS,
            );
        }
    }
    if has("--install") {
        // Copy Tiddy to its per-user programs folder and register that copy
        // to start at sign-in.
        // One that is running is asked to close first, so that it puts
        // back what it changed.
        for path in [tiddy::autostart::install_path(), tiddy::autostart::admin_install_path()] {
            if let Some(path) = path.filter(|_| !tiddy::autostart::is_pretend()) {
                tiddy::installer::stop(&path);
            }
        }
        match tiddy::autostart::install() {
            Ok((path, method)) => println!("Installed to {} ({method:?})", path.display()),
            Err(error) => {
                println!("Install failed: {error}");
                std::process::exit(1);
            }
        }
        return Ok(());
    }
    if has("--register-admin-task") || has("--register-user-task") {
        // The step of `--install` that needs administrator rights; Tiddy
        // runs itself with this flag after Windows has asked the owner.
        let admin = has("--register-admin-task");
        std::process::exit(i32::from(
            tiddy::autostart::register_installed(admin).is_err(),
        ));
    }
    if has("--admin-on") || has("--admin-off") {
        // Start Tiddy with administrator rights at sign-in, or stop.
        let on = has("--admin-on");
        let data_dir = tiddy::store::data_dir();
        let mut settings: tiddy::settings::Settings = tiddy::store::load(&data_dir, "settings.json");
        let before = std::mem::replace(&mut settings.run_as_admin, on);
        let _ = tiddy::store::save(&data_dir, "settings.json", &settings);
        match tiddy::autostart::install() {
            Ok(_) if on => println!("Tiddy will start as administrator. Close it and start it from its task, or sign in again."),
            Ok(_) => println!("Tiddy will start without administrator rights."),
            Err(error) => {
                settings.run_as_admin = before;
                let _ = tiddy::store::save(&data_dir, "settings.json", &settings);
                println!("Not changed: {error}");
            }
        }
        return Ok(());
    }
    if has("--steam-admin-on") || has("--steam-admin-off") {
        // Keep Steam running as administrator while Tiddy is, or stop.
        let data_dir = tiddy::store::data_dir();
        let mut settings: tiddy::settings::Settings = tiddy::store::load(&data_dir, "settings.json");
        settings.steam_as_admin = has("--steam-admin-on");
        let _ = tiddy::store::save(&data_dir, "settings.json", &settings);
        println!("steam_as_admin={} (takes effect when Tiddy next starts)", settings.steam_as_admin);
        return Ok(());
    }
    if has("--admin-status") {
        println!(
            "task_is_admin={} this_process_is_admin={}",
            tiddy::autostart::is_admin_task(),
            tiddy::trimmer::windows::is_elevated()
        );
        return Ok(());
    }
    if let Some(target) = std::env::args().skip_while(|arg| arg != "--open-through-desktop").nth(1) {
        // For checking by hand: has the desktop open something, the way
        // Tiddy opens apps when it runs as administrator.
        println!("{:?}", tiddy::launch::through_desktop(target.as_ref()));
        return Ok(());
    }
    if has("--as-user-check") {
        // For checking by hand: how Tiddy would open things without
        // administrator rights here, and what it makes of the shell's
        // tokens. Starts nothing.
        println!(
            "{}",
            tiddy::as_user::report(tiddy::launch::desktop_available())
        );
        return Ok(());
    }
    if let Some(target) = std::env::args().skip_while(|arg| arg != "--open-as-user").nth(1) {
        // For checking by hand: opens something the way Tiddy opens apps,
        // through the desktop or, without it, through a copy of Tiddy.
        println!("{:?}", tiddy::launch::open_as_user_anyway(target.as_ref()));
        return Ok(());
    }
    if has("--go-back") {
        // Puts the version before the last update back, for when the new one
        // does not get as far as its Settings.
        match tiddy::update::go_back(&tiddy::store::data_dir()) {
            Ok(()) => println!("The earlier Tiddy is back. Close Tiddy and start it again."),
            Err(error) => println!("{error}"),
        }
        return Ok(());
    }
    if let Some(out) = value_of("--make-setup") {
        // Packs this Tiddy and the helper beside it into one setup program.
        let packed = tiddy::installer::own_programs().and_then(|programs| match &programs[..] {
            [(_, program), (_, helper)] => {
                std::fs::write(&out, tiddy::installer::pack(program, helper))
                    .map_err(|error| error.to_string())
            }
            _ => Err(format!("{} is not beside this Tiddy.", tiddy::trimmer::helper::EXE)),
        });
        match packed {
            Ok(()) => println!("Made {out}"),
            Err(error) => {
                println!("Not made: {error}");
                std::process::exit(1);
            }
        }
        return Ok(());
    }
    if has(tiddy::installer::REMOVE_ELEVATED_FLAG) {
        // The step of `--remove` that needs administrator rights.
        std::process::exit(i32::from(tiddy::installer::remove_elevated().is_err()));
    }
    // The windows for setting Tiddy up, for other makers' programs that go
    // with it, and for removing it. Each is a process of its own.
    let page = if has(tiddy::installer::REMOVE_FLAG) {
        Some(tiddy::setup_window::Page::Remove)
    } else if has(tiddy::setup_window::EXTRAS_FLAG) {
        Some(tiddy::setup_window::Page::Extras)
    } else if !has("--install") && (has("--setup") || tiddy::installer::is_setup()) {
        Some(tiddy::setup_window::Page::Install)
    } else {
        None
    };
    if let Some(page) = page {
        return tiddy::setup_window::run(page, &args);
    }
    if has(tiddy::installer::START_FLAG)
        && !tiddy::trimmer::windows::is_elevated()
        && tiddy::autostart::wants_admin()
        && tiddy::autostart::is_admin_task()
        && tiddy::autostart::start_task()
    {
        // Tiddy's own shortcut, when it is meant to run as administrator.
        return Ok(());
    }
    if has("--uninstall") {
        tiddy::autostart::disable();
        println!("Tiddy will no longer start at sign-in.");
        return Ok(());
    }
    if has("--autostart-status") {
        println!("{:?}", tiddy::autostart::method());
        return Ok(());
    }
    if args
        .iter()
        .any(|a| a.starts_with("--trimmer-") || a == "--dump-trimmer" || (a.starts_with("--") && a.contains("-helper")))
    {
        trimmer_command(&args);
        return Ok(());
    }
    if has("--dump-pads") {
        // Print what each controller slot reports, without opening a window.
        for index in 0..4 {
            let reading = tiddy::pad::read(index);
            println!(
                "pad {index}: connected={} buttons={:#06x} stick=({}, {})",
                reading.connected, reading.buttons, reading.stick_x, reading.stick_y
            );
        }
        return Ok(());
    }
    if has("--dump-desktop") {
        // Print every desktop icon with its group, where it is and where a
        // tidy-up would put it. Changes nothing.
        let data_dir = tiddy::store::data_dir();
        let settings: tiddy::settings::Settings = tiddy::store::load(&data_dir, "settings.json");
        let content = tiddy::content::load(&data_dir, &settings);
        let folders: Vec<PathBuf> = settings.game_folders.iter().map(PathBuf::from).collect();
        let games = tiddy::desktop::group::GameIndex::new(
            content.all_games.iter().chain(&content.hidden_games),
            &folders,
        );
        let backend = tiddy::desktop::backend();
        println!("backend={backend:?}");
        if backend == tiddy::desktop::Backend::RustyFiles {
            match tiddy::desktop::rustyfiles::plan(&games) {
                Ok(planned) => {
                    println!("display={:?}", planned.display);
                    println!("{}", planned.summary());
                    let cells = planned.layout.cells(&planned.display.key, &planned.display.mode);
                    for icon in &planned.icons {
                        let to = cells.iter().find(|(key, _)| *key == icon.key).map(|(_, cell)| cell);
                        println!("{:?}\t{}\tat {:?}\tto {:?}\t{}", icon.group, icon.name, icon.cell, to, icon.key);
                    }
                }
                Err(error) => println!("{error}"),
            }
            return Ok(());
        }
        let Some(desktop) = tiddy::desktop::view::Desktop::open() else {
            println!("The desktop could not be reached.");
            return Ok(());
        };
        println!(
            "auto_arrange={} spacing={:?} work_area={:?}",
            desktop.auto_arrange(),
            desktop.spacing(),
            desktop.work_area()
        );
        match tiddy::desktop::plan(&desktop, &games) {
            Ok(planned) => {
                println!("grid={:?}", planned.grid);
                println!("{}", planned.summary());
                for (icon, group, to) in &planned.icons {
                    println!(
                        "{:?}\t{}\tat {:?}\tto {:?}\t{}",
                        group, icon.info.name, icon.position, to, icon.key
                    );
                }
            }
            Err(error) => println!("{error}"),
        }
        return Ok(());
    }
    if has("--dump-apps") {
        // Print what the Apps tab would show, without opening a window.
        let data_dir = tiddy::store::data_dir();
        let settings: tiddy::settings::Settings = tiddy::store::load(&data_dir, "settings.json");
        let content = tiddy::content::load(&data_dir, &settings);
        for app in &content.all_apps {
            println!("app: {} | {}", app.name, app.shortcut.display());
        }
        for app in &content.hidden_apps {
            println!("hidden: {} | {}", app.name, app.shortcut.display());
        }
        for game in content.all_games.iter().chain(&content.hidden_games) {
            if game.id.starts_with("steam-shortcut:") {
                let needs_admin = matches!(
                    &game.launch,
                    tiddy::model::LaunchSpec::SteamShortcut { exe, .. } if tiddy::steam::needs_admin(exe)
                );
                println!(
                    "game through Steam: {} | needs admin: {needs_admin} | {:?}",
                    game.name,
                    tiddy::launch::command_for(&game.launch)
                );
            }
            if game.id.starts_with("app:") {
                println!("game from apps: {}", game.name);
            }
        }
        println!("{} apps, {} hidden", content.all_apps.len(), content.hidden_apps.len());
        return Ok(());
    }
    if has("--dump-setup") {
        // Print what a first run would find on this PC, changing nothing.
        let data_dir = tiddy::store::data_dir();
        println!("first run: {}", tiddy::setup::is_first_run(&data_dir));
        println!("game folders: {:?}", tiddy::setup::detected_game_folders());
        println!("steam: {:?}", tiddy::steam::steam_root());
        println!("user copy: {:?}", tiddy::autostart::install_path());
        println!("admin copy: {:?}", tiddy::autostart::admin_install_path());
        return Ok(());
    }
    if has("--stats") {
        // Print Afterburner's readings as the pill would show them.
        match tiddy::afterburner::read() {
            Some(stats) => println!("{stats:?}\nin game: {}\nline: {}", stats.in_game(), stats.line()),
            None => println!("Afterburner's readings are not there (is it running?)"),
        }
        return Ok(());
    }
    if has("--art-pick") {
        // Record the owner's answer for one game: `--art-pick <game id>
        // <Steam shop id>`, or `none` in place of the shop id.
        let mut words = words_after(&args, "--art-pick");
        let answer = words.pop().unwrap_or_default();
        let id = words.join(" ");
        let appid = answer.parse::<u32>().ok();
        if id.is_empty() || (appid.is_none() && answer != "none") {
            println!("Usage: --art-pick <game id> <Steam shop id | none>");
            return Ok(());
        }
        match tiddy::artwork::choose(&tiddy::store::data_dir(), &id, appid) {
            Ok(()) => println!("Recorded for {id}."),
            Err(error) => println!("Not recorded: {error}"),
        }
        return Ok(());
    }
    if has("--art") {
        // Look up covers for the games without one, then print the result.
        let data_dir = tiddy::store::data_dir();
        let settings: tiddy::settings::Settings = tiddy::store::load(&data_dir, "settings.json");
        let content = tiddy::content::load(&data_dir, &settings);
        let games: Vec<_> = content.all_games.iter().chain(&content.hidden_games).cloned().collect();
        tiddy::artwork::fetch_missing(&data_dir, &games);
        let record = tiddy::artwork::record(&data_dir);
        let content = tiddy::content::load(&data_dir, &settings);
        for game in content.all_games.iter().chain(&content.hidden_games) {
            let state = if record.covers.contains_key(&game.id) {
                let from = record.chosen.get(&game.id).and_then(|appid| {
                    record.candidates.get(&game.id)?.iter().find(|c| c.appid == *appid)
                });
                match from {
                    Some(candidate) => format!("cover from: {}", candidate.name),
                    None => "cover found by title".to_owned(),
                }
            } else if game.cover.is_some() {
                "has its own cover".to_owned()
            } else if record.none.contains(&game.id) {
                "nothing found".to_owned()
            } else {
                "not looked up (no network?)".to_owned()
            };
            println!("{} | {} | {state}", game.name, game.id);
        }
        return Ok(());
    }
    if has("--dump-home") {
        // Print what the Home tab would show, without opening a window.
        let data_dir = tiddy::store::data_dir();
        let settings: tiddy::settings::Settings = tiddy::store::load(&data_dir, "settings.json");
        let content = tiddy::content::load(&data_dir, &settings);
        for game in content.games {
            println!("game: {}", game.name);
        }
        for app in content.apps {
            println!(
                "app: {} (pinned={} opened={})",
                app.name, app.pinned, app.launches
            );
        }
        return Ok(());
    }

    // Started by the Tiddy this one replaces: that one ends first.
    let updated = value_of(tiddy::update::AFTER_FLAG).and_then(|process| process.parse().ok());
    if let Some(process) = updated {
        tiddy::update::wait_for(process);
    }
    tiddy::graphics_reset::begin(&args);
    if let Some(folder) = value_of("--control").map(PathBuf::from) {
        // A test copy never works on the owner's own settings and records.
        let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
        let owner = tiddy::apps::known_folder(&windows::Win32::UI::Shell::FOLDERID_LocalAppData);
        if tiddy::start::is_owners(local.as_deref(), owner.as_deref()) {
            // SAFETY: no other thread has been started yet.
            unsafe { std::env::set_var("LOCALAPPDATA", folder.join("data")) };
        }
    }
    // Holding Shift while Tiddy starts at sign-in skips it.
    // SAFETY: GetAsyncKeyState takes a key code and has no preconditions.
    let shift = unsafe { GetAsyncKeyState(i32::from(VK_SHIFT.0)) } < 0;
    let restarting = !has("--control") && tiddy::autostart::take_restart(&tiddy::store::data_dir());
    if tiddy::start::is_skipped(&args, shift, restarting) {
        return Ok(());
    }
    // The first run on a PC opens the setup window, unless Tiddy was already
    // put in place by the install script. Then the settings are written, with
    // the game folders found on its drives, and it starts at sign-in.
    let mut welcome = has("--welcome");
    if !has("--control") {
        let data_dir = tiddy::store::data_dir();
        if tiddy::setup::is_first_run(&data_dir) {
            let running = std::env::current_exe().unwrap_or_default();
            let in_place = [tiddy::autostart::install_path(), tiddy::autostart::admin_install_path()]
                .into_iter()
                .flatten()
                .any(|path| tiddy::autostart::same_file(&path, &running));
            if !in_place && !welcome {
                // Downloaded on its own: the owner chooses where it goes.
                return tiddy::setup_window::run(tiddy::setup_window::Page::Install, &args);
            }
            tiddy::setup::write_settings(&data_dir);
            welcome = true;
            let running = std::env::current_exe().ok();
            if let (Ok((installed, _)), Some(running)) = (tiddy::autostart::install(), running)
                && !tiddy::autostart::same_file(&running, &installed)
                && std::process::Command::new(&installed).arg("--welcome").spawn().is_ok()
            {
                return Ok(());
            }
        }
    }
    // Only one Tiddy runs at a time. The mutex handle is deliberately kept
    // open for the life of the process.
    // SAFETY: the name is a static null-terminated string.
    // A copy driven by the control test hook has a name of its own, so a
    // build can be tested while the installed Tiddy keeps running.
    let name = if has("--control") {
        w!("Local\\TiddyLauncherControlInstance")
    } else {
        w!("Local\\TiddyLauncherSingleInstance")
    };
    let already_running = unsafe {
        // One made by a Tiddy with administrator rights is there too, but
        // out of reach of one without them.
        let _mutex = CreateMutexW(None, false, name);
        matches!(GetLastError(), ERROR_ALREADY_EXISTS | ERROR_ACCESS_DENIED)
    };
    if already_running {
        return Ok(());
    }

    if !has("--control") {
        tiddy::installer::refresh_record();
    }

    // Before the window exists, so the Afterburner display never hooks it.
    let _ = tiddy::rtss::exclude_this_program();

    if !has("--control") {
        let settings: tiddy::settings::Settings =
            tiddy::store::load(&tiddy::store::data_dir(), "settings.json");
        if settings.steam_as_admin {
            tiddy::launch::keep_steam_admin();
        }
    }

    let (display, _scale) = tiddy::win::primary_display();
    let launch = PillLaunch {
        control: value_of("--control").map(PathBuf::from),
        control_quiet: has("--control-quiet"),
        control_ghosts: has("--control-ghosts"),
        control_second: has("--control-second"),
        display,
        welcome,
        updated: updated.is_some(),
        update_from: value_of("--update-from").map(PathBuf::from),
    };
    // The window is first made at the size the saved look wants, so a
    // floating capsule has its room from the start.
    let saved: tiddy::settings::Settings =
        tiddy::store::load(&tiddy::store::data_dir(), "settings.json");
    let mut options = eframe::NativeOptions {
        viewport: tiddy::pill::viewport(display, saved.look.theme().form),
        renderer: eframe::Renderer::Wgpu,
        // Tiddy is built without egui's clipboard, which would swallow
        // Ctrl+V and Shift+Insert and paste nothing. With its shortcuts off
        // the keys reach Tiddy, which reads the clipboard itself.
        clipboard_shortcuts: false,
        ..Default::default()
    };
    // DirectX 12 presenting through DirectComposition is the one way found
    // to give the window real per-pixel transparency on this PC; OpenGL and
    // a swap chain made for the window itself both came out opaque.
    {
        use eframe::egui_wgpu::{WgpuSetup, WgpuSetupCreateNew};
        use eframe::wgpu;
        let mut create = WgpuSetupCreateNew::without_display_handle();
        create.instance_descriptor.backends = wgpu::Backends::DX12;
        create.instance_descriptor.backend_options.dx12.presentation_system =
            wgpu::Dx12SwapchainKind::DxgiFromVisual;
        // Small memory blocks and a descriptor heap sized for what Tiddy
        // draws, so the resting sliver holds little video memory.
        create.device_descriptor = std::sync::Arc::new(|_| tiddy::gpu::device_descriptor());
        options.wgpu_options.wgpu_setup = WgpuSetup::CreateNew(create);
    }
    let ended = eframe::run_native(
        "Tiddy",
        options,
        Box::new(move |cc| Ok(Box::new(PillApp::new(cc, launch)))),
    );
    if ended.is_err() {
        tiddy::graphics_reset::after_failed_start();
    }
    ended
}

/// The words that follow `flag` on the command line, up to the next flag.
fn words_after(args: &[String], flag: &str) -> Vec<String> {
    args.iter()
        .skip_while(|a| *a != flag)
        .skip(1)
        .take_while(|a| !a.starts_with("--"))
        .cloned()
        .collect()
}

/// The trimmer's command-line flags. None of them opens a window.
///
/// `--dump-trimmer` and `--trimmer-dry-run [recommended|all|<id>...]` change
/// nothing. `--trimmer-apply <id>...`, `--trimmer-revert <id>...`,
/// `--trimmer-revert-tier safe|deep` and `--trimmer-revert-all` change the PC
/// and write the journal. `--trimmer-take-baseline` makes the present
/// background count the baseline, changing only `settings.json`.
/// `--trimmer-journal` prints the journal. `--install-helper` and
/// `--uninstall-helper` set up and remove the admin helper, asking for
/// admin rights once. `--out <file>` also writes what was printed to a file.
fn trimmer_command(args: &[String]) {
    use tiddy::trimmer::helper::{self, Request};
    use tiddy::trimmer::run;

    let has = |flag: &str| args.iter().any(|a| a == flag);
    // The elevated halves of setting the helper up and removing it. They
    // report through their exit code, which the unelevated half waits for.
    if has("--install-helper-elevated") {
        std::process::exit(i32::from(helper::install_elevated().is_err()));
    }
    if has("--uninstall-helper-elevated") {
        std::process::exit(i32::from(helper::uninstall_elevated().is_err()));
    }

    let data_dir = tiddy::store::data_dir();
    let settings: tiddy::settings::Settings = tiddy::store::load(&data_dir, "settings.json");
    let changes_something = [
        "--trimmer-apply",
        "--trimmer-revert",
        "--trimmer-revert-all",
        "--trimmer-revert-tier",
        "--install-helper",
        "--uninstall-helper",
    ]
    .iter()
    .any(|flag| has(flag));

    let mut lines = Vec::new();
    if changes_something && run::full_screen_in_front() {
        lines.push("A full-screen program is in front. Nothing was changed.".to_owned());
    } else if has("--dump-trimmer") {
        lines = run::dump(&data_dir, &settings.owner_apps, &settings.baseline);
    } else if has("--trimmer-take-baseline") {
        // Changes only settings.json, never the PC.
        match run::take_baseline(&settings.owner_apps) {
            Some(baseline) => {
                let mut settings = settings;
                settings.baseline = baseline;
                match tiddy::store::save(&data_dir, "settings.json", &settings) {
                    Ok(()) => lines.push(format!(
                        "baseline: {} background processes, {}",
                        settings.baseline.figure(),
                        settings.baseline.source()
                    )),
                    Err(error) => lines.push(format!("The settings could not be saved: {error}")),
                }
            }
            None => {
                lines.push("The processes could not be counted. Nothing was changed.".to_owned())
            }
        }
    } else if has("--trimmer-dry-run") {
        lines = run::dry_run(&data_dir, &words_after(args, "--trimmer-dry-run"));
    } else if has("--trimmer-journal") {
        lines = run::journal_lines(&data_dir);
    } else if has("--install-helper") {
        lines.push(match helper::install() {
            Ok(path) => format!("The admin helper is set up at {}.", path.display()),
            Err(error) => error,
        });
    } else if has("--uninstall-helper") {
        lines.push(match helper::uninstall() {
            Ok(()) => "The admin helper was removed.".to_owned(),
            Err(error) => error,
        });
    } else {
        let requests: Vec<Request> = if has("--trimmer-revert-all") {
            vec![Request::RestoreAll]
        } else if has("--trimmer-revert-tier") {
            // Undo one tier: `safe` or `deep`.
            match words_after(args, "--trimmer-revert-tier")
                .first()
                .map(String::as_str)
            {
                Some("safe") => run::tier_reverts(&data_dir, tiddy::trimmer::catalog::Tier::Safe),
                Some("deep") => run::tier_reverts(&data_dir, tiddy::trimmer::catalog::Tier::Deep),
                _ => Vec::new(),
            }
        } else if has("--trimmer-apply") {
            words_after(args, "--trimmer-apply")
                .into_iter()
                .map(Request::Apply)
                .collect()
        } else {
            words_after(args, "--trimmer-revert")
                .into_iter()
                .map(Request::Revert)
                .collect()
        };
        if requests.is_empty() {
            lines.push(
                "Nothing to do: name a catalog id or a tier, or Tiddy has nothing to put back."
                    .to_owned(),
            );
        } else {
            let done = run::carry_out(&data_dir, &requests);
            lines.extend(done.lines.iter().map(|line| format!("done    {line}")));
            lines.extend(done.failures.iter().map(|line| format!("FAILED  {line}")));
            if done.lines.is_empty() && done.failures.is_empty() {
                // Unreachable with requests, kept for an empty outcome.
                lines.push("Tiddy had nothing to put back.".to_owned());
            }
        }
    }

    let text = lines.join("\n");
    println!("{text}");
    if let Some(file) = words_after(args, "--out").first() {
        let _ = std::fs::write(file, text + "\n");
    }
}
