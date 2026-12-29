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
    /// Show what is playing, with its buttons, on the pill and the panel.
    /// While off, Windows is not asked about it at all.
    pub show_music: bool,
    /// List the Library with the games played last first, then the rest by
    /// name. Off lists every game by name.
    pub library_recent_first: bool,
    /// Write every event of [`crate::diagnostics`] to its file as it happens,
    /// for finding a bug that shows itself rarely. Off, they are written only
    /// when something went wrong.
    pub diagnostic_log: bool,
    /// Draw the Library's covers smaller, eight across in place of six.
    pub small_covers: bool,
    /// Ask GitHub about once a day whether there is a newer Tiddy. Nothing
    /// is installed without the owner asking for it.
    pub check_updates: bool,
    /// The Tasks tab: the programs that run, and closing them. While off,
    /// it is not on the rail and its shortcuts are not taken.
    pub tasks: bool,
    /// Global hotkey that opens the Tasks tab. Empty for none.
    pub tasks_hotkey: String,
    /// Global hotkey that offers to close the program in front, for when it
    /// hangs. Empty for none.
    pub recovery_hotkey: String,
    /// How often the Tasks tab looks while it is on screen.
    pub tasks_refresh_ms: u64,
    /// After how many seconds without an answer the pill says that a game
    /// hangs. 0 for never; then nothing looks for it either.
    pub hang_notice_seconds: u64,
    /// Once a game is over, the pill offers to open the apps again that
    /// Tiddy closed. Nothing is opened without a press.
    pub offer_reopen: bool,
    /// The open apps on Home, below the pinned ones. Only with Tasks on.
    #[serde(deserialize_with = "lenient_open_apps")]
    pub open_apps: OpenApps,
    /// The apps the owner keeps out of that row.
    pub open_left_out: Vec<crate::tasks::prepare::Entry>,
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
    /// Shortcut that opens Tiddy on the Peek tab, taking the keyboard, or
    /// closes it there. Empty is off. It keeps the name it had when it
    /// showed Quick Peek, so a file saved then keeps the owner's choice.
    pub peek_quick_hotkey: String,
    /// Shortcut that pins the reference over the game or takes the pin
    /// away. Empty is off.
    pub peek_pin_hotkey: String,
    /// Shortcut that has others hear nothing, and hear again. It is
    /// registered only while Tiddy sends sound to the virtual microphone.
    /// Empty is off.
    pub mute_sent_hotkey: String,
    /// How large the panel grows on the Peek tab.
    #[serde(deserialize_with = "lenient_peek_size")]
    pub peek_size: PeekSize,
}

/// How large the panel grows on the Peek tab, where it holds a web page.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PeekSize {
    Small,
    #[default]
    Medium,
    Large,
}

impl PeekSize {
    pub const ALL: [PeekSize; 3] = [PeekSize::Small, PeekSize::Medium, PeekSize::Large];

    pub fn title(self) -> &'static str {
        match self {
            PeekSize::Small => "Small",
            PeekSize::Medium => "Medium",
            PeekSize::Large => "Large",
        }
    }

    /// Its place among the three, smallest first.
    pub fn index(self) -> usize {
        Self::ALL.iter().position(|size| *size == self).unwrap_or(1)
    }
}

/// Reads the Peek size, taking anything it does not recognise as the
/// default rather than refusing the whole settings file.
fn lenient_peek_size<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<PeekSize, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

/// Whether Home shows the open apps.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenApps {
    Off,
    #[default]
    On,
    /// On, with a close button on the one under the pointer.
    WithClose,
}

impl OpenApps {
    pub fn title(self) -> &'static str {
        match self {
            OpenApps::Off => "Off",
            OpenApps::On => "On",
            OpenApps::WithClose => "With close button",
        }
    }

    pub fn next(self) -> Self {
        match self {
            OpenApps::Off => OpenApps::On,
            OpenApps::On => OpenApps::WithClose,
            OpenApps::WithClose => OpenApps::Off,
        }
    }
}

/// A word this version does not know leaves the rest of the file readable.
fn lenient_open_apps<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<OpenApps, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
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
            show_music: true,
            library_recent_first: false,
            diagnostic_log: false,
            small_covers: false,
            check_updates: true,
            tasks: true,
            tasks_hotkey: "Ctrl+Shift+F10".to_owned(),
            recovery_hotkey: "Ctrl+Shift+F12".to_owned(),
            tasks_refresh_ms: 1000,
            hang_notice_seconds: 30,
            offer_reopen: true,
            open_apps: OpenApps::On,
            open_left_out: Vec::new(),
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
            mute_sent_hotkey: "Ctrl+Alt+M".to_owned(),
            peek_size: PeekSize::Medium,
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
        assert_eq!(old.peek_size, PeekSize::Medium);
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
    fn an_unknown_choice_for_the_open_apps_does_not_lose_the_rest() {
        let odd: Settings =
            serde_json::from_str(r#"{ "name": "x", "open_apps": "sideways" }"#).unwrap();
        assert_eq!((odd.name.as_str(), odd.open_apps), ("x", OpenApps::On));
        let mut kept = Settings { open_apps: OpenApps::WithClose, ..Settings::default() };
        kept.open_left_out.push(crate::tasks::prepare::Entry {
            program: r"c:\apps\chat.exe".to_owned(),
            name: "Chat".to_owned(),
        });
        let back: Settings = serde_json::from_str(&serde_json::to_string(&kept).unwrap()).unwrap();
        assert_eq!((back.open_apps, back.open_left_out), (kept.open_apps, kept.open_left_out));
    }

    #[test]
    fn a_slice_one_peek_file_loads_and_keeps_its_choices() {
        // Written by the first Peek build: the Interact shortcut is gone,
        // the Quick Peek shortcut now opens the Peek tab.
        let old: Settings = serde_json::from_str(
            r#"{ "peek": true, "peek_quick_hotkey": "Ctrl+Shift+F1",
                 "peek_pin_hotkey": "", "peek_interact_hotkey": "Alt+W" }"#,
        )
        .unwrap();
        assert!(old.peek);
        assert_eq!(old.peek_quick_hotkey, "Ctrl+Shift+F1");
        assert_eq!(old.peek_pin_hotkey, "");
        assert_eq!(old.peek_size, PeekSize::Medium);
        assert!(!serde_json::to_string(&old).unwrap().contains("interact"));
        // The size round-trips; a value from elsewhere falls back to the
        // default without losing the rest of the file.
        let large = Settings {
            peek_size: PeekSize::Large,
            ..Settings::default()
        };
        let loaded: Settings =
            serde_json::from_str(&serde_json::to_string(&large).unwrap()).unwrap();
        assert_eq!(loaded.peek_size, PeekSize::Large);
        let odd: Settings =
            serde_json::from_str(r#"{ "peek_size": "huge", "tray_icon": false }"#).unwrap();
        assert_eq!(odd.peek_size, PeekSize::Medium);
        assert!(!odd.tray_icon);
        assert_eq!(PeekSize::Small.index(), 0);
        assert_eq!(PeekSize::Large.index(), 2);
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
