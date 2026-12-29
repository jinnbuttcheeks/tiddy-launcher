//! The volume of the default sound output, which output that is, and the
//! volume of single apps, through Windows' Core Audio. Every call opens
//! what it needs, does one thing and lets it go again, so nothing is held
//! or watched. It may take a few milliseconds: call it from a thread of its
//! own.

use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    AudioSessionStateExpired, DEVICE_STATE_ACTIVE, EDataFlow, ERole, IAudioSessionControl2, IAudioSessionManager2, IMMDevice,
    IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator, eCapture, eCommunications,
    eConsole, eMultimedia, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize, STGM_READ,
};
use windows::core::{GUID, HRESULT, HSTRING, IUnknown, Interface, PCWSTR, PWSTR};

use crate::profiles::Output;
use crate::profiles::undo::{AppVolume, ROLES};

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
    pub fn after(self, change: Change) -> Self {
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
    with_end(eRender, eMultimedia, work)
        .map_err(|error| format!("The volume could not be changed: {error}"))
}

/// Calls `work` for the volume of the default output or microphone.
fn with_end<T>(
    flow: EDataFlow,
    role: ERole,
    work: impl FnOnce(&IAudioEndpointVolume) -> windows::core::Result<T>,
) -> Result<T, String> {
    // SAFETY: calls on live interfaces with plain values.
    with_devices(|devices| unsafe {
        let device = devices.GetDefaultAudioEndpoint(flow, role)?;
        let end: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
        work(&end)
    })
}

/// Sets the volume and whether it is off. A volume that already reads as
/// the one asked for is left alone, so that muting does not round it.
fn put(end: &IAudioEndpointVolume, to: Level) -> windows::core::Result<()> {
    // SAFETY: calls on a live interface with plain values and no event
    // context.
    unsafe {
        let now = read(end)?;
        if now.percent != to.percent {
            end.SetMasterVolumeLevelScalar(f32::from(to.percent.min(100)) / 100.0, std::ptr::null())?;
        }
        if now.muted != to.muted {
            end.SetMute(to.muted, std::ptr::null())?;
        }
    }
    Ok(())
}

/// Sets the default output's volume.
pub fn set_level(to: Level) -> Result<(), String> {
    with_output(|output| put(output, to))
}

/// The default microphone's volume.
pub fn microphone() -> Result<Level, String> {
    with_end(eCapture, eConsole, read)
}

/// Sets the default microphone's volume.
pub fn set_microphone(to: Level) -> Result<(), String> {
    with_end(eCapture, eConsole, |microphone| put(microphone, to))
        .map_err(|error| format!("The microphone could not be changed: {error}"))
}

/// Every program that has sound open, by name, with its volume. One that
/// has it open more than once counts once, as loud as its loudest.
pub fn programs() -> Result<Vec<(String, Level)>, String> {
    let mut answers = Vec::new();
    each_program(|program, _, volume| {
        answers.push((program.to_owned(), read_app(volume)));
        Ok(())
    })?;
    Ok(loudest(answers))
}

