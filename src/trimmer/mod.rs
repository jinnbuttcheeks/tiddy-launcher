//! The boot-time trimmer: turns off things that start with Windows, records
//! every change, and puts any of them back.
//!
//! Nothing outside the catalog is ever changed. Turning something off is
//! written to the journal before it is done, and putting it back only once
//! Windows shows that it is back, so that a crash or a refusal at any moment
//! leaves the original value on record. Undo writes back that value.

pub mod catalog;
pub mod helper;
pub mod journal;
pub mod run;
pub mod system;
pub mod value;
pub mod windows;

use std::fmt;

use catalog::{Catalog, Item, Target, Tier};
use journal::{Action, Journal, Record};
use system::System;
use value::Value;

/// What the scan found for one catalog item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// It starts by itself.
    On(Value),
    /// It does not start by itself.
    Off(Value),
    /// It is not on this PC.
    Absent,
    /// Its state could not be read.
    Unreadable(String),
}

/// One line of the scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row<'a> {
    pub item: &'a Item,
    pub state: State,
    /// Whether the trimmer turned it off and has not put it back.
    pub by_tiddy: bool,
}

impl Row<'_> {
    /// The state in a few plain words.
    pub fn state_text(&self) -> String {
        match (&self.state, self.by_tiddy) {
            (State::On(_), true) => "On again (Tiddy had turned it off)".to_owned(),
            (State::On(_), false) => "On".to_owned(),
            (State::Off(_), true) => "Off, by Tiddy".to_owned(),
            (State::Off(_), false) => "Already off".to_owned(),
            (State::Absent, _) => "Not on this PC".to_owned(),
            (State::Unreadable(_), _) => "Could not be read".to_owned(),
        }
    }
}

/// Why the trimmer would not do something.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The id is not in the catalog.
    Unknown(String),
    /// The item names something on the protected list.
    Protected(String),
    /// The item is not on this PC.
    Absent(String),
    /// The change needs admin rights, which this process does not have.
    NeedsHelper,
    /// The trimmer has no change of its own to put back for this item.
    NothingToUndo(String),
    /// No restore point could be made, so nothing was changed.
    RestorePoint(String),
    /// Windows refused, or the journal could not be written.
    Failed(String),
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refusal::Unknown(id) => write!(f, "\"{id}\" is not in the catalog"),
            Refusal::Protected(id) => write!(f, "\"{id}\" is protected and is never changed"),
            Refusal::Absent(id) => write!(f, "\"{id}\" is not on this PC"),
            Refusal::NeedsHelper => write!(f, "this needs the admin helper"),
            Refusal::NothingToUndo(id) => write!(f, "Tiddy has not changed \"{id}\""),
            Refusal::RestorePoint(why) => {
                write!(
                    f,
                    "no restore point could be made, so nothing was changed: {why}"
                )
            }
            Refusal::Failed(why) => write!(f, "{why}"),
        }
    }
}

/// What a successful apply or revert did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Changed {
        before: Value,
        after: Value,
    },
    /// The item was already in the wanted state.
    NoChange(Value),
    /// The item has left this PC since, so there is nothing to put back.
    Gone,
}

/// One line of a dry run: what applying an item would do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub id: String,
    pub name: String,
    pub needs_admin: bool,
    /// The value now and the value after, `None` when nothing would
    /// change, or why it cannot be done.
    pub change: Result<Option<(Value, Value)>, Refusal>,
}

impl Step {
    /// The step as one line of text.
    pub fn line(&self) -> String {
        let how = if self.needs_admin {
            "admin helper"
        } else {
            "no admin"
        };
        match &self.change {
            Ok(Some((before, after))) => format!(
                "WOULD CHANGE  {}  ({}): {} -> {}  [{how}]",
                self.id,
                self.name,
                before.describe(),
                after.describe()
            ),
            Ok(None) => format!("no change     {}  ({}): already off", self.id, self.name),
            Err(refusal) => format!("skipped       {}  ({}): {refusal}", self.id, self.name),
        }
    }
}

fn not_recorded(error: std::io::Error) -> Refusal {
    Refusal::Failed(format!("the journal could not be written: {error}"))
}

/// The trimmer, working on one catalog, one PC and one journal.
pub struct Trimmer<'a, S: System> {
    pub catalog: &'a Catalog,
    pub system: S,
    pub journal: Journal,
}

impl<'a, S: System> Trimmer<'a, S> {
    pub fn new(catalog: &'a Catalog, system: S, journal: Journal) -> Self {
        Self {
            catalog,
            system,
            journal,
        }
    }

