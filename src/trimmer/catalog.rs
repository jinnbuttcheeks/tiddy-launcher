//! The list of things the trimmer may change, and the list it never may.
//!
//! The catalog is a data file in the repository, built into the program. An
//! item that is not in it cannot be changed, and an item that matches the
//! protected list is refused when the catalog is loaded and again when a
//! change is asked for.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

/// How much an item is trusted to be harmless.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    /// Offered by default after review.
    Safe,
    /// Opt-in, one item at a time.
    Deep,
}

impl Tier {
    pub fn title(self) -> &'static str {
        match self {
            Tier::Safe => "safe",
            Tier::Deep => "deep",
        }
    }
}

/// Whose registry or Startup folder a startup entry lives in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Hive {
    /// The signed-in user's.
    User,
    /// The whole machine's. Changing it needs admin rights.
    Machine,
}

/// Which of the lists on Task Manager's "Startup apps" page an entry is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StartupList {
    /// The registry's Run list.
    Run,
    /// The Run list for 32-bit programs.
    Run32,
    /// A shortcut in the Startup folder.
    StartupFolder,
}

impl StartupList {
    /// The name of this list's key under `Explorer\StartupApproved`.
    pub fn approved_key(self) -> &'static str {
        match self {
            StartupList::Run => "Run",
            StartupList::Run32 => "Run32",
            StartupList::StartupFolder => "StartupFolder",
        }
    }
}

/// The thing an item changes. The kind decides how its state is read, how
/// the change is made and how it is put back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Target {
    /// An app in a Run list or a shortcut in a Startup folder.
    Startup {
        hive: Hive,
        list: StartupList,
        /// The entry's name in the Run list, or the shortcut's file name.
        name: String,
    },
    /// A Store app's startup task.
    Packaged {
        /// The package family name.
        family: String,
        /// The startup task's id.
        task: String,
    },
    /// A Windows service, by its service name.
    Service {
        name: String,
        /// Turn it off by setting it to Disabled instead of Manual. Needed
        /// for a service that Windows starts on a trigger, which Manual
        /// does not stop.
        #[serde(default)]
        disable: bool,
    },
    /// A scheduled task, by its full path.
    Task { path: String },
    /// A Windows feature's documented setting or policy: one number in the
    /// registry.
    Setting {
        hive: Hive,
        /// The key's path under the hive.
        key: String,
        /// The value's name.
        value: String,
        /// The number that means the feature is off. Any other number, or
        /// no value at all, means it is on.
        off: u32,
    },
}

impl Target {
    /// Whether changing this needs admin rights, and so the helper.
    pub fn needs_admin(&self) -> bool {
        match self {
            Target::Startup { hive, .. } => *hive == Hive::Machine,
            // Windows lets only administrators write policies, the user's
            // own included.
            Target::Setting { hive, key, .. } => {
                *hive == Hive::Machine || key.to_lowercase().starts_with(r"software\policies\")
            }
            Target::Packaged { .. } => false,
            Target::Service { .. } | Target::Task { .. } => true,
        }
    }

    /// The name the protected list is matched against.
    pub fn key(&self) -> &str {
        match self {
            Target::Startup { name, .. } => name,
            Target::Packaged { family, .. } => family,
            Target::Service { name, .. } => name,
            Target::Task { path } => path,
            Target::Setting { key, .. } => key,
        }
    }

    /// A name that tells this target from every other, for tests and for
    /// refusing a catalog that lists the same thing twice.
    pub fn unique_key(&self) -> String {
        match self {
            Target::Setting {
                hive, key, value, ..
            } => format!("{hive:?}\\{key}\\{value}"),
            Target::Startup { hive, list, name } => format!("{hive:?}\\{list:?}\\{name}"),
            Target::Packaged { family, task } => format!("{family}\\{task}"),
            other => other.key().to_owned(),
        }
    }

    /// What kind of thing this is, in a few plain words.
    pub fn kind_title(&self) -> &'static str {
        match self {
            Target::Startup {
                list: StartupList::StartupFolder,
                ..
            } => "startup shortcut",
            Target::Startup { .. } => "startup app",
            Target::Packaged { .. } => "Store app startup",
            Target::Service { .. } => "service",
            Target::Task { .. } => "scheduled task",
            Target::Setting { .. } => "Windows setting",
        }
    }
}

