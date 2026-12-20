//! User settings and their defaults.

use serde::{Deserialize, Serialize};

/// Everything the owner can change. Stored as `settings.json` in the data folder.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Name used in the greeting.
    pub name: String,
    /// The file manager opened by the "Files" entry.
    pub rustyfiles_path: String,
    /// Global hotkey that brings the launcher to the front.
    pub home_hotkey: String,
    /// Global hotkey that closes the launcher, even if the interface has hung.
    pub exit_hotkey: String,
    /// How long View + Menu must be held on a controller to return home.
    pub chord_hold_ms: u64,
    /// Folders that hold games not found through Steam, used to recognise
    /// game shortcuts on the desktop.
    pub game_folders: Vec<String>,
    /// Re-tidy the desktop when an icon is added or removed.
    pub keep_tidy: bool,
    /// Hide the Windows taskbar while Tiddy is running.
    pub hide_taskbar: bool,
    /// The old baseline: the total number of processes on 2026-12-13, taken
    /// with apps open. It is kept so that an existing `settings.json` still
    /// loads, and is no longer compared with anything.
    pub baseline_processes: usize,
    /// Whether the taskbar was set to auto-hide before Tiddy hid it.
    pub taskbar_auto_hide_before: bool,
    /// Start Tiddy with administrator rights at sign-in, so that games
    /// which need them can be started without a prompt.
    pub run_as_admin: bool,
    /// How much the interface moves. Instant unless the owner chooses more.
    pub animation: crate::ui::theme::Animation,
    /// Which look is in use.
    pub look: crate::ui::theme::Look,
    /// How much of the blurred screen shows through a glass look's body.
    pub glass: crate::ui::theme::GlassStrength,
    /// How long the pointer rests on the pill before the panel opens, in
    /// milliseconds. `None` opens on a click only.
    pub hover_open_ms: Option<u32>,
    /// Show the temperatures and frame rate on the pill during a game.
    pub show_readings: bool,
    /// Which of the readings are shown.
    pub readings: crate::afterburner::Shown,
    /// List the Library with the games played last first, then the rest by
    /// name. Off lists every game by name.
    pub library_recent_first: bool,
    /// Draw the Library's covers smaller, eight across in place of six.
    pub small_covers: bool,
    /// Hide the pill whenever a full-screen program is in front, borderless
    /// ones included. The hotkey and the controller still bring it up.
    pub hide_over_games: bool,
    /// Keep Steam running with administrator rights while Tiddy has them,
    /// so Steam can pass a controller to games that need those rights. Off
    /// unless the owner turns it on: everything Steam starts then has
    /// those rights too.
    pub steam_as_admin: bool,
    /// Show Tiddy's icon in the notification area, which opens the panel
    /// on a click and has a menu on a right click.
    pub tray_icon: bool,
    /// The owner's apps, by file name. These and every process started
    /// from them are left out of the background count.
    pub owner_apps: Vec<String>,
    /// The background count the Optimize tab compares with.
    pub baseline: Baseline,
    /// Tiddy Peek: saved web references shown over a game. Off unless the
    /// owner turns it on; while off, none of its shortcuts are registered
    /// and none of its windows or threads exist.
    pub peek: bool,
    /// Shortcut that shows or hides Quick Peek. Empty is off.
    pub peek_quick_hotkey: String,
    /// Shortcut that pins the reference over the game or takes the pin
    /// away. Empty is off.
    pub peek_pin_hotkey: String,
    /// Shortcut that moves the reference in front to interact with it, and
    /// back again. Empty is off.
    pub peek_interact_hotkey: String,
}

/// The number of background processes the Optimize tab compares the
/// present count with, and how it was come by.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Baseline {
    /// Background processes: everything except the owner's open apps and
    /// what they started.
    pub background: usize,
    /// The day it was taken, as `YYYY-MM-DD`.
    pub taken: String,
    /// Whether the figure is an estimate rather than a measurement.
    pub estimated: bool,
}

impl Default for Baseline {
    /// There is no measurement of the background count from before any
    /// trimming. 138 is the 134 measured on 2026-12-14 plus the four
    /// processes confirmed gone after trimming (two LG HUB tray processes,
    /// the LG HUB updater and the Apple Mobile Device service), so it is an
    /// estimate and says so.
    fn default() -> Self {
        Self {
            background: 138,
            taken: "2026-12-14".to_owned(),
            estimated: true,
        }
    }
}

impl Baseline {
    /// The figure with "about" in front while it is an estimate.
    pub fn figure(&self) -> String {
        if self.estimated {
            format!("about {}", self.background)
        } else {
            self.background.to_string()
        }
    }