    fn item(&self, id: &str) -> Result<&'a Item, Refusal> {
        let item = self
            .catalog
            .get(id)
            .ok_or_else(|| Refusal::Unknown(id.to_owned()))?;
        if self.catalog.is_protected(&item.target) {
            return Err(Refusal::Protected(id.to_owned()));
        }
        Ok(item)
    }

    /// The state of every catalog item. Changes nothing.
    pub fn scan(&self) -> Vec<Row<'a>> {
        self.catalog
            .items
            .iter()
            .map(|item| {
                let state = match self.system.read(&item.target) {
                    Ok(Some(value)) if value.is_on_for(&item.target) => State::On(value),
                    Ok(Some(value)) => State::Off(value),
                    Ok(None) => State::Absent,
                    Err(error) => State::Unreadable(error),
                };
                Row {
                    item,
                    state,
                    by_tiddy: self.journal.original(&item.id).is_some(),
                }
            })
            .collect()
    }

    /// What applying each of `ids` would do. Changes nothing.
    pub fn plan(&self, ids: &[String]) -> Vec<Step> {
        ids.iter()
            .map(|id| {
                let item = self.catalog.get(id);
                let change = self.item(id).and_then(|item| {
                    match self.system.read(&item.target).map_err(Refusal::Failed)? {
                        None => Err(Refusal::Absent(id.clone())),
                        Some(now) if now.is_on_for(&item.target) => {
                            let after = now.turned_off_for(&item.target, self.system.filetime());
                            Ok(Some((now, after)))
                        }
                        Some(_) => Ok(None),
                    }
                });
                Step {
                    id: id.clone(),
                    name: item.map(|item| item.name.clone()).unwrap_or_default(),
                    needs_admin: item.is_some_and(|item| item.target.needs_admin()),
                    change,
                }
            })
            .collect()
    }

    /// Makes sure a restore point is on record before anything is changed.
    /// Only a process with admin rights can make one.
    fn ensure_restore_point(&mut self) -> Result<(), Refusal> {
        if !self.system.elevated() {
            return if self.journal.has_restore_point() {
                Ok(())
            } else {
                Err(Refusal::NeedsHelper)
            };
        }
        // With admin rights only a record no other program can have written
        // will do.
        if self.journal.has_trusted_restore_point() {
            return Ok(());
        }
        let detail = self
            .system
            .create_restore_point()
            .map_err(Refusal::RestorePoint)?;
        self.journal
            .append_protected(Record::RestorePoint {
                time: journal::now_text(),
                detail,
            })
            .map_err(not_recorded)
    }

    /// Writes a change to `item` in the journal. One that takes admin
    /// rights goes in the copy only administrators can write to.
    fn record(
        &mut self,
        item: &Item,
        action: Action,
        before: &Value,
        after: &Value,
    ) -> Result<(), Refusal> {
        let record = Record::Change {
            item: item.id.clone(),
            action,
            time: journal::now_text(),
            before: before.clone(),
            after: after.clone(),
        };
        if item.target.needs_admin() {
            self.journal.append_protected(record)
        } else {
            self.journal.append(record)
        }
        .map_err(not_recorded)
    }

    /// Makes a change and checks it held.
    fn write(&mut self, item: &Item, after: &Value) -> Result<(), Refusal> {
        self.system
            .write(&item.target, after)
            .and_then(|()| self.system.read(&item.target))
            .and_then(|now| match now {
                Some(now) if now == *after => Ok(()),
                Some(now) => Err(format!(
                    "Windows shows {} after the change, not {}",
                    now.describe(),
                    after.describe()
                )),
                None => Err("the item disappeared".to_owned()),
            })
            .map_err(Refusal::Failed)
    }

    /// The value to put `item` back to. For an item that takes admin rights
    /// this is the one recorded where only administrators can write. Older
    /// versions kept their records in the owner's folder, where any program
    /// can change them, so of those only a value that is usual for the item
    /// is taken.
    fn original(&self, item: &Item) -> Result<Value, Refusal> {
        let guarded = item.target.needs_admin();
        let trusted = guarded
            .then(|| self.journal.trusted_original(&item.id))
            .flatten();
        let original = trusted
            .or_else(|| self.journal.original(&item.id))
            .ok_or_else(|| Refusal::NothingToUndo(item.id.clone()))?;
        let usable = original.fits(&item.target)
            && original.is_writable()
            && (!guarded || trusted.is_some() || original.is_usual_for(&item.target));
        if usable {
            Ok(original.clone())
        } else {
            Err(Refusal::Failed(format!(
                "the journal's record for \"{}\" is not a value Tiddy will write",
                item.id
            )))
        }
    }

    /// Turns one catalog item off.
    pub fn apply(&mut self, id: &str) -> Result<Outcome, Refusal> {
        let item = self.item(id)?;
        let now = self
            .system
            .read(&item.target)
            .map_err(Refusal::Failed)?
            .ok_or_else(|| Refusal::Absent(id.to_owned()))?;
        if !now.is_on_for(&item.target) {
            return Ok(Outcome::NoChange(now));
        }
        if !now.is_writable() {
            return Err(Refusal::Failed(format!(
                "\"{id}\" is in a state Tiddy could not put back ({}), so it was left alone",
                now.describe()
            )));
        }
        if item.target.needs_admin() && !self.system.elevated() {
            return Err(Refusal::NeedsHelper);
        }
        self.ensure_restore_point()?;
        let after = now.turned_off_for(&item.target, self.system.filetime());
        // What an older version recorded where the helper trusts it only
        // partly is still what the owner had, and not the value now.
        let earlier = item
            .target
            .needs_admin()
            .then(|| self.original(item).ok())
            .flatten();
        let before = earlier.unwrap_or_else(|| now.clone());
        // An item turned off earlier that came on again still has its first
        // original on record, which a change that fails must not close.
        let open_before = self.journal.original(id).is_some();
        self.record(item, Action::Apply, &before, &after)?;
        self.write(item, &after).inspect_err(|_| {
            // A change that did not happen must not stay on record as one
            // to undo. If the item is exactly as it was, say so.
            let untouched = self.system.read(&item.target) == Ok(Some(now.clone()));
            if untouched && !open_before {
                let _ = self.record(item, Action::Revert, &now, &now);
            }
        })?;
        Ok(Outcome::Changed { before: now, after })
    }

    /// Puts one catalog item back to the value the journal recorded before
    /// the trimmer first changed it.
    pub fn revert(&mut self, id: &str) -> Result<Outcome, Refusal> {
        let item = self.item(id)?;
        let original = self.original(item)?;
        if item.target.needs_admin() && !self.system.elevated() {
            return Err(Refusal::NeedsHelper);
        }
        let Some(now) = self.system.read(&item.target).map_err(Refusal::Failed)? else {
            // The app is gone, and nothing can be put back for it. A startup
            // entry's flag stays behind, though, and would keep the app off
            // if it is installed again; that it is reset matters less than
            // that the record can be closed.
            if matches!(item.target, Target::Startup { .. }) {
                let _ = self.system.write(&item.target, &original);
            }
            self.record(item, Action::Revert, &original, &original)?;
            return Ok(Outcome::Gone);
        };
        if now == original {
            // Something else already put it back. Close the record.
            self.record(item, Action::Revert, &now, &original)?;
            return Ok(Outcome::NoChange(now));
        }
        // Only a change that is seen to have held is recorded: until then
        // the original has to stay on record.
        self.write(item, &original)?;
        self.record(item, Action::Revert, &now, &original)?;
        Ok(Outcome::Changed {
            before: now,
            after: original,
        })
    }

    /// Puts back everything the trimmer changed, latest first. With a
    /// tier, only that tier's items.
    pub fn revert_all(&mut self, tier: Option<Tier>) -> Vec<(String, Result<Outcome, Refusal>)> {
        let mut ids: Vec<String> = self
            .journal
            .outstanding()
            .into_iter()
            .map(|(id, _)| id.to_owned())
            .filter(|id| {
                tier.is_none_or(|tier| self.catalog.get(id).is_some_and(|item| item.tier == tier))
            })
            .collect();
        ids.reverse();
        ids.into_iter()
            .map(|id| {
                let result = self.revert(&id);
                (id, result)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::catalog::{Hive, StartupList};
    use super::system::fake::FakeSystem;
    use super::*;

    const CATALOG: &str = r#"{
        "protected": ["tailscale"],
        "items": [
            {"id": "startup.app", "tier": "safe", "name": "App", "what": "w", "if_off": "o",
             "saves": "s", "recommended": true,
             "target": {"kind": "startup", "hive": "user", "list": "run", "name": "App"}},
            {"id": "startup.machine", "tier": "safe", "name": "Machine app", "what": "w",
             "if_off": "o", "saves": "s", "recommended": true,
             "target": {"kind": "startup", "hive": "machine", "list": "run", "name": "MachineApp"}},
            {"id": "packaged.app", "tier": "safe", "name": "Store app", "what": "w",
             "if_off": "o", "saves": "s", "recommended": true,
             "target": {"kind": "packaged", "family": "Some.App_abc", "task": "Startup"}},
            {"id": "service.updater", "tier": "safe", "name": "Updater", "what": "w",
             "if_off": "o", "saves": "s", "recommended": true,
             "target": {"kind": "service", "name": "Updater"}},
            {"id": "task.census", "tier": "safe", "name": "Census", "what": "w", "if_off": "o",
             "saves": "s", "recommended": true,
             "target": {"kind": "task", "path": "\\Census"}},
            {"id": "service.deep", "tier": "deep", "name": "Deep", "what": "w", "if_off": "o",
             "saves": "s", "recommended": false,
             "target": {"kind": "service", "name": "DeepService"}},
            {"id": "service.gone", "tier": "safe", "name": "Gone", "what": "w", "if_off": "o",
             "saves": "s", "recommended": true,
             "target": {"kind": "service", "name": "NotInstalled"}},
            {"id": "setting.feature", "tier": "safe", "name": "Feature", "what": "w",
             "if_off": "o", "saves": "s", "recommended": true,
             "target": {"kind": "setting", "hive": "user", "key": "Software\\Feature",
                        "value": "Enabled", "off": 0}},
            {"id": "service.triggered", "tier": "deep", "name": "Triggered", "what": "w",
             "if_off": "o", "saves": "s", "recommended": false,
             "target": {"kind": "service", "name": "Triggered", "disable": true}}
        ]
    }"#;

    fn catalog() -> Catalog {
        Catalog::parse(CATALOG).unwrap()
    }

    fn target(catalog: &Catalog, id: &str) -> Target {
        catalog.get(id).unwrap().target.clone()
    }

    /// The starting state of every kind of item, each of them on.
    fn starting(catalog: &Catalog) -> Vec<(&'static str, Value)> {
        let _ = catalog;
        vec![
            ("startup.app", Value::Startup { flag: None }),
            (
                "startup.machine",
                Value::Startup {
                    flag: Some(vec![6, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
                },
            ),
            ("packaged.app", Value::Packaged { state: 2 }),
            (
                "service.updater",
                Value::Service {
                    start: 2,
                    delayed: true,
                },
            ),
            ("task.census", Value::Task { enabled: true }),
            (
                "service.deep",
                Value::Service {
                    start: 2,
                    delayed: false,
                },
            ),
            // A setting with no value yet: the feature is at its default.
            ("setting.feature", Value::Setting { data: None }),
            // A Manual service that a trigger starts: only Disabled stops it.
            (
                "service.triggered",
                Value::Service {
                    start: 3,
                    delayed: false,
                },
            ),
        ]
    }

    fn pc(catalog: &Catalog, elevated: bool) -> FakeSystem {
        let mut system = FakeSystem {
            elevated,
            ..FakeSystem::default()
        };
        for (id, value) in starting(catalog) {
            system = system.with(&target(catalog, id), value);
        }
        system
    }

    fn folders(dir: &tempfile::TempDir) -> Vec<PathBuf> {
        vec![dir.path().to_path_buf()]
    }

    #[test]
    fn scan_reports_every_item_and_changes_nothing() {
        let catalog = catalog();
        let dir = tempfile::tempdir().unwrap();
        let system = pc(&catalog, false).with(
            &target(&catalog, "task.census"),
            Value::Task { enabled: false },
        );
        let trimmer = Trimmer::new(&catalog, system, Journal::open(&folders(&dir)));
        let rows = trimmer.scan();
        assert_eq!(rows.len(), catalog.items.len());
        let state = |id: &str| &rows.iter().find(|row| row.item.id == id).unwrap().state;
        assert!(matches!(state("startup.app"), State::On(_)));
        assert!(matches!(state("task.census"), State::Off(_)));
        assert_eq!(state("service.gone"), &State::Absent);
        assert!(rows.iter().all(|row| !row.by_tiddy));
        assert_eq!(trimmer.system.writes, 0);
        assert!(trimmer.journal.records().is_empty());
    }

    #[test]
    fn apply_then_revert_returns_the_exact_starting_state_for_every_kind() {
        let catalog = catalog();
        let dir = tempfile::tempdir().unwrap();
        let mut trimmer = Trimmer::new(&catalog, pc(&catalog, true), Journal::open(&folders(&dir)));
        for (id, start) in starting(&catalog) {
            let target = target(&catalog, id);
            let applied = trimmer.apply(id).unwrap();
            assert!(matches!(applied, Outcome::Changed { .. }), "{id}");
            let off = trimmer.system.value(&target).unwrap();
            assert!(!off.is_on_for(&target), "{id} should be off");
            assert_ne!(off, start);
            trimmer.revert(id).unwrap();
            assert_eq!(trimmer.system.value(&target), Some(start), "{id}");
        }
        assert!(trimmer.journal.outstanding().is_empty());
        // One restore point, made before the first change only.
        assert_eq!(trimmer.system.restore_points, 1);
        assert!(matches!(
            trimmer.journal.records()[0],
            Record::RestorePoint { .. }
        ));
    }

    #[test]
    fn revert_works_from_the_journal_on_disk_after_a_crash() {
        let catalog = catalog();
        let dir = tempfile::tempdir().unwrap();
        let mut trimmer = Trimmer::new(&catalog, pc(&catalog, true), Journal::open(&folders(&dir)));
        for (id, _) in starting(&catalog) {
            trimmer.apply(id).unwrap();
        }
        // The program dies. Only the PC and the journal file survive.
        let system = trimmer.system;
        let mut trimmer = Trimmer::new(&catalog, system, Journal::open(&folders(&dir)));
        let results = trimmer.revert_all(None);
        assert_eq!(results.len(), starting(&catalog).len());
        assert!(results.iter().all(|(_, result)| result.is_ok()));
        for (id, start) in starting(&catalog) {
            assert_eq!(
                trimmer.system.value(&target(&catalog, id)),
                Some(start),
                "{id}"
            );
        }
    }

    #[test]
    fn a_crash_between_the_journal_and_the_change_still_reverts_to_the_start() {
        let catalog = catalog();
        let dir = tempfile::tempdir().unwrap();
        let start = Value::Service {
            start: 2,
            delayed: true,
        };
        // The journal says the change was made; the PC was never touched.
        let mut journal = Journal::open(&folders(&dir));
        journal
            .append(Record::Change {
                item: "service.updater".into(),
                action: Action::Apply,
                time: "t".into(),
                before: start.clone(),
                after: start.turned_off(0),
            })
            .unwrap();
        let mut trimmer = Trimmer::new(&catalog, pc(&catalog, true), Journal::open(&folders(&dir)));
        assert!(trimmer.scan().iter().any(|row| row.by_tiddy));
        assert_eq!(
            trimmer.revert("service.updater"),
            Ok(Outcome::NoChange(start.clone()))
        );
        assert_eq!(
            trimmer.system.value(&target(&catalog, "service.updater")),
            Some(start)
        );
        assert!(trimmer.journal.outstanding().is_empty());
    }

    #[test]
    fn an_id_outside_the_catalog_is_refused() {
        let catalog = catalog();
        let dir = tempfile::tempdir().unwrap();
        let mut trimmer = Trimmer::new(&catalog, pc(&catalog, true), Journal::open(&folders(&dir)));
        assert_eq!(
            trimmer.apply("service.winmgmt"),
            Err(Refusal::Unknown("service.winmgmt".into()))
        );
        assert_eq!(
            trimmer.revert("C:\\Windows"),
            Err(Refusal::Unknown("C:\\Windows".into()))
        );
        assert_eq!(trimmer.system.writes, 0);
    }

    #[test]
    fn a_protected_item_is_refused_even_if_the_catalog_names_it() {
        // Built by hand, because the loader would refuse it.
        let mut catalog = catalog();
        catalog.items[3].target = Target::Service {
            name: "Tailscale".into(),
            disable: false,
        };
        let dir = tempfile::tempdir().unwrap();
        let system = FakeSystem {
            elevated: true,
            ..FakeSystem::default()
        }
        .with(
            &catalog.items[3].target,
            Value::Service {
                start: 2,
                delayed: false,
            },
        );
        let mut trimmer = Trimmer::new(&catalog, system, Journal::open(&folders(&dir)));
        assert_eq!(
            trimmer.apply("service.updater"),
            Err(Refusal::Protected("service.updater".into()))
        );
        assert_eq!(trimmer.system.writes, 0);
        assert!(trimmer.journal.records().is_empty());
    }

    #[test]
    fn an_absent_item_and_an_item_already_off_are_left_alone() {
        let catalog = catalog();
        let dir = tempfile::tempdir().unwrap();
        let off = Value::Task { enabled: false };
        let system = pc(&catalog, true).with(&target(&catalog, "task.census"), off.clone());
        let mut trimmer = Trimmer::new(&catalog, system, Journal::open(&folders(&dir)));
        assert_eq!(
            trimmer.apply("service.gone"),
            Err(Refusal::Absent("service.gone".into()))
        );
        assert_eq!(trimmer.apply("task.census"), Ok(Outcome::NoChange(off)));
        // Something Tiddy did not turn off is not Tiddy's to turn back on.
        assert_eq!(
            trimmer.revert("task.census"),
            Err(Refusal::NothingToUndo("task.census".into()))
        );
        assert_eq!(trimmer.system.writes, 0);
        assert!(trimmer.journal.records().is_empty());
    }

    #[test]
    fn without_admin_rights_only_user_items_change_and_only_after_a_restore_point() {
        let catalog = catalog();
        let dir = tempfile::tempdir().unwrap();
        let mut trimmer =
            Trimmer::new(&catalog, pc(&catalog, false), Journal::open(&folders(&dir)));
        // No restore point is on record yet, and this process cannot make one.
        assert_eq!(trimmer.apply("startup.app"), Err(Refusal::NeedsHelper));
        assert_eq!(trimmer.system.writes, 0);
        trimmer
            .journal
            .append(Record::RestorePoint {
                time: "t".into(),
                detail: "made by the helper".into(),
            })
            .unwrap();
        assert!(trimmer.apply("startup.app").is_ok());
        assert!(trimmer.apply("packaged.app").is_ok());
        for id in ["startup.machine", "service.updater", "task.census"] {
            assert_eq!(trimmer.apply(id), Err(Refusal::NeedsHelper), "{id}");
        }
        assert_eq!(trimmer.system.writes, 2);
        assert!(trimmer.revert("startup.app").is_ok());
    }

    #[test]
    fn nothing_changes_when_the_restore_point_cannot_be_made() {
        let catalog = catalog();
        let dir = tempfile::tempdir().unwrap();
        let mut system = pc(&catalog, true);
        system.restore_error = Some("System Protection is off".into());
        let mut trimmer = Trimmer::new(&catalog, system, Journal::open(&folders(&dir)));
        assert_eq!(
            trimmer.apply("service.updater"),
            Err(Refusal::RestorePoint("System Protection is off".into()))
        );
        assert_eq!(trimmer.system.writes, 0);
        assert!(trimmer.journal.records().is_empty());
    }

    #[test]
    fn a_change_windows_refuses_is_not_left_on_record() {
        let catalog = catalog();
        let dir = tempfile::tempdir().unwrap();
        let mut system = pc(&catalog, true);
        system.write_error = Some("Access is denied.".into());
        let mut trimmer = Trimmer::new(&catalog, system, Journal::open(&folders(&dir)));
        assert_eq!(
            trimmer.apply("task.census"),
            Err(Refusal::Failed("Access is denied.".into()))
        );
        assert!(trimmer.journal.outstanding().is_empty());
        assert_eq!(
            trimmer.system.value(&target(&catalog, "task.census")),
            Some(Value::Task { enabled: true })
        );
    }

    #[test]
    fn a_put_back_that_fails_can_be_tried_again() {
        let catalog = catalog();
        let dir = tempfile::tempdir().unwrap();
        let mut trimmer = Trimmer::new(&catalog, pc(&catalog, true), Journal::open(&folders(&dir)));
        for (id, start) in starting(&catalog) {
            trimmer.apply(id).unwrap();
            trimmer.system.write_error = Some("Access is denied.".into());
            assert!(trimmer.revert(id).is_err(), "{id}");
            // The original is still known, here and after a restart.
            assert_eq!(trimmer.journal.original(id), Some(&start), "{id}");
            assert_eq!(
                Journal::open(&folders(&dir)).original(id),
                Some(&start),
                "{id}"
            );
            trimmer.system.write_error = None;
            trimmer.revert(id).unwrap();
            assert_eq!(trimmer.system.value(&target(&catalog, id)), Some(start));
        }
        assert!(trimmer.journal.outstanding().is_empty());
    }

    #[test]
    fn a_second_apply_that_fails_does_not_lose_the_original() {
        let catalog = catalog();
        let dir = tempfile::tempdir().unwrap();
        let mut trimmer = Trimmer::new(&catalog, pc(&catalog, true), Journal::open(&folders(&dir)));
        let service = target(&catalog, "service.updater");
        let start = trimmer.system.value(&service).unwrap();
        trimmer.apply("service.updater").unwrap();
        // The app turned its service on again, and Windows refuses the
        // second change.
        let again = Value::Service {
            start: 2,
            delayed: false,
        };
        trimmer.system = pc(&catalog, true).with(&service, again);
        trimmer.system.write_error = Some("Access is denied.".into());
        assert!(trimmer.apply("service.updater").is_err());
        assert_eq!(trimmer.journal.original("service.updater"), Some(&start));
    }

    #[test]
    fn an_item_that_left_the_pc_does_not_keep_undo_from_finishing() {
        let catalog = catalog();
        let dir = tempfile::tempdir().unwrap();
        let mut trimmer = Trimmer::new(&catalog, pc(&catalog, true), Journal::open(&folders(&dir)));
        for (id, _) in starting(&catalog) {
            trimmer.apply(id).unwrap();
        }
        // The apps are uninstalled.
        trimmer.system.state.clear();
        let results = trimmer.revert_all(None);
        assert_eq!(results.len(), starting(&catalog).len());
        assert!(
            results.iter().all(|(_, result)| result.is_ok()),
            "{results:?}"
        );
        assert!(trimmer.journal.outstanding().is_empty());
        assert!(
            Journal::open(&folders(&dir)).outstanding().is_empty(),
            "nothing is left to undo after a restart either"
        );
        // A startup entry's flag outlives the entry, so it is put back for
        // the day the app is installed again.
        assert_eq!(
            trimmer
                .system
                .value(&target(&catalog, "startup.machine"))
                .map(|value| value.is_on()),
            Some(true)
        );
    }

    #[test]
    fn a_state_that_could_not_be_put_back_is_left_alone() {
        let catalog = catalog();
        let dir = tempfile::tempdir().unwrap();
        let odd = [
            (
                "startup.app",
                Value::Startup {
                    flag: Some(vec![2, 0]),
                },
            ),
            (
                "service.triggered",
                Value::Service {
                    start: 1,
                    delayed: false,
                },
            ),
        ];
        let mut system = pc(&catalog, true);
        for (id, value) in &odd {
            system = system.with(&target(&catalog, id), value.clone());
        }
        let mut trimmer = Trimmer::new(&catalog, system, Journal::open(&folders(&dir)));
        for (id, value) in odd {
            assert!(matches!(trimmer.apply(id), Err(Refusal::Failed(_))), "{id}");
            assert_eq!(trimmer.system.value(&target(&catalog, id)), Some(value));
        }
        assert_eq!(trimmer.system.writes, 0);
        assert!(trimmer.journal.records().is_empty());
    }

    #[test]
    fn undo_works_for_one_item_one_tier_and_everything() {
        let catalog = catalog();
        let dir = tempfile::tempdir().unwrap();
        let mut trimmer = Trimmer::new(&catalog, pc(&catalog, true), Journal::open(&folders(&dir)));
        for id in [
            "startup.app",
            "service.updater",
            "task.census",
            "service.deep",
        ] {
            trimmer.apply(id).unwrap();
        }
        let on = |trimmer: &Trimmer<FakeSystem>, id: &str| {
            trimmer.system.value(&target(&catalog, id)).unwrap().is_on()
        };

        // One item.
        trimmer.revert("task.census").unwrap();
        assert!(on(&trimmer, "task.census"));
        assert!(!on(&trimmer, "startup.app"));

        // One tier: the Deep item comes back, the Safe ones stay off.
        let results = trimmer.revert_all(Some(Tier::Deep));
        assert_eq!(results.len(), 1);
        assert!(on(&trimmer, "service.deep"));
        assert!(!on(&trimmer, "service.updater"));

        // Everything, latest change first.
        let results = trimmer.revert_all(None);
        let ids: Vec<&str> = results.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(ids, ["service.updater", "startup.app"]);
        for (id, start) in starting(&catalog) {
            assert_eq!(
                trimmer.system.value(&target(&catalog, id)),
                Some(start),
                "{id}"
            );
        }
        assert!(trimmer.revert_all(None).is_empty());
    }

    #[test]
    fn a_journal_value_of_the_wrong_kind_is_never_written() {
        let catalog = catalog();
        let dir = tempfile::tempdir().unwrap();
        let mut journal = Journal::open(&folders(&dir));
        // Someone edited the journal to make the helper write nonsense.
        journal
            .append(Record::Change {
                item: "service.updater".into(),
                action: Action::Apply,
                time: "t".into(),
                before: Value::Service {
                    start: 0,
                    delayed: false,
                },
                after: Value::Service {
                    start: 3,
                    delayed: false,
                },
            })
            .unwrap();
        journal
            .append(Record::Change {
                item: "task.census".into(),
                action: Action::Apply,
                time: "t".into(),
                before: Value::Packaged { state: 2 },
                after: Value::Task { enabled: false },
            })
            .unwrap();
        let mut trimmer = Trimmer::new(&catalog, pc(&catalog, true), journal);
        assert!(matches!(
            trimmer.revert("service.updater"),
            Err(Refusal::Failed(_))
        ));
        assert!(matches!(
            trimmer.revert("task.census"),
            Err(Refusal::Failed(_))
        ));
        assert_eq!(trimmer.system.writes, 0);
    }

    fn applied(item: &str, before: Value) -> Record {
        Record::Change {
            item: item.into(),
            action: Action::Apply,
            time: "t".into(),
            after: before.turned_off(0),
            before,
        }
    }

    #[test]
    fn with_admin_rights_only_the_trimmers_own_record_is_trusted() {
        let catalog = Catalog::shipped();
        let telemetry = target(&catalog, "setting.telemetry");
        let machine = |data| {
            FakeSystem {
                elevated: true,
                ..FakeSystem::default()
            }
            .with(&telemetry, Value::Setting { data })
        };
        // Any program can write this line and then ask for a revert.
        let own = tempfile::tempdir().unwrap();
        let protected = tempfile::tempdir().unwrap();
        let forged = Value::Setting {
            data: Some(0xDEAD_BEEF),
        };
        Journal::open(&folders(&own))
            .append(applied("setting.telemetry", forged))
            .unwrap();
        let journal = || Journal::with_protected(&folders(&own), protected.path(), true);
        let mut trimmer = Trimmer::new(&catalog, machine(Some(0)), journal());
        assert!(matches!(
            trimmer.revert("setting.telemetry"),
            Err(Refusal::Failed(_))
        ));
        assert_eq!(trimmer.system.writes, 0);

        // The value the trimmer itself read goes back, whatever it was and
        // whatever the owner's copy says.
        let odd = Value::Setting { data: Some(77) };
        let mut trimmer = Trimmer::new(&catalog, machine(Some(77)), journal());
        trimmer.apply("setting.telemetry").unwrap();
        let mut trimmer = Trimmer::new(&catalog, trimmer.system, journal());
        trimmer.revert("setting.telemetry").unwrap();
        assert_eq!(trimmer.system.value(&telemetry), Some(odd));
        assert!(trimmer.journal.outstanding().is_empty());
    }

    #[test]
    fn turning_an_item_off_again_keeps_what_an_older_version_recorded() {
        let catalog = Catalog::shipped();
        let telemetry = target(&catalog, "setting.telemetry");
        let (own, protected) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let first = Value::Setting { data: Some(3) };
        Journal::open(&folders(&own))
            .append(applied("setting.telemetry", first.clone()))
            .unwrap();
        // Something else turned it on again, a little differently.
        let system = FakeSystem {
            elevated: true,
            ..FakeSystem::default()
        }
        .with(&telemetry, Value::Setting { data: Some(1) });
        let journal = || Journal::with_protected(&folders(&own), protected.path(), true);
        let mut trimmer = Trimmer::new(&catalog, system, journal());
        trimmer.apply("setting.telemetry").unwrap();
        let mut trimmer = Trimmer::new(&catalog, trimmer.system, journal());
        trimmer.revert("setting.telemetry").unwrap();
        assert_eq!(trimmer.system.value(&telemetry), Some(first));
    }

    #[test]
    fn what_an_older_version_turned_off_can_still_be_put_back() {
        let catalog = catalog();
        let own = tempfile::tempdir().unwrap();
        let protected = tempfile::tempdir().unwrap();
        // The older version kept everything in the owner's folder.
        let mut trimmer = Trimmer::new(&catalog, pc(&catalog, true), Journal::open(&folders(&own)));
        for (id, _) in starting(&catalog) {
            trimmer.apply(id).unwrap();
        }
        let before = std::fs::read(own.path().join(journal::FILE)).unwrap();
        let journal = Journal::with_protected(&folders(&own), protected.path(), true);
        let mut trimmer = Trimmer::new(&catalog, trimmer.system, journal);
        assert!(trimmer.revert_all(None).iter().all(|(_, r)| r.is_ok()));
        for (id, start) in starting(&catalog) {
            assert_eq!(trimmer.system.value(&target(&catalog, id)), Some(start));
        }
        // The helper leaves the owner's folder alone, and the launcher sees
        // from the two together that nothing is left to undo.
        assert_eq!(
            std::fs::read(own.path().join(journal::FILE)).unwrap(),
            before
        );
        let seen = Journal::with_protected(&folders(&own), protected.path(), false);
        assert!(seen.outstanding().is_empty());
    }

    #[test]
    fn a_forged_restore_point_does_not_stand_in_for_one() {
        let catalog = catalog();
        let own = tempfile::tempdir().unwrap();
        let protected = tempfile::tempdir().unwrap();
        Journal::open(&folders(&own))
            .append(Record::RestorePoint {
                time: "t".into(),
                detail: "forged".into(),
            })
            .unwrap();
        for _ in 0..2 {
            let journal = Journal::with_protected(&folders(&own), protected.path(), true);
            let mut trimmer = Trimmer::new(&catalog, pc(&catalog, true), journal);
            trimmer.apply("service.updater").unwrap();
            trimmer.revert("service.updater").unwrap();
        }
        let journal = Journal::with_protected(&folders(&own), protected.path(), true);
        let made = journal
            .records()
            .iter()
            .filter(
                |record| matches!(record, Record::RestorePoint { detail, .. } if detail == "made"),
            )
            .count();
        assert_eq!(made, 1);
    }

    #[test]
    fn a_dry_run_says_what_would_change_and_changes_nothing() {
        let catalog = catalog();
        let dir = tempfile::tempdir().unwrap();
        let system = pc(&catalog, false).with(
            &target(&catalog, "task.census"),
            Value::Task { enabled: false },
        );
        let trimmer = Trimmer::new(&catalog, system, Journal::open(&folders(&dir)));
        let ids: Vec<String> = ["service.updater", "task.census", "service.gone", "nope"]
            .iter()
            .map(|id| (*id).to_owned())
            .collect();
        let steps = trimmer.plan(&ids);
        assert_eq!(
            steps[0].line(),
            "WOULD CHANGE  service.updater  (Updater): Automatic (delayed) -> Manual  [admin helper]"
        );
        assert_eq!(steps[1].change, Ok(None));
        assert_eq!(steps[2].change, Err(Refusal::Absent("service.gone".into())));
        assert_eq!(steps[3].change, Err(Refusal::Unknown("nope".into())));
        assert_eq!(trimmer.system.writes, 0);
        assert!(trimmer.journal.records().is_empty());
        // Unused in this test, but part of the catalog the others rely on.
        let _ = (Hive::User, StartupList::Run);
    }
}
