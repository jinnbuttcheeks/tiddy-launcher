//! The recorded state of one item, exactly as Windows holds it.
//!
//! The journal stores these, so that undo writes back what was there
//! instead of guessing.

use serde::{Deserialize, Serialize};

use super::catalog::Target;

/// Service start type: starts at boot.
pub const START_AUTOMATIC: u32 = 2;
/// Service start type: starts when something asks for it.
pub const START_MANUAL: u32 = 3;
/// Service start type: cannot be started.
pub const START_DISABLED: u32 = 4;

/// A packaged app's startup task was turned off by the user.
pub const PACKAGED_OFF_BY_USER: u32 = 1;

/// The state of one item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Value {
    /// The entry's `StartupApproved` bytes. `None` when there is no value,
    /// which Windows treats as on.
    Startup { flag: Option<Vec<u8>> },
    /// A packaged app's startup task state number.
    Packaged { state: u32 },
    /// A service's start type and whether its automatic start is delayed.
    Service { start: u32, delayed: bool },
    /// Whether a scheduled task is enabled.
    Task { enabled: bool },
    /// A setting's number in the registry. `None` when there is no value,
    /// which leaves the feature at its default, on.
    Setting { data: Option<u32> },
}

impl Value {
    /// Whether `target` starts or runs by itself in this state. Two kinds
    /// need the target to say: a service that is only off when Disabled,
    /// and a setting, whose "off" number is the catalog's to name.
    pub fn is_on_for(&self, target: &Target) -> bool {
        match (self, target) {
            (Value::Service { start, .. }, Target::Service { disable: true, .. }) => {
                *start != START_DISABLED
            }
            (Value::Setting { data }, Target::Setting { off, .. }) => *data != Some(*off),
            _ => self.is_on(),
        }
    }

    /// The state the trimmer writes to turn `target` off.
    pub fn turned_off_for(&self, target: &Target, filetime: u64) -> Value {
        match (self, target) {
            (Value::Service { .. }, Target::Service { disable: true, .. }) => Value::Service {
                start: START_DISABLED,
                delayed: false,
            },
            (Value::Setting { .. }, Target::Setting { off, .. }) => {
                Value::Setting { data: Some(*off) }
            }
            _ => self.turned_off(filetime),
        }
    }

    /// Whether the item starts by itself in this state.
    pub fn is_on(&self) -> bool {
        match self {
            // Bit 0 of the first byte set means the owner, or the trimmer,
            // turned it off.
            Value::Startup { flag } => flag
                .as_ref()
                .and_then(|bytes| bytes.first())
                .is_none_or(|first| first & 1 == 0),
            // 2 is on; 4 and 5 are on by policy or by the user's choice.
            Value::Packaged { state } => matches!(state, 2 | 4 | 5),
            Value::Service { start, .. } => *start == START_AUTOMATIC,
            Value::Task { enabled } => *enabled,
            // Which number means off is the catalog's to say; see
            // `is_on_for`.
            Value::Setting { .. } => true,
        }
    }

    /// The state the trimmer writes to turn this item off. `filetime` is
    /// the present time as Windows counts it, which a startup flag records.
    pub fn turned_off(&self, filetime: u64) -> Value {
        match self {
            Value::Startup { flag } => {
                let mut bytes = [0u8; 12];
                if let Some(old) = flag {
                    for (to, from) in bytes.iter_mut().zip(old).take(4) {
                        *to = *from;
                    }
                } else {
                    bytes[0] = 2;
                }
                bytes[0] |= 1;
                bytes[4..].copy_from_slice(&filetime.to_le_bytes());
                Value::Startup {
                    flag: Some(bytes.to_vec()),
                }
            }
            Value::Packaged { .. } => Value::Packaged {
                state: PACKAGED_OFF_BY_USER,
            },
            // Manual, so the service still starts if something needs it.
            // "Delayed" only describes an automatic start, so a service
            // that is not automatic is never recorded as delayed.
            Value::Service { .. } => Value::Service {
                start: START_MANUAL,
                delayed: false,
            },
            Value::Task { .. } => Value::Task { enabled: false },
            Value::Setting { .. } => self.clone(),
        }
    }

    /// Whether this is a state of the kind of thing `target` is.
    pub fn fits(&self, target: &Target) -> bool {
        matches!(
            (self, target),
            (Value::Startup { .. }, Target::Startup { .. })
                | (Value::Packaged { .. }, Target::Packaged { .. })
                | (Value::Service { .. }, Target::Service { .. })
                | (Value::Task { .. }, Target::Task { .. })
                | (Value::Setting { .. }, Target::Setting { .. })
        )
    }