/// One thing the trimmer knows how to turn off and back on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub id: String,
    pub tier: Tier,
    /// Plain-language name.
    pub name: String,
    /// What it is.
    pub what: String,
    /// What stops working, or changes, when it is off.
    pub if_off: String,
    /// What turning it off saves, as measured on this PC.
    pub saves: String,
    /// Whether the review list starts with this item ticked.
    pub recommended: bool,
    pub target: Target,
}

/// The whole catalog.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Catalog {
    /// Patterns for things that are never changed. A pattern is matched
    /// anywhere in a target's name, ignoring case; one that starts with `=`
    /// must match the whole name.
    pub protected: Vec<String>,
    pub items: Vec<Item>,
}

/// Whether `key` matches one of the `protected` patterns.
fn matches_protected(protected: &[String], key: &str) -> bool {
    let key = key.to_lowercase();
    protected.iter().any(|pattern| {
        let pattern = pattern.to_lowercase();
        match pattern.strip_prefix('=') {
            Some(whole) => key == whole,
            None => !pattern.is_empty() && key.contains(&pattern),
        }
    })
}

impl Catalog {
    /// Reads a catalog, refusing one with a malformed id, a repeated id or
    /// an item that matches its own protected list.
    pub fn parse(text: &str) -> Result<Catalog, String> {
        let catalog: Catalog =
            serde_json::from_str(text).map_err(|error| format!("catalog: {error}"))?;
        let mut seen = HashSet::new();
        for item in &catalog.items {
            let well_formed = !item.id.is_empty()
                && item
                    .id
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '-');
            if !well_formed {
                return Err(format!("catalog: \"{}\" is not a valid id", item.id));
            }
            if !seen.insert(item.id.as_str()) {
                return Err(format!("catalog: \"{}\" is listed twice", item.id));
            }
            if catalog
                .items
                .iter()
                .filter(|other| other.target.unique_key() == item.target.unique_key())
                .count()
                > 1
            {
                return Err(format!(
                    "catalog: \"{}\" changes the same thing as another item",
                    item.id
                ));
            }
            // Deep items are opt-in, one at a time; none starts ticked.
            if item.tier == Tier::Deep && item.recommended {
                return Err(format!(
                    "catalog: \"{}\" is a Deep item and cannot be recommended",
                    item.id
                ));
            }
            if catalog.is_protected(&item.target) {
                return Err(format!(
                    "catalog: \"{}\" names something on the protected list",
                    item.id
                ));
            }
        }
        Ok(catalog)
    }

    /// The catalog built into the program.
    pub fn shipped() -> Catalog {
        Catalog::parse(include_str!("../../data/trimmer-catalog.json"))
            .expect("the shipped catalog is checked by a test")
    }

    /// Whether `target` is something the trimmer must never change.
    pub fn is_protected(&self, target: &Target) -> bool {
        matches_protected(&self.protected, target.key())
    }

    pub fn get(&self, id: &str) -> Option<&Item> {
        self.items.iter().find(|item| item.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_items(items: &str) -> String {
        format!(r#"{{"protected": ["tailscale", "=bfe"], "items": [{items}]}}"#)
    }

    fn service(id: &str, name: &str) -> String {
        format!(
            r#"{{"id": "{id}", "tier": "safe", "name": "n", "what": "w", "if_off": "o",
                "saves": "s", "recommended": true,
                "target": {{"kind": "service", "name": "{name}"}}}}"#
        )
    }

    #[test]
    fn the_shipped_catalog_loads_and_has_safe_items_of_each_built_kind() {
        let catalog = Catalog::parse(include_str!("../../data/trimmer-catalog.json")).unwrap();
        assert!(catalog.items.iter().any(|item| item.tier == Tier::Safe));
        assert!(catalog.items.iter().any(|item| item.tier == Tier::Deep));
        let has = |test: fn(&Target) -> bool| catalog.items.iter().any(|item| test(&item.target));
        assert!(has(|t| matches!(t, Target::Startup { .. })));
        assert!(has(|t| matches!(t, Target::Service { .. })));
        assert!(has(|t| matches!(t, Target::Task { .. })));
        assert!(has(|t| matches!(t, Target::Setting { .. })));
        for item in &catalog.items {
            assert!(!item.name.is_empty() && !item.what.is_empty() && !item.if_off.is_empty());
        }
    }

    #[test]
    fn the_shipped_protected_list_covers_what_the_owner_relies_on() {
        let catalog = Catalog::shipped();
        for name in [
            "WinDefend",
            "SecurityHealth",
            "mpssvc",
            "Dnscache",
            "Audiosrv",
            "RtkAudUService",
            "AMDNoiseSuppression",
            "AMD External Events Utility",
            "\\StartCN",
            "GameInputRedistService",
            "XboxService",
            "GamingServices",
            "Tailscale",
            "Tailscale.lnk",
            "Claude Remote Control.lnk",
            "Claude_pzs8sxrjxfjjc",
            "CoworkVMService",
            "WSLService",
            "\\Qwen Control Helper",
            "ApolloService",
            "Stream Deck",
            "Volume Controller SD plugin",
            "\\MSIAfterburner",
            "\\rustyfiles helper S-1-5-21",
            "\\Tiddy",
            "Proton VPN",
        ] {
            let target = Target::Service {
                name: name.to_owned(),
                disable: false,
            };
            assert!(catalog.is_protected(&target), "{name} should be protected");
        }
    }

    #[test]
    fn a_protected_item_is_refused_at_load() {
        let error = Catalog::parse(&with_items(&service("service.vpn", "Tailscale"))).unwrap_err();
        assert!(error.contains("protected"), "{error}");
        let error = Catalog::parse(&with_items(&service("service.fw", "BFE"))).unwrap_err();
        assert!(error.contains("protected"), "{error}");
    }

    #[test]
    fn a_whole_name_pattern_does_not_match_inside_a_longer_name() {
        let catalog = Catalog::parse(&with_items(&service("service.x", "SubFeature"))).unwrap();
        assert_eq!(catalog.items.len(), 1);
    }

    #[test]
    fn a_repeated_or_malformed_id_is_refused() {
        let twice = format!("{},{}", service("a.b", "One"), service("a.b", "Two"));
        assert!(
            Catalog::parse(&with_items(&twice))
                .unwrap_err()
                .contains("twice")
        );
        assert!(
            Catalog::parse(&with_items(&service("Has Space", "One")))
                .unwrap_err()
                .contains("valid id")
        );
    }

    #[test]
    fn two_items_for_the_same_thing_are_refused() {
        let twice = format!("{},{}", service("a.one", "Same"), service("a.two", "Same"));
        assert!(
            Catalog::parse(&with_items(&twice))
                .unwrap_err()
                .contains("same thing")
        );
    }

    #[test]
    fn a_deep_item_can_never_start_ticked() {
        let deep = service("a.deep", "Deep").replace("\"safe\"", "\"deep\"");
        assert!(
            Catalog::parse(&with_items(&deep))
                .unwrap_err()
                .contains("Deep item")
        );
        let shipped = Catalog::shipped();
        assert!(
            shipped
                .items
                .iter()
                .filter(|item| item.tier == Tier::Deep)
                .all(|item| !item.recommended)
        );
    }

    #[test]
    fn a_machine_wide_setting_needs_the_helper_and_a_users_does_not() {
        let setting = |hive| Target::Setting {
            hive,
            key: "k".into(),
            value: "v".into(),
            off: 0,
        };
        assert!(setting(Hive::Machine).needs_admin());
        assert!(!setting(Hive::User).needs_admin());
    }

    #[test]
    fn a_users_policy_needs_the_helper_because_only_administrators_can_write_there() {
        let catalog = Catalog::shipped();
        let copilot = &catalog.get("setting.copilot").unwrap().target;
        assert!(copilot.needs_admin());
        let tips = &catalog.get("setting.tips").unwrap().target;
        assert!(!tips.needs_admin());
    }

    #[test]
    fn only_user_startup_and_packaged_items_avoid_the_helper() {
        let user = Target::Startup {
            hive: Hive::User,
            list: StartupList::Run,
            name: "x".into(),
        };
        let machine = Target::Startup {
            hive: Hive::Machine,
            list: StartupList::Run,
            name: "x".into(),
        };
        let packaged = Target::Packaged {
            family: "f".into(),
            task: "t".into(),
        };
        assert!(!user.needs_admin());
        assert!(!packaged.needs_admin());
        assert!(machine.needs_admin());
        assert!(
            Target::Service {
                name: "x".into(),
                disable: false
            }
            .needs_admin()
        );
        assert!(Target::Task { path: "x".into() }.needs_admin());
    }
}
