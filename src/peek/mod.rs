//! Tiddy Peek: web references the owner keeps for each game, shown inside
//! Tiddy's panel on its Peek tab by a browser of Tiddy's own, and
//! optionally pinned over the game as a view-only picture.
//!
//! Nothing of Peek exists while it is off in Settings: no shortcut is
//! registered, no window, thread or browser is made.

pub mod ads;
pub mod browser;
pub mod dock;
pub mod games;
pub mod host;
pub mod keys;
pub mod overlay;
pub mod service;
pub mod store;
pub mod web;
pub mod window;

/// Called on every way out of Tiddy: Peek's browser ends too.
pub fn on_exit() {
    service::close_browser();
}

/// Closes the Brave window that Tiddy 0.3 opened for Peek and left waiting
/// out of sight, if Tiddy was ended before it could close it, and removes
/// the two files it kept about that window. Costs one failed file read once
/// they are gone.
pub fn close_old_window(data_dir: &std::path::Path) {
    #[derive(serde::Deserialize)]
    struct Session {
        window: isize,
        process: u32,
    }
    let path = data_dir.join("peek-window.json");
    let Ok(text) = std::fs::read_to_string(&path) else {
        return;
    };
    if let Ok(old) = serde_json::from_str::<Session>(&text)
        && window::exists(old.window)
        && window::process_id(old.window) == old.process
        && window::class_name(old.window) == "Chrome_WidgetWin_1"
        && window::file_name(&window::program_of(old.process)) == "brave.exe"
    {
        browser::close(old.window);
    }
    let _ = std::fs::remove_file(path);
    let _ = std::fs::remove_file(data_dir.join("peek-journal.json"));
}