    /// Whether this is a state `target` usually has while it is on, which is
    /// what it had if the trimmer turned it off. A record any program could
    /// have written is held to this, so that the worst it can bring about is
    /// that a catalog item is on.
    pub fn is_usual_for(&self, target: &Target) -> bool {
        self.fits(target)
            && self.is_writable()
            && self.is_on_for(target)
            && match (self, target) {
                (Value::Service { start, delayed }, _) => !delayed || *start == START_AUTOMATIC,
                (Value::Setting { data: Some(data) }, Target::Setting { value, .. }) => {
                    match value.as_str() {
                        // From enhanced to full.
                        "AllowTelemetry" => matches!(data, 1..=3),
                        // The peer-to-peer modes, and the two without.
                        "DODownloadMode" => matches!(data, 1..=3 | 99 | 100),
                        _ => *data <= 1,
                    }
                }
                _ => true,
            }
    }

    /// Whether this is a state the trimmer is willing to write. The journal
    /// is an ordinary file, so a value read from it is checked before the
    /// helper acts on it.
    pub fn is_writable(&self) -> bool {
        match self {
            Value::Startup { flag } => flag.as_ref().is_none_or(|bytes| bytes.len() == 12),
            Value::Packaged { state } => *state <= 5,
            Value::Service { start, .. } => {
                matches!(*start, START_AUTOMATIC | START_MANUAL | START_DISABLED)
            }
            Value::Task { .. } | Value::Setting { .. } => true,
        }
    }

