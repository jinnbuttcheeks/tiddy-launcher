//! Changing the sound for a game and putting it back.
//!
//! What a setting was is written to disk before the setting is changed, so
//! that a crash or a power cut cannot lose it: whatever is still on record
//! when Tiddy starts is put back then. A setting that no longer has the
//! value Tiddy gave it was changed by the owner since, and is left alone.

use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::{Output, Quieter};
use crate::store;

/// The file that holds what has to be put back.
const FILE: &str = "profile-undo.json";

/// How far apart two volumes may be and still count as the same.
const SAME: f32 = 0.006;

/// The uses Windows keeps a default output for: ordinary sound, music and
/// films, and calls.
pub const ROLES: usize = 3;

/// One app's volume on one output.
#[derive(Debug, Clone, PartialEq)]
pub struct AppVolume {
    /// The output's identifier.
    pub device: String,
    /// The identifier Windows keeps the app's volume under.
    pub session: String,
    /// The program's file name, in lower case.
    pub program: String,
    /// From 0 to 1.
    pub volume: f32,
}

/// The sound settings of this PC, as far as profiles change them.
pub trait Sound {
    /// The outputs that are plugged in and on.
    fn outputs(&mut self) -> Result<Vec<Output>, String>;
    /// The default output's identifier for each use.
    fn defaults(&mut self) -> Result<[String; ROLES], String>;
    fn set_default(&mut self, role: usize, output: &str) -> Result<(), String>;
    /// The volume of every app that has sound open, on every output.
    fn volumes(&mut self) -> Result<Vec<AppVolume>, String>;
    fn set_volume(&mut self, device: &str, session: &str, volume: f32) -> Result<(), String>;
}

/// The default output for one use, before and after.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct OutputChange {
    role: usize,
    before: String,
    set: String,
}

/// One app's volume on one output, before and after.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct VolumeChange {
    device: String,
    session: String,
    before: f32,
    set: f32,
}

/// What has been changed and not put back yet.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Undo {
    outputs: Vec<OutputChange>,
    volumes: Vec<VolumeChange>,
    /// When something could first not be put back, as a Unix time: an
    /// output that is unplugged, or an app that has no sound open.
    waiting_since: Option<u64>,
}

/// How long Tiddy waits for those to come back, in seconds. An app that was
/// taken off the PC never does.
const LONGEST_WAIT: u64 = 14 * 24 * 60 * 60;

/// How long it waits for an output, which the owner may have done without
/// since: it is not to change days later.
const OUTPUT_WAIT: u64 = 10 * 60;

impl Undo {
    pub fn load(data_dir: &Path) -> Self {
        store::load(data_dir, FILE)
    }

    pub fn is_empty(&self) -> bool {
        self.outputs.is_empty() && self.volumes.is_empty()
    }

