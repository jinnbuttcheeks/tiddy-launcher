//! Tiddy Peek: web references the owner keeps for each game, viewed over
//! the game without taking the keyboard, and brought in front to interact
//! with on request.
//!
//! Nothing of Peek exists while it is off in Settings: no shortcut is
//! registered, no window or thread is made.

pub mod brave;
pub mod games;
pub mod journal;
pub mod keys;
pub mod overlay;
pub mod service;
pub mod store;
pub mod window;

/// Puts back every window Peek has changed, as the journal on disk records
/// them. Called when Tiddy closes, by every way it closes, and when it
/// starts, for anything a crash left behind. Costs one failed file open
/// when there is nothing to do.
pub fn put_everything_back() {
    let _ = journal::replay_file(&crate::store::data_dir());
}

/// Called on every way out of Tiddy.
pub fn on_exit() {
    put_everything_back();
}