/// Each program once, as loud as its loudest sound, by name. Sound that
/// ended while it was looked at gives no answer, and hides no other.
fn loudest(answers: Vec<(String, windows::core::Result<Level>)>) -> Vec<(String, Level)> {
    let mut found: Vec<(String, Level)> = Vec::new();
    for (program, level) in answers {
        let Ok(level) = level else { continue };
        match found.iter_mut().find(|(name, _)| *name == program) {
            Some((_, known)) => {
                known.percent = known.percent.max(level.percent);
                known.muted &= level.muted;
            }
            None => found.push((program, level)),
        }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
}

/// The processes of `program` that have sound open.
pub fn processes_of(program: &str) -> Result<Vec<u32>, String> {
    let mut found = Vec::new();
    each_program(|name, process, _| {
        if name == program && !found.contains(&process) {
            found.push(process);
        }
        Ok(())
    })?;
    Ok(found)
}

/// Sets the volume of `program` wherever it has sound open.
pub fn set_program(program: &str, to: Level) -> Result<(), String> {
    let mut answers = Vec::new();
    each_program(|name, _, volume| {
        if name == program {
            answers.push(put_app(volume, to));
        }
        Ok(())
    })
    .and_then(|()| settled(answers))
    .map_err(|error| format!("The app's volume could not be changed: {error}"))?
    .then_some(())
    .ok_or_else(|| "That app has no sound open any more".to_owned())
}

/// Whether there was anything to change. It failed only if nothing took the
/// change: sound that ended meanwhile must not speak for the rest.
fn settled(answers: Vec<windows::core::Result<()>>) -> Result<bool, String> {
    if answers.iter().any(Result::is_ok) {
        return Ok(true);
    }
    match answers.into_iter().find_map(Result::err) {
        Some(error) => Err(error.message()),
        None => Ok(false),
    }
}

fn put_app(volume: &ISimpleAudioVolume, to: Level) -> windows::core::Result<()> {
    let now = read_app(volume)?;
    // SAFETY: calls on a live interface with plain values and no event
    // context.
    unsafe {
        if now.percent != to.percent {
            volume.SetMasterVolume(f32::from(to.percent.min(100)) / 100.0, std::ptr::null())?;
        }
        if now.muted != to.muted {
            volume.SetMute(to.muted, std::ptr::null())?;
        }
    }
    Ok(())
}

fn read_app(volume: &ISimpleAudioVolume) -> windows::core::Result<Level> {
    // SAFETY: calls on a live interface that only return values.
    unsafe {
        Ok(Level {
            percent: (volume.GetMasterVolume()? * 100.0).round() as u8,
            muted: volume.GetMute()?.as_bool(),
        })
    }
}

/// Calls `work` for every sound a program has open, with the program's file
/// name and its process. Windows' own sounds and Tiddy itself are passed
/// over.
fn each_program(
    mut work: impl FnMut(&str, u32, &ISimpleAudioVolume) -> windows::core::Result<()>,
) -> Result<(), String> {
    each_session(|_, _, control, volume| match program_with(control) {
        Some((program, process)) => work(&program, process, volume),
        None => Ok(()),
    })
}

/// The program that has this sound open, by its file name, and its process.
/// `None` for Windows' own sounds, for Tiddy itself, and once it ended.
pub(crate) fn program_with(control: &IAudioSessionControl2) -> Option<(String, u32)> {
    // SAFETY: calls on a live interface that only return values.
    let (system, state, process) = unsafe {
        (
            control.IsSystemSoundsSession() == windows::Win32::Foundation::S_OK,
            control.GetState(),
            control.GetProcessId(),
        )
    };
    let (false, Ok(state), Ok(process)) = (system, state, process) else {
        return None;
    };
    if state == AudioSessionStateExpired || process == std::process::id() {
        return None;
    }
    let program = crate::peek::window::file_name(&crate::peek::window::program_of(process));
    (!program.is_empty() && program != "tiddy.exe").then_some((program, process))
}

/// The uses Windows keeps a default output for, in the order the rest of
/// Tiddy numbers them.
const USES: [ERole; ROLES] = [eConsole, eMultimedia, eCommunications];

/// The property that holds an output's name, as "Headset (USB Audio)".
const FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
    pid: 14,
};

/// The outputs that are plugged in and on, by name.
pub fn outputs() -> Result<Vec<Output>, String> {
    let mut outputs = with_devices(|devices| {
        let mut outputs = Vec::new();
        for device in active(devices)? {
            // SAFETY: calls on a live interface; the name is copied before
            // the value holding it is let go.
            let name = unsafe {
                device
                    .OpenPropertyStore(STGM_READ)
                    .and_then(|store| store.GetValue(&FRIENDLY_NAME))
            };
            outputs.push(Output {
                id: identifier(&device)?,
                name: name.map(|name| name.to_string()).unwrap_or_default(),
            });
        }
        Ok(outputs)
    })?;
    for output in &mut outputs {
        if output.name.is_empty() {
            output.name = "Unnamed output".to_owned();
        }
    }
    outputs.sort_by_key(|output| output.name.to_lowercase());
    Ok(outputs)
}

