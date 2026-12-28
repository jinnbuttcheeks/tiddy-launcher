//! The volume of the default sound output, through Windows' Core Audio.
//! Every call opens the output, does one thing and lets it go again, so
//! nothing is held or watched. It may take a few milliseconds: call it from
//! a thread of its own.

use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{IMMDeviceEnumerator, MMDeviceEnumerator, eMultimedia, eRender};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};

/// What to do to the volume.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// To this many percent.
    To(u8),
    /// By this many percent, up or down.
    By(i8),
    /// Off if it is on, on if it is off.
    Mute,
}

/// The output's state after a change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Level {
    pub percent: u8,
    pub muted: bool,
}

impl Level {
    /// The state in a few words.
    pub fn describe(self) -> String {
        if self.muted {
            "Sound is off".to_owned()
        } else {
            format!("Volume {}%", self.percent)
        }
    }

    /// The state `change` leads to. Choosing a volume turns the sound on.
    fn after(self, change: Change) -> Self {
        match change {
            Change::To(percent) => Self { percent: percent.min(100), muted: false },
            Change::By(step) => Self {
                percent: (i16::from(self.percent) + i16::from(step)).clamp(0, 100) as u8,
                muted: false,
            },
            Change::Mute => Self { muted: !self.muted, ..self },
        }
    }
}

/// Makes `change` to the default output and returns its new state.
pub fn change(change: Change) -> Result<Level, String> {
    with_output(|output| {
        // SAFETY: calls on a live interface with plain values and no event
        // context.
        unsafe {
            let new = read(output)?.after(change);
            if change != Change::Mute {
                output.SetMasterVolumeLevelScalar(f32::from(new.percent) / 100.0, std::ptr::null())?;
            }
            output.SetMute(new.muted, std::ptr::null())?;
            read(output)
        }
    })
}

/// The default output's volume now.
pub fn level() -> Result<Level, String> {
    with_output(read)
}

fn read(output: &IAudioEndpointVolume) -> windows::core::Result<Level> {
    // SAFETY: calls on a live interface that only return values.
    unsafe {
        Ok(Level {
            percent: (output.GetMasterVolumeLevelScalar()? * 100.0).round() as u8,
            muted: output.GetMute()?.as_bool(),
        })
    }
}

fn with_output<T>(
    work: impl FnOnce(&IAudioEndpointVolume) -> windows::core::Result<T>,
) -> Result<T, String> {
    // SAFETY: COM is started for this thread and, if that worked, ended after
    // every interface made here has been let go.
    unsafe {
        let started = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let result = (|| {
            let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let device = devices.GetDefaultAudioEndpoint(eRender, eMultimedia)?;
            let output: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
            work(&output)
        })();
        if started {
            CoUninitialize();
        }
        result.map_err(|error| format!("The volume could not be changed: {}", error.message()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_stays_between_silence_and_full_volume() {
        let at = |percent, muted| Level { percent, muted };
        assert_eq!(at(50, false).after(Change::To(40)), at(40, false));
        assert_eq!(at(50, true).after(Change::To(140)), at(100, false));
        assert_eq!(at(95, false).after(Change::By(10)), at(100, false));
        assert_eq!(at(5, false).after(Change::By(-10)), at(0, false));
        assert_eq!(at(50, false).after(Change::Mute), at(50, true));
        assert_eq!(at(50, true).after(Change::Mute), at(50, false));
    }

    /// Changes this PC's volume by one percent for a moment and puts it back.
    #[test]
    #[ignore = "changes the volume of the PC it runs on"]
    fn the_volume_of_this_pc_can_be_changed_and_put_back() {
        let before = level().unwrap();
        let other = if before.percent > 0 { before.percent - 1 } else { 1 };
        let changed = change(Change::To(other));
        let back = change(Change::To(before.percent));
        if before.muted {
            change(Change::Mute).unwrap();
        }
        assert_eq!(changed.unwrap().percent, other);
        assert_eq!(back.unwrap().percent, before.percent);
        assert_eq!(level().unwrap(), before);
    }
}
