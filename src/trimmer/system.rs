//! What the trimmer needs from the PC: read an item's state, write one,
//! and make a restore point. The real PC is in `windows.rs`; tests use
//! `FakeSystem`.

use super::catalog::Target;
use super::value::Value;

/// The PC, as far as the trimmer is concerned.
pub trait System {
    /// The state of `target`, or `None` if it is not on this PC.
    fn read(&self, target: &Target) -> Result<Option<Value>, String>;
    /// Puts `target` into the state `value`.
    fn write(&mut self, target: &Target, value: &Value) -> Result<(), String>;
    /// Whether this process has admin rights.
    fn elevated(&self) -> bool;
    /// The present time as Windows counts it: 100-nanosecond steps since
    /// 1601.
    fn filetime(&self) -> u64;
    /// Makes a System Restore point. Returns a line saying what happened.
    fn create_restore_point(&mut self) -> Result<String, String>;
}

/// A pretend PC for tests.
#[cfg(test)]
pub mod fake {
    use std::collections::HashMap;

    use super::*;

    #[derive(Debug, Default)]
    pub struct FakeSystem {
        pub state: HashMap<String, Value>,
        pub elevated: bool,
        /// When set, writes fail with this message and change nothing.
        pub write_error: Option<String>,
        /// When set, making a restore point fails with this message.
        pub restore_error: Option<String>,
        pub restore_points: u32,
        pub writes: u32,
    }

    impl FakeSystem {
        pub fn with(mut self, target: &Target, value: Value) -> Self {
            self.state.insert(target.key().to_owned(), value);
            self
        }

        pub fn value(&self, target: &Target) -> Option<Value> {
            self.state.get(target.key()).cloned()
        }
    }

    impl System for FakeSystem {
        fn read(&self, target: &Target) -> Result<Option<Value>, String> {
            Ok(self.value(target))
        }

        fn write(&mut self, target: &Target, value: &Value) -> Result<(), String> {
            if let Some(error) = &self.write_error {
                return Err(error.clone());
            }
            self.writes += 1;
            self.state.insert(target.key().to_owned(), value.clone());
            Ok(())
        }

        fn elevated(&self) -> bool {
            self.elevated
        }

        fn filetime(&self) -> u64 {
            0x01DD_06B9_74AA_5106
        }

        fn create_restore_point(&mut self) -> Result<String, String> {
            match &self.restore_error {
                Some(error) => Err(error.clone()),
                None => {
                    self.restore_points += 1;
                    Ok("made".to_owned())
                }
            }
        }
    }
}