/// The default output's identifier for each use.
pub fn defaults() -> Result<[String; ROLES], String> {
    with_devices(|devices| {
        let mut ids: [String; ROLES] = Default::default();
        for (id, role) in ids.iter_mut().zip(USES) {
            // SAFETY: a call on a live interface with plain values.
            *id = identifier(&unsafe { devices.GetDefaultAudioEndpoint(eRender, role) }?)?;
        }
        Ok(ids)
    })
}

/// Makes `output` the default for one use, and checks that Windows took it.
///
/// Windows has no documented call for this. This is the one its own sound
/// settings use, which every program that switches outputs relies on; it
/// has been the same since Windows 7. Nothing else is called through it.
pub fn set_default(role: usize, output: &str) -> Result<(), String> {
    const POLICY_CONFIG: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
    const I_POLICY_CONFIG: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);
    /// `SetDefaultEndpoint` comes after the three calls every interface has
    /// and ten others.
    const SET_DEFAULT_ENDPOINT: usize = 13;
    type SetDefaultEndpoint =
        unsafe extern "system" fn(*mut core::ffi::c_void, PCWSTR, ERole) -> HRESULT;

    let use_ = *USES.get(role).ok_or("There is no such use of an output")?;
    let id = HSTRING::from(output);
    with_devices(|_| {
        // SAFETY: the interface is asked for by its own identifier, so its
        // table of calls has the layout above, and it is let go once. The
        // identifier string outlives the call.
        unsafe {
            let config: IUnknown = CoCreateInstance(&POLICY_CONFIG, None, CLSCTX_ALL)?;
            let mut raw = std::ptr::null_mut();
            config.query(&I_POLICY_CONFIG, &mut raw).ok()?;
            let policy = IUnknown::from_raw(raw);
            let calls = *raw.cast::<*const usize>();
            let call: SetDefaultEndpoint =
                std::mem::transmute::<usize, SetDefaultEndpoint>(*calls.add(SET_DEFAULT_ENDPOINT));
            call(policy.as_raw(), PCWSTR(id.as_ptr()), use_).ok()
        }
    })
    .map_err(|error| format!("The sound output could not be changed: {error}"))?;
    if defaults()?[role] == output {
        Ok(())
    } else {
        Err("Windows did not change the sound output".to_owned())
    }
}

/// Makes `output` the default for every use, or for none: if Windows
/// refuses one of them, those already changed are put back.
pub fn use_everywhere(output: &str) -> Result<(), String> {
    let before = defaults()?;
    for (role, _) in before.iter().enumerate().filter(|(_, was)| *was != output) {
        if let Err(error) = set_default(role, output) {
            for (role, was) in before.iter().enumerate().take(role).filter(|(_, was)| *was != output) {
                let _ = set_default(role, was);
            }
            return Err(error);
        }
    }
    Ok(())
}

/// The volume of every app that has sound open, on every output that is on.
pub fn volumes() -> Result<Vec<AppVolume>, String> {
    let mut volumes = Vec::new();
    each_session(|device, session, control, volume| {
        // SAFETY: calls on live interfaces that only return values.
        let (system, process, level) = unsafe {
            (
                control.IsSystemSoundsSession() == windows::Win32::Foundation::S_OK,
                control.GetProcessId(),
                volume.GetMasterVolume(),
            )
        };
        // Sound that ended while it was looked at gives no answer.
        let (false, Ok(process), Ok(level)) = (system, process, level) else {
            return Ok(());
        };
        let program = crate::peek::window::program_of(process);
        if !program.is_empty() {
            volumes.push(AppVolume {
                device: device.to_owned(),
                session: session.to_owned(),
                program: crate::peek::window::file_name(&program),
                volume: level,
            });
        }
        Ok(())
    })?;
    Ok(volumes)
}