    /// How the figure was come by and when.
    pub fn source(&self) -> String {
        if self.estimated {
            format!("an estimate made on {}", self.taken)
        } else {
            format!("measured on {}", self.taken)
        }
    }

    /// The figure and how it was come by, for a sentence.
    pub fn describe(&self) -> String {
        format!("{}, {}", self.figure(), self.source())
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            // The Windows account's name, and RustyFiles where its
            // installer puts it for that account.
            name: std::env::var("USERNAME").unwrap_or_default(),
            rustyfiles_path: std::env::var("LOCALAPPDATA")
                .map(|local| format!(r"{local}\rustyfiles\rustyfiles.exe"))
                .unwrap_or_default(),
            home_hotkey: "Ctrl+Alt+Home".to_owned(),
            exit_hotkey: "Ctrl+Alt+Shift+End".to_owned(),
            chord_hold_ms: 1000,
            // Where the Xbox app installs games. Other folders are the
            // owner's to add.
            game_folders: vec![r"C:\XboxGames".to_owned()],
            keep_tidy: false,
            hide_taskbar: false,
            taskbar_auto_hide_before: false,
            run_as_admin: false,
            steam_as_admin: false,
            animation: crate::ui::theme::Animation::Instant,
            look: crate::ui::theme::Look::Dark,
            glass: crate::ui::theme::GlassStrength::Frosted,
            hover_open_ms: Some(400),
            show_readings: true,
            readings: crate::afterburner::Shown::default(),
            library_recent_first: false,
            small_covers: false,
            hide_over_games: false,
            tray_icon: true,
            baseline_processes: 221,
            owner_apps: [
                "claude.exe",
                "steam.exe",
                "steamwebhelper.exe",
                "brave.exe",
                "chrome.exe",
                "msedge.exe",
                "firefox.exe",
                "WindowsTerminal.exe",
                "OpenConsole.exe",
                "cmd.exe",
                "powershell.exe",
                "pwsh.exe",
                "conhost.exe",
                "tiddy.exe",
                "tiddy-helper.exe",
                "rustyfiles.exe",
                "node.exe",
                "python.exe",
                "Code.exe",
                "cargo.exe",
                "rustc.exe",
                "link.exe",
                "Discord.exe",
                "RobloxPlayerBeta.exe",
            ]
            .map(str::to_owned)
            .to_vec(),
            baseline: Baseline::default(),
            peek: false,
            peek_quick_hotkey: "Alt+Q".to_owned(),
            peek_pin_hotkey: "Alt+Shift+Q".to_owned(),
            peek_interact_hotkey: "Alt+W".to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_older_settings_file_gets_the_estimated_baseline() {
        let old: Settings =
            serde_json::from_str(r#"{ "name": "x", "baseline_processes": 221 }"#).unwrap();
        assert_eq!(old.baseline, Baseline::default());
        assert!(old.baseline.estimated);
        assert!(old.owner_apps.iter().any(|app| app == "claude.exe"));
        assert_eq!(old.glass, crate::ui::theme::GlassStrength::Frosted);
        // A file from before the tray icon shows it.
        assert!(old.tray_icon);
        assert_eq!(
            old.baseline.describe(),
            "about 138, an estimate made on 2026-12-14"
        );
        let measured = Baseline {
            background: 130,
            taken: "2026-12-15".to_owned(),
            estimated: false,
        };
        assert_eq!(measured.describe(), "130, measured on 2026-12-15");
    }

    #[test]
    fn peek_is_off_by_default_and_an_older_file_loads_with_it_off() {
        assert!(!Settings::default().peek);
        let old: Settings =
            serde_json::from_str(r#"{ "name": "x", "tray_icon": false, "look": "amoled" }"#)
                .unwrap();
        assert!(!old.peek);
        assert_eq!(old.peek_quick_hotkey, "Alt+Q");
        assert_eq!(old.peek_pin_hotkey, "Alt+Shift+Q");
        assert_eq!(old.peek_interact_hotkey, "Alt+W");
        assert!(!old.tray_icon);
        let on = Settings {
            peek: true,
            peek_pin_hotkey: String::new(),
            ..Settings::default()
        };
        let loaded: Settings = serde_json::from_str(&serde_json::to_string(&on).unwrap()).unwrap();
        assert!(loaded.peek);
        assert_eq!(loaded.peek_pin_hotkey, "");
    }

    #[test]
    fn the_tray_icon_is_on_by_default_and_its_choice_is_kept() {
        assert!(Settings::default().tray_icon);
        let off = Settings {
            tray_icon: false,
            ..Settings::default()
        };
        let saved = serde_json::to_string(&off).unwrap();
        let loaded: Settings = serde_json::from_str(&saved).unwrap();
        assert!(!loaded.tray_icon);
    }
}