    /// The state in plain words, exact enough to compare two of them.
    pub fn describe(&self) -> String {
        match self {
            Value::Startup { flag: None } => "on (no flag)".to_owned(),
            Value::Startup { flag: Some(bytes) } => {
                let hex: Vec<String> = bytes.iter().map(|byte| format!("{byte:02X}")).collect();
                format!(
                    "{} (flag {})",
                    if self.is_on() { "on" } else { "off" },
                    hex.join(" ")
                )
            }
            Value::Packaged { state } => format!(
                "{} (state {state})",
                if self.is_on() { "on" } else { "off" }
            ),
            Value::Service { start, delayed } => match (*start, *delayed) {
                (START_AUTOMATIC, true) => "Automatic (delayed)".to_owned(),
                (START_AUTOMATIC, false) => "Automatic".to_owned(),
                (START_MANUAL, _) => "Manual".to_owned(),
                (START_DISABLED, _) => "Disabled".to_owned(),
                (other, _) => format!("start type {other}"),
            },
            Value::Task { enabled: true } => "enabled".to_owned(),
            Value::Task { enabled: false } => "disabled".to_owned(),
            Value::Setting { data: None } => "not set".to_owned(),
            Value::Setting { data: Some(data) } => format!("set to {data}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flag(bytes: &[u8]) -> Value {
        Value::Startup {
            flag: Some(bytes.to_vec()),
        }
    }

    #[test]
    fn a_startup_flag_is_on_unless_bit_zero_is_set() {
        assert!(Value::Startup { flag: None }.is_on());
        assert!(flag(&[2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]).is_on());
        assert!(flag(&[6, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]).is_on());
        assert!(!flag(&[3, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8]).is_on());
        assert!(!flag(&[7, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8]).is_on());
    }

    #[test]
    fn turning_a_startup_entry_off_sets_the_bit_and_the_time() {
        let time = 0x01DD_06B9_74AA_5106_u64;
        let expected = flag(&[3, 0, 0, 0, 0x06, 0x51, 0xAA, 0x74, 0xB9, 0x06, 0xDD, 0x01]);
        assert_eq!(Value::Startup { flag: None }.turned_off(time), expected);
        assert_eq!(
            flag(&[2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]).turned_off(time),
            expected
        );
        // Other bits of the first four bytes are kept.
        let off = flag(&[6, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]).turned_off(time);
        assert_eq!(
            off,
            flag(&[7, 0, 0, 0, 0x06, 0x51, 0xAA, 0x74, 0xB9, 0x06, 0xDD, 0x01])
        );
        assert!(!off.is_on());
    }

    #[test]
    fn a_service_is_on_only_when_automatic_and_goes_to_manual() {
        let automatic = Value::Service {
            start: START_AUTOMATIC,
            delayed: true,
        };
        assert!(automatic.is_on());
        let off = automatic.turned_off(0);
        assert_eq!(
            off,
            Value::Service {
                start: START_MANUAL,
                delayed: false
            }
        );
        assert!(!off.is_on());
        assert!(
            !Value::Service {
                start: START_DISABLED,
                delayed: false
            }
            .is_on()
        );
    }

    #[test]
    fn a_service_marked_disable_is_on_until_disabled() {
        let target = Target::Service {
            name: "x".into(),
            disable: true,
        };
        let manual = Value::Service {
            start: START_MANUAL,
            delayed: false,
        };
        // Manual still starts on a trigger, so it counts as on.
        assert!(manual.is_on_for(&target));
        let off = manual.turned_off_for(&target, 0);
        assert_eq!(
            off,
            Value::Service {
                start: START_DISABLED,
                delayed: false
            }
        );
        assert!(!off.is_on_for(&target));
        // The same Manual service is off for an item that only asks for Manual.
        let gentle = Target::Service {
            name: "x".into(),
            disable: false,
        };
        assert!(!manual.is_on_for(&gentle));
    }

    #[test]
    fn a_setting_is_off_only_at_the_number_the_catalog_names() {
        let policy = Target::Setting {
            hive: crate::trimmer::catalog::Hive::User,
            key: "k".into(),
            value: "TurnOff".into(),
            off: 1,
        };
        assert!(Value::Setting { data: None }.is_on_for(&policy));
        assert!(Value::Setting { data: Some(0) }.is_on_for(&policy));
        assert!(!Value::Setting { data: Some(1) }.is_on_for(&policy));
        assert_eq!(
            Value::Setting { data: None }.turned_off_for(&policy, 0),
            Value::Setting { data: Some(1) }
        );
        let switch = Target::Setting {
            hive: crate::trimmer::catalog::Hive::User,
            key: "k".into(),
            value: "Enabled".into(),
            off: 0,
        };
        assert!(Value::Setting { data: Some(1) }.is_on_for(&switch));
        assert!(!Value::Setting { data: Some(0) }.is_on_for(&switch));
    }

    #[test]
    fn packaged_and_task_states() {
        assert!(Value::Packaged { state: 2 }.is_on());
        assert!(!Value::Packaged { state: 0 }.is_on());
        assert!(!Value::Packaged { state: 1 }.is_on());
        assert_eq!(
            Value::Packaged { state: 2 }.turned_off(0),
            Value::Packaged { state: 1 }
        );
        assert!(Value::Task { enabled: true }.is_on());
        assert_eq!(
            Value::Task { enabled: true }.turned_off(0),
            Value::Task { enabled: false }
        );
    }

    #[test]
    fn values_that_windows_could_not_hold_are_not_writable() {
        assert!(!flag(&[3, 0]).is_writable());
        assert!(Value::Startup { flag: None }.is_writable());
        assert!(
            !Value::Service {
                start: 0,
                delayed: false
            }
            .is_writable()
        );
        assert!(!Value::Packaged { state: 9 }.is_writable());
    }

    #[test]
    fn a_record_anyone_could_write_can_only_turn_an_item_on() {
        let catalog = crate::trimmer::catalog::Catalog::shipped();
        let usual = |id: &str, value: Value| value.is_usual_for(&catalog.get(id).unwrap().target);
        let service = |start, delayed| Value::Service { start, delayed };
        let setting = |data| Value::Setting { data };
        assert!(usual("service.update-orchestrator", service(2, true)));
        assert!(usual("service.search-index", service(3, false)));
        // Neither turned off for good, nor in a state it was not on in.
        for (start, delayed) in [(4, false), (3, false), (3, true), (0, false)] {
            assert!(!usual(
                "service.update-orchestrator",
                service(start, delayed)
            ));
        }
        assert!(usual("task.device-census", Value::Task { enabled: true }));
        assert!(!usual("task.device-census", Value::Task { enabled: false }));
        for id in [
            "setting.telemetry",
            "setting.delivery-optimization",
            "setting.recall",
            "setting.visual-studio-telemetry",
        ] {
            assert!(usual(id, setting(None)), "{id}");
            assert!(!usual(id, setting(Some(0xDEAD_BEEF))), "{id}");
        }
        assert!(usual("setting.telemetry", setting(Some(3))));
        assert!(!usual("setting.telemetry", setting(Some(0))));
        assert!(usual("setting.delivery-optimization", setting(Some(100))));
        assert!(!usual("setting.recall", setting(Some(1))));
        assert!(!usual("setting.recall", service(2, false)));
    }

    #[test]
    fn a_value_only_fits_a_target_of_its_own_kind() {
        let service = Target::Service {
            name: "x".into(),
            disable: false,
        };
        assert!(
            Value::Service {
                start: 2,
                delayed: false
            }
            .fits(&service)
        );
        assert!(!Value::Task { enabled: true }.fits(&service));
    }

    #[test]
    fn values_survive_the_journal_format() {
        for value in [
            Value::Startup { flag: None },
            flag(&[3, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8]),
            Value::Packaged { state: 2 },
            Value::Service {
                start: 2,
                delayed: true,
            },
            Value::Task { enabled: false },
        ] {
            let text = serde_json::to_string(&value).unwrap();
            assert_eq!(serde_json::from_str::<Value>(&text).unwrap(), value);
        }
    }
}