/// Sets the volume, from 0 to 1, of the app that has `session` open on
/// `device`.
pub fn set_volume(device: &str, session: &str, level: f32) -> Result<(), String> {
    each_session(|on, open, _, volume| {
        if on == device && open == session {
            // SAFETY: a call on a live interface with a plain value and no
            // event context.
            unsafe { volume.SetMasterVolume(level.clamp(0.0, 1.0), std::ptr::null())? };
        }
        Ok(())
    })
}

/// Calls `work` for every app's sound with the output's identifier, the
/// identifier Windows keeps its volume under, and the two interfaces.
fn each_session(
    mut work: impl FnMut(&str, &str, &IAudioSessionControl2, &ISimpleAudioVolume) -> windows::core::Result<()>,
) -> Result<(), String> {
    with_devices(|devices| {
        for device in active(devices)? {
            let id = identifier(&device)?;
            // SAFETY: calls on live interfaces with plain values.
            unsafe {
                // An output that does not answer must not hide the others.
                let sessions = device
                    .Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)
                    .and_then(|manager| manager.GetSessionEnumerator());
                let Ok(sessions) = sessions else { continue };
                for index in 0..sessions.GetCount()? {
                    // One that ends while it is looked at is passed over.
                    let one = || {
                        let control: IAudioSessionControl2 = sessions.GetSession(index)?.cast()?;
                        let session = taken(control.GetSessionIdentifier()?);
                        let volume: ISimpleAudioVolume = control.cast()?;
                        windows::core::Result::Ok((session, control, volume))
                    };
                    if let Ok((session, control, volume)) = one() {
                        work(&id, &session, &control, &volume)?;
                    }
                }
            }
        }
        Ok(())
    })
}

/// The outputs that are plugged in and on.
pub(crate) fn active(devices: &IMMDeviceEnumerator) -> windows::core::Result<Vec<IMMDevice>> {
    // SAFETY: calls on live interfaces with plain values.
    unsafe {
        let all = devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        (0..all.GetCount()?).map(|index| all.Item(index)).collect()
    }
}

fn identifier(device: &IMMDevice) -> windows::core::Result<String> {
    // SAFETY: a call on a live interface that returns a string to keep.
    unsafe { device.GetId() }.map(taken)
}

/// Copies a string Windows made for the caller, and frees it.
fn taken(text: PWSTR) -> String {
    if text.is_null() {
        return String::new();
    }
    // SAFETY: Windows returned a null-terminated string that is the
    // caller's to free, once.
    unsafe {
        let copy = String::from_utf16_lossy(text.as_wide());
        CoTaskMemFree(Some(text.as_ptr().cast()));
        copy
    }
}

