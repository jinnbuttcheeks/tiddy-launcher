//! Other makers' programs that some of Tiddy's features work with: finding
//! out which are on this PC, and installing the ones the owner ticks.
//!
//! None of them is part of Tiddy. Those that winget, the installer that
//! comes with Windows, knows are fetched by it from their own makers; for
//! the others there is only a link. Nothing is installed unless asked for.

use std::os::windows::process::CommandExt;
use std::path::PathBuf;

use winreg::RegKey;
use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

/// Keeps a console window from flashing up when a command-line tool is run.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// How an extra gets onto the PC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// winget installs the packages with these ids, one after another.
    Winget(&'static [&'static str]),
    /// Its maker's page.
    Page(&'static str),
}

/// A program that goes with Tiddy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Extra {
    pub id: &'static str,
    pub name: &'static str,
    /// What it adds to Tiddy.
    pub adds: &'static str,
    pub way: Way,
    /// How its parts are called in Windows' list of apps: how the names
    /// begin, in lower case. All of them have to be there.
    listed: &'static [&'static str],
}

pub const ALL: [Extra; 6] = [
    Extra {
        id: "steam",
        name: "Steam",
        adds: "Your Steam games in the Library, and sound for Others hear",
        way: Way::Winget(&["Valve.Steam"]),
        listed: &["steam"],
    },
    Extra {
        id: "afterburner",
        name: "MSI Afterburner and RivaTuner",
        adds: "Temperatures and frame rate on the pill",
        way: Way::Winget(&["Guru3D.Afterburner", "Guru3D.RTSS"]),
        listed: &["msi afterburner", "rivatuner statistics server"],
    },
    Extra {
        id: "spotifast",
        name: "Spotifast",
        adds: "Spotify inside the Music tab",
        way: Way::Winget(&["crmne.Spotifast"]),
        listed: &["spotifast"],
    },
    Extra {
        id: "webview2",
        name: "Microsoft WebView2",
        adds: "Web pages in the Peek tab. Windows 11 comes with it",
        way: Way::Winget(&["Microsoft.EdgeWebView2Runtime"]),
        listed: &["microsoft edge webview2 runtime"],
    },
    Extra {
        id: "rustyfiles",
        name: "RustyFiles",
        adds: "A different desktop, which Tiddy can tidy too",
        way: Way::Page("https://github.com/gelenmedya/rustyfiles"),
        listed: &["rustyfiles"],
    },
    Extra {
        id: "vb-cable",
        name: "VB-CABLE",
        adds: "A virtual microphone for Others hear. It is a driver",
        way: Way::Page("https://vb-audio.com/Cable/"),
        listed: &["vb-"],
    },
];

/// The names in Windows' lists of apps, in lower case: every account's, for
/// both kinds of program, and this account's.
pub fn listed_apps() -> Vec<String> {
    const APPS: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";
    const APPS_32: &str = r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall";
    if crate::autostart::is_pretend() {
        // A list of its own for tests, which find there what they put there.
        return names_in(HKEY_CURRENT_USER, r"Software\Tiddy Test\Apps");
    }
    let mut names = names_in(HKEY_LOCAL_MACHINE, APPS);
    names.extend(names_in(HKEY_LOCAL_MACHINE, APPS_32));
    names.extend(names_in(HKEY_CURRENT_USER, APPS));
    names
}

fn names_in(root: winreg::HKEY, path: &str) -> Vec<String> {
    let Ok(list) = RegKey::predef(root).open_subkey(path) else {
        return Vec::new();
    };
    list.enum_keys()
        .flatten()
        .filter_map(|app| list.open_subkey(app).ok())
        .filter_map(|app| app.get_value::<String, _>("DisplayName").ok())
        .map(|name| name.trim().to_lowercase())
        .collect()
}

/// Whether one of `apps` is called `wanted`, or that and a version. A game
/// or a tool whose name merely begins with the same word is not it.
fn is_listed(apps: &[String], wanted: &str) -> bool {
    apps.iter().any(|app| {
        app.strip_prefix(wanted).is_some_and(|rest| {
            wanted.ends_with('-')
                || rest.is_empty()
                || rest
                    .trim_start()
                    .trim_start_matches('v')
                    .starts_with(|first: char| first.is_ascii_digit())
        })
    })
}

impl Extra {
    /// Whether it is on this PC, given the names in Windows' lists of apps.
    pub fn is_in(&self, apps: &[String]) -> bool {
        self.listed.iter().all(|wanted| is_listed(apps, wanted))
    }

    fn package_is_in(&self, at: usize, apps: &[String]) -> bool {
        self.listed
            .get(at)
            .is_some_and(|wanted| is_listed(apps, wanted))
    }
}