    fn save(&self, data_dir: &Path) -> Result<(), String> {
        let saved = if self.is_empty() {
            match std::fs::remove_file(data_dir.join(FILE)) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
                _ => Ok(()),
            }
        } else {
            store::save(data_dir, FILE, self)
        };
        saved.map_err(|error| format!("The old sound settings could not be saved: {error}"))
    }

    /// Makes `want` the output for every use. Nothing is changed unless
    /// what it was is safely on disk.
    pub fn use_output(
        &mut self,
        sound: &mut dyn Sound,
        data_dir: &Path,
        want: &Output,
    ) -> Result<(), String> {
        if !sound.outputs()?.iter().any(|output| output.id == want.id) {
            return Err(format!("{} is not connected, so the sound stayed where it was", want.name));
        }
        let changes: Vec<OutputChange> = sound
            .defaults()?
            .into_iter()
            .enumerate()
            .filter(|(_, before)| *before != want.id)
            .map(|(role, before)| {
                // One Tiddy chose earlier and could not put back is not what
                // the owner had: that is still on record.
                let earlier = self.outputs.iter().find(|old| old.role == role && old.set == before);
                let before = earlier.map_or(before, |old| old.before.clone());
                OutputChange { role, before, set: want.id.clone() }
            })
            .collect();
        if changes.is_empty() {
            return Ok(());
        }
        self.outputs.retain(|old| changes.iter().all(|new| new.role != old.role));
        self.outputs.extend(changes.iter().cloned());
        self.waiting_since = None;
        if let Err(error) = self.save(data_dir) {
            self.outputs.retain(|change| !changes.contains(change));
            return Err(error);
        }
        for change in &changes {
            sound.set_default(change.role, &change.set)?;
        }
        Ok(())
    }

    /// Turns `app` down wherever it has sound open and is louder than
    /// asked for. Returns whether it had sound open at all.
    pub fn turn_down(
        &mut self,
        sound: &mut dyn Sound,
        data_dir: &Path,
        app: &Quieter,
    ) -> Result<bool, String> {
        let set = f32::from(app.percent.min(100)) / 100.0;
        let open: Vec<AppVolume> = sound
            .volumes()?
            .into_iter()
            .filter(|open| open.program == app.program)
            .collect();
        let mut changes: Vec<VolumeChange> = Vec::new();
        for louder in open.iter().filter(|open| open.volume > set + SAME) {
            let known = |change: &VolumeChange| {
                change.device == louder.device && change.session == louder.session
            };
            // One already turned down and louder again was turned up by the
            // owner, who has the last word.
            if !self.volumes.iter().any(known) && !changes.iter().any(known) {
                changes.push(VolumeChange {
                    device: louder.device.clone(),
                    session: louder.session.clone(),
                    before: louder.volume,
                    set,
                });
            }
        }
        if !changes.is_empty() {
            let kept = self.volumes.len();
            self.volumes.extend(changes.iter().cloned());
            self.waiting_since = None;
            if let Err(error) = self.save(data_dir) {
                self.volumes.truncate(kept);
                return Err(error);
            }
            for change in &changes {
                sound.set_volume(&change.device, &change.session, change.set)?;
            }
        }
        Ok(!open.is_empty())
    }

    /// Puts back whatever still has the value Tiddy gave it. The volume of
    /// an app that has no sound open now cannot be reached, nor can an
    /// output that is unplugged be chosen, so those stay on record for a
    /// later try.
    pub fn put_back(&mut self, sound: &mut dyn Sound, data_dir: &Path) -> Result<(), String> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        self.put_back_at(sound, data_dir, now)
    }

    fn put_back_at(&mut self, sound: &mut dyn Sound, data_dir: &Path, time: u64) -> Result<(), String> {
        if self.is_empty() {
            return Ok(());
        }
        let before = self.clone();
        let mut failed = None;
        if self.waiting_since.is_some_and(|since| time.saturating_sub(since) > OUTPUT_WAIT) {
            self.outputs.clear();
        }
        if !self.outputs.is_empty() {
            match (sound.defaults(), sound.outputs()) {
                (Ok(now), Ok(present)) => self.outputs.retain(|change| {
                    let ours = now.get(change.role) == Some(&change.set);
                    // The owner, or Windows, chose another since.
                    if !ours {
                        return false;
                    }
                    // One that is unplugged cannot be chosen. It may be
                    // back in a moment: the sound of a monitor goes while
                    // its resolution changes.
                    if !present.iter().any(|output| output.id == change.before) {
                        return true;
                    }
                    match sound.set_default(change.role, &change.before) {
                        Ok(()) => false,
                        Err(error) => {
                            failed = Some(error);
                            true
                        }
                    }
                }),
                (Err(error), _) | (_, Err(error)) => failed = Some(error),
            }
        }
        if !self.volumes.is_empty() {
            match sound.volumes() {
                Ok(open) => self.volumes.retain(|change| {
                    let mut found = false;
                    let mut kept = false;
                    for now in open.iter().filter(|now| {
                        now.device == change.device && now.session == change.session
                    }) {
                        found = true;
                        if (now.volume - change.set).abs() <= SAME
                            && let Err(error) =
                                sound.set_volume(&change.device, &change.session, change.before)
                        {
                            failed = Some(error);
                            kept = true;
                        }
                    }
                    !found || kept
                }),
                Err(error) => failed = Some(error),
            }
        }
        if self.is_empty() {
            self.waiting_since = None;
        } else if time.saturating_sub(*self.waiting_since.get_or_insert(time)) > LONGEST_WAIT {
            *self = Self::default();
        }
        if *self != before {
            self.save(data_dir)?;
        }
        failed.map_or(Ok(()), Err)
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A PC with a headset and speakers, for tests.
    #[derive(Debug, Clone)]
    pub struct FakeSound {
        pub outputs: Vec<Output>,
        pub defaults: [String; ROLES],
        pub volumes: Vec<AppVolume>,
        pub changes: usize,
        pub fails: bool,
    }

    pub fn output(id: &str) -> Output {
        Output { id: id.into(), name: format!("The {id}") }
    }

    pub fn volume(device: &str, program: &str, volume: f32) -> AppVolume {
        AppVolume {
            device: device.into(),
            session: format!("{device}|{program}"),
            program: program.into(),
            volume,
        }
    }

    impl Default for FakeSound {
        fn default() -> Self {
            Self {
                outputs: vec![output("speakers"), output("headset")],
                defaults: ["speakers".into(), "speakers".into(), "headset".into()],
                volumes: vec![volume("speakers", "discord.exe", 0.9), volume("speakers", "brave.exe", 1.0)],
                changes: 0,
                fails: false,
            }
        }
    }

    impl Sound for FakeSound {
        fn outputs(&mut self) -> Result<Vec<Output>, String> {
            Ok(self.outputs.clone())
        }
        fn defaults(&mut self) -> Result<[String; ROLES], String> {
            Ok(self.defaults.clone())
        }
        fn set_default(&mut self, role: usize, output: &str) -> Result<(), String> {
            if self.fails {
                return Err("no".into());
            }
            self.changes += 1;
            self.defaults[role] = output.into();
            Ok(())
        }
        fn volumes(&mut self) -> Result<Vec<AppVolume>, String> {
            Ok(self.volumes.clone())
        }
        fn set_volume(&mut self, device: &str, session: &str, volume: f32) -> Result<(), String> {
            if self.fails {
                return Err("no".into());
            }
            self.changes += 1;
            for open in &mut self.volumes {
                if open.device == device && open.session == session {
                    open.volume = volume;
                }
            }
            Ok(())
        }
    }

    pub fn discord(percent: u8) -> Quieter {
        Quieter { program: "discord.exe".into(), percent }
    }

    #[test]
    fn everything_goes_back_even_after_a_crash() {
        let dir = tempfile::tempdir().unwrap();
        let mut pc = FakeSound::default();
        let before = (pc.defaults.clone(), pc.volumes.clone());
        let mut undo = Undo::default();
        undo.use_output(&mut pc, dir.path(), &output("headset")).unwrap();
        assert!(undo.turn_down(&mut pc, dir.path(), &discord(45)).unwrap());
        assert!(pc.defaults.iter().all(|output| output == "headset"));
        assert_eq!(pc.volumes[0].volume, 0.45);
        assert_eq!(pc.volumes[1].volume, 1.0);
        // The program ends here; a new one starts from the file.
        let mut undo = Undo::load(dir.path());
        undo.put_back(&mut pc, dir.path()).unwrap();
        assert_eq!((pc.defaults, pc.volumes), before);
        assert!(undo.is_empty());
        assert!(!dir.path().join(FILE).exists());
    }

    #[test]
    fn what_the_owner_changed_during_the_game_stays() {
        let dir = tempfile::tempdir().unwrap();
        let mut pc = FakeSound::default();
        let mut undo = Undo::default();
        undo.use_output(&mut pc, dir.path(), &output("headset")).unwrap();
        undo.turn_down(&mut pc, dir.path(), &discord(45)).unwrap();
        pc.outputs.push(output("monitor"));
        pc.defaults[0] = "monitor".into();
        pc.volumes[0].volume = 0.7;
        // A later look does not turn it down again.
        undo.turn_down(&mut pc, dir.path(), &discord(45)).unwrap();
        assert_eq!(pc.volumes[0].volume, 0.7);
        undo.put_back(&mut pc, dir.path()).unwrap();
        assert_eq!(pc.defaults, ["monitor", "speakers", "headset"]);
        assert_eq!(pc.volumes[0].volume, 0.7);
        assert!(undo.is_empty());
    }

    #[test]
    fn an_app_that_closed_gets_its_volume_back_when_it_opens_again() {
        let dir = tempfile::tempdir().unwrap();
        let mut pc = FakeSound::default();
        let mut undo = Undo::default();
        undo.turn_down(&mut pc, dir.path(), &discord(45)).unwrap();
        let closed = pc.volumes.remove(0);
        undo.put_back(&mut pc, dir.path()).unwrap();
        assert!(!undo.is_empty());
        assert_eq!(Undo::load(dir.path()), undo);
        pc.volumes.push(closed);
        undo.put_back(&mut pc, dir.path()).unwrap();
        assert_eq!(pc.volumes[1].volume, 0.9);
        assert!(undo.is_empty());
    }

    #[test]
    fn nothing_is_changed_when_there_is_nothing_to_do() {
        let dir = tempfile::tempdir().unwrap();
        let mut pc = FakeSound::default();
        let mut undo = Undo::default();
        // Quieter already, not open, and not plugged in.
        assert!(undo.turn_down(&mut pc, dir.path(), &discord(95)).unwrap());
        let other = Quieter { program: "spotify.exe".into(), percent: 10 };
        assert!(!undo.turn_down(&mut pc, dir.path(), &other).unwrap());
        assert!(undo.use_output(&mut pc, dir.path(), &output("earbuds")).is_err());
        assert_eq!(pc.changes, 0);
        assert!(undo.is_empty());
    }

    #[test]
    fn nothing_is_changed_unless_the_old_value_is_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        // A file where the folder should be: nothing can be saved there.
        let blocked = dir.path().join("file");
        std::fs::write(&blocked, "x").unwrap();
        let mut pc = FakeSound::default();
        let mut undo = Undo::default();
        assert!(undo.use_output(&mut pc, &blocked, &output("headset")).is_err());
        assert!(undo.turn_down(&mut pc, &blocked, &discord(45)).is_err());
        assert_eq!(pc.changes, 0);
        assert!(undo.is_empty());
    }

    #[test]
    fn what_could_not_be_put_back_stays_on_record() {
        let dir = tempfile::tempdir().unwrap();
        let mut pc = FakeSound::default();
        let mut undo = Undo::default();
        undo.use_output(&mut pc, dir.path(), &output("headset")).unwrap();
        undo.turn_down(&mut pc, dir.path(), &discord(45)).unwrap();
        pc.fails = true;
        assert!(undo.put_back(&mut pc, dir.path()).is_err());
        pc.fails = false;
        undo.put_back(&mut pc, dir.path()).unwrap();
        assert_eq!(pc.defaults, FakeSound::default().defaults);
        assert_eq!(pc.volumes, FakeSound::default().volumes);
    }

    #[test]
    fn an_output_unplugged_during_the_game_is_not_asked_for() {
        let dir = tempfile::tempdir().unwrap();
        let mut pc = FakeSound::default();
        let mut undo = Undo::default();
        undo.use_output(&mut pc, dir.path(), &output("headset")).unwrap();
        pc.outputs.remove(0);
        let changes = pc.changes;
        undo.put_back(&mut pc, dir.path()).unwrap();
        assert_eq!(pc.changes, changes);
        // It is chosen again once it is back, by a later Tiddy too.
        let mut undo = Undo::load(dir.path());
        pc.outputs.insert(0, output("speakers"));
        undo.put_back(&mut pc, dir.path()).unwrap();
        assert_eq!(pc.defaults, FakeSound::default().defaults);
        assert!(undo.is_empty());
    }

    #[test]
    fn an_output_that_comes_back_much_later_changes_nothing() {
        for (later, expected) in [(OUTPUT_WAIT, "speakers"), (OUTPUT_WAIT + 1, "headset")] {
            let dir = tempfile::tempdir().unwrap();
            let mut pc = FakeSound::default();
            let mut undo = Undo::default();
            undo.use_output(&mut pc, dir.path(), &output("headset")).unwrap();
            let speakers = pc.outputs.remove(0);
            undo.put_back_at(&mut pc, dir.path(), 1000).unwrap();
            pc.outputs.push(speakers);
            undo.put_back_at(&mut pc, dir.path(), 1000 + later).unwrap();
            assert_eq!(pc.defaults[0], expected);
            assert!(undo.is_empty());
        }
    }

    #[test]
    fn what_never_comes_back_is_forgotten_in_the_end() {
        let dir = tempfile::tempdir().unwrap();
        let mut pc = FakeSound::default();
        let mut undo = Undo::default();
        undo.use_output(&mut pc, dir.path(), &output("headset")).unwrap();
        undo.turn_down(&mut pc, dir.path(), &discord(45)).unwrap();
        pc.outputs.remove(0);
        pc.volumes.clear();
        undo.put_back_at(&mut pc, dir.path(), 1000).unwrap();
        undo.put_back_at(&mut pc, dir.path(), 1000 + LONGEST_WAIT).unwrap();
        assert!(!undo.is_empty());
        undo.put_back_at(&mut pc, dir.path(), 1001 + LONGEST_WAIT).unwrap();
        assert!(undo.is_empty() && !dir.path().join(FILE).exists());
    }
}