fn with_devices<T>(
    work: impl FnOnce(&IMMDeviceEnumerator) -> windows::core::Result<T>,
) -> Result<T, String> {
    // SAFETY: COM is started for this thread and, if that worked, ended after
    // every interface made here has been let go.
    unsafe {
        let started = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let result = (|| {
            let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            work(&devices)
        })();
        if started {
            CoUninitialize();
        }
        result.map_err(|error| error.message())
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

    #[test]
    fn sound_that_gives_no_answer_does_not_hide_the_rest() {
        let gone = || windows::core::Error::from(windows::Win32::Foundation::E_FAIL);
        let at = |percent, muted| Level { percent, muted };
        let one = |name: &str, level| (name.to_owned(), level);
        let answers = vec![
            one("music.exe", Ok(at(20, true))),
            one("game.exe", Err(gone())),
            one("music.exe", Err(gone())),
            one("music.exe", Ok(at(50, false))),
            one("chat.exe", Ok(at(70, false))),
        ];
        assert_eq!(
            loudest(answers),
            [("chat.exe".to_owned(), at(70, false)), ("music.exe".to_owned(), at(50, false))]
        );
        assert_eq!(settled(vec![Err(gone()), Ok(())]), Ok(true));
        assert!(settled(vec![Err(gone())]).is_err());
        assert_eq!(settled(Vec::new()), Ok(false));
    }

    /// Reads this PC's outputs and apps; changes nothing.
    #[test]
    #[ignore = "needs a PC with a sound output"]
    fn this_pcs_outputs_and_apps_can_be_read() {
        let outputs = outputs().unwrap();
        let defaults = defaults().unwrap();
        let volumes = volumes().unwrap();
        println!("{outputs:#?}\n{defaults:#?}\n{volumes:#?}");
        assert!(outputs.iter().all(|output| !output.name.is_empty()));
        assert!(defaults.iter().all(|id| outputs.iter().any(|output| output.id == *id)));
        assert!(volumes.iter().all(|app| (0.0..=1.0).contains(&app.volume)));
        let (programs, microphone) = (programs().unwrap(), microphone());
        println!("{programs:?}\n{microphone:?}");
        assert!(programs.iter().all(|(name, level)| name != "tiddy.exe" && level.percent <= 100));
    }

    /// Chooses the output for calls that is chosen already, which changes
    /// nothing, and one that does not exist, which Windows must refuse.
    #[test]
    #[ignore = "needs a PC with a sound output"]
    fn windows_answers_the_call_that_chooses_an_output() {
        let before = defaults().unwrap();
        set_default(2, &before[2]).unwrap();
        assert!(set_default(2, "no such output").is_err());
        assert_eq!(defaults().unwrap(), before);
    }

    /// Opens sound for this test program alone, without playing any, and
    /// has it turned down and put back as a game's profile would.
    #[test]
    #[ignore = "needs a PC with a sound output"]
    fn an_apps_own_volume_can_be_turned_down_and_put_back() {
        use crate::profiles::Quieter;
        use crate::profiles::undo::{Sound, Undo};
        use windows::Win32::Media::Audio::{AUDCLNT_SHAREMODE_SHARED, IAudioClient};

        struct Real;
        impl Sound for Real {
            fn outputs(&mut self) -> Result<Vec<Output>, String> {
                outputs()
            }
            fn defaults(&mut self) -> Result<[String; ROLES], String> {
                defaults()
            }
            fn set_default(&mut self, _: usize, _: &str) -> Result<(), String> {
                Err("not in this test".to_owned())
            }
            fn volumes(&mut self) -> Result<Vec<AppVolume>, String> {
                volumes()
            }
            fn set_volume(&mut self, device: &str, session: &str, level: f32) -> Result<(), String> {
                set_volume(device, session, level)
            }
        }

        let program = std::env::current_exe().unwrap();
        let program = crate::peek::window::file_name(&program.to_string_lossy());
        let own = || -> Vec<f32> {
            let open = volumes().unwrap().into_iter();
            open.filter(|app| app.program == program).map(|app| app.volume).collect()
        };
        with_devices(|devices| {
            // SAFETY: calls on live interfaces; the format is the one
            // Windows returned, and is freed after its last use.
            let _client = unsafe {
                let device = devices.GetDefaultAudioEndpoint(eRender, eMultimedia)?;
                let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
                let format = client.GetMixFormat()?;
                let opened = client.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 10_000_000, 0, format, None);
                CoTaskMemFree(Some(format.cast()));
                opened?;
                client
            };
            let dir = tempfile::tempdir().unwrap();
            let before = own();
            assert_eq!(before.len(), 1);
            let mut undo = Undo::default();
            let quieter = Quieter { program: program.clone(), percent: 45 };
            assert!(undo.turn_down(&mut Real, dir.path(), &quieter).unwrap());
            let during = own();
            // As after a crash: from the file alone.
            Undo::load(dir.path()).put_back(&mut Real, dir.path()).unwrap();
            assert!((during[0] - 0.45).abs() < 0.01);
            assert_eq!(own(), before);
            Ok(())
        })
        .unwrap();
    }

    /// Switches this PC's output for calls to another for a moment and back.
    #[test]
    #[ignore = "changes the sound output of the PC it runs on"]
    fn the_output_of_this_pc_can_be_switched_and_put_back() {
        let before = defaults().unwrap();
        let Some(other) = outputs().unwrap().into_iter().find(|output| output.id != before[2]) else {
            return;
        };
        let switched = set_default(2, &other.id);
        let back = set_default(2, &before[2]);
        switched.unwrap();
        back.unwrap();
        assert_eq!(defaults().unwrap(), before);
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