/// Which of [`ALL`] are on this PC.
pub fn installed() -> [bool; ALL.len()] {
    let apps = listed_apps();
    ALL.map(|extra| {
        extra.is_in(&apps) || (extra.id == "webview2" && crate::peek::web::version().is_some())
    })
}

/// winget, where Windows puts it for each account. It is a link that only
/// Windows can follow, so it is only looked for.
pub fn winget() -> Option<PathBuf> {
    let path =
        PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join(r"Microsoft\WindowsApps\winget.exe");
    std::fs::symlink_metadata(&path).ok().map(|_| path)
}

/// What winget is asked for the package `id`.
fn arguments(id: &str) -> [&str; 9] {
    [
        "install",
        "--id",
        id,
        "--exact",
        "--source",
        "winget",
        "--accept-package-agreements",
        "--accept-source-agreements",
        "--disable-interactivity",
    ]
}

/// Installs `extra` and waits for it. Windows or its own installer may ask
/// the owner something meanwhile. Only what Windows then lists as installed
/// counts.
pub fn install(extra: &Extra) -> Result<(), String> {
    let Way::Winget(packages) = extra.way else {
        return Err(format!("{} is only on its maker's page.", extra.name));
    };
    if crate::trimmer::windows::is_elevated() {
        // Another maker's installer should not get Tiddy's rights.
        return Err("Extras are not installed with administrator rights.".to_owned());
    }
    let winget = winget()
        .ok_or("winget is not on this PC. It comes with App Installer from the Microsoft Store.")?;
    let mut code = 0;
    for (at, id) in packages.iter().enumerate() {
        // One may have brought the next along.
        if extra.package_is_in(at, &listed_apps()) {
            continue;
        }
        let output = std::process::Command::new(&winget)
            .args(arguments(id))
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|error| format!("winget could not be started: {error}"))?;
        if !output.status.success() {
            code = output.status.code().unwrap_or(-1);
        }
    }
    let there = extra.is_in(&listed_apps());
    match (there, code) {
        (true, _) => Ok(()),
        (false, 0) => Err("winget finished, but Windows does not list it yet.".to_owned()),
        (false, code) => Err(why(code)),
    }
}

/// What winget's exit code means, for the ones an owner is likely to meet.
fn why(code: i32) -> String {
    match code as u32 {
        0x8A15_0011 => "The download did not match its checksum.".to_owned(),
        0x8A15_0008 => "It could not be downloaded.".to_owned(),
        0x8A15_0107 => "It needs the internet.".to_owned(),
        0x8A15_0109 | 0x8A15_010A => "It needs a restart of the PC to finish.".to_owned(),
        0x8A15_010C => "It was cancelled.".to_owned(),
        other => format!("winget could not install it (error {other:#X})."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apps(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_lowercase()).collect()
    }

    fn extra(id: &str) -> Extra {
        ALL.into_iter().find(|extra| extra.id == id).unwrap()
    }

    #[test]
    fn a_version_after_the_name_does_not_matter() {
        assert!(extra("steam").is_in(&apps(&["Steam"])));
        assert!(extra("spotifast").is_in(&apps(&["Spotifast 0.19.0"])));
        assert!(extra("spotifast").is_in(&apps(&["Spotifast v0.19"])));
    }

    #[test]
    fn a_longer_name_is_another_program() {
        assert!(!extra("steam").is_in(&apps(&["Steam Link", "SteamVR", "Steamworks"])));
        assert!(!extra("steam").is_in(&[]));
    }

    #[test]
    fn afterburner_counts_only_with_rivatuner() {
        let both = apps(&["MSI Afterburner 4.6.6", "RivaTuner Statistics Server 7.3.7"]);
        assert!(extra("afterburner").is_in(&both));
        assert!(!extra("afterburner").is_in(&both[..1]));
        assert!(extra("afterburner").package_is_in(0, &both[..1]));
        assert!(!extra("afterburner").package_is_in(1, &both[..1]));
    }

    #[test]
    fn every_package_has_a_name_to_look_for() {
        for extra in ALL {
            match extra.way {
                Way::Winget(packages) => assert_eq!(packages.len(), extra.listed.len()),
                Way::Page(page) => assert!(page.starts_with("https://")),
            }
        }
    }

    #[test]
    fn winget_is_held_to_the_exact_package_and_its_own_source() {
        let arguments = arguments("Valve.Steam");
        assert_eq!(arguments[..3], ["install", "--id", "Valve.Steam"]);
        assert!(arguments.contains(&"--exact"));
        assert!(
            arguments
                .windows(2)
                .any(|pair| pair == ["--source", "winget"])
        );
    }

    #[test]
    fn an_unknown_error_is_given_by_number() {
        assert!(why(0x8A15_FFFF_u32 as i32).contains("0x8A15FFFF"));
        assert_eq!(why(0x8A15_010C_u32 as i32), "It was cancelled.");
    }
}
