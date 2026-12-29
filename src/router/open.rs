//! Opening sound devices for the router. Everything here may take a while
//! and is called from a thread that may wait, never from the one that mixes.
//! The thread must have started COM for many threads.

use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::{
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_LOOPBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, ActivateAudioInterfaceAsync, DEVICE_STATE_ACTIVE,
    EDataFlow, IActivateAudioInterfaceAsyncOperation, IActivateAudioInterfaceCompletionHandler,
    IActivateAudioInterfaceCompletionHandler_Impl, IAudioCaptureClient, IAudioClient,
    IAudioRenderClient, IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX, eCapture, eConsole,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, STGM_READ};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateEventW, CreateWaitableTimerExW,
    PROCESS_QUERY_LIMITED_INFORMATION, SetEvent, SetWaitableTimer, TIMER_ALL_ACCESS,
    WaitForMultipleObjects, WaitForSingleObject,
};
use windows::core::{HRESULT, HSTRING, IUnknown, Interface, Ref, Result, implement, w};

use crate::tasks::read::Handle;

use super::cable::End;
use super::dsp::RATE;

/// How much sound Windows keeps for a source that is not read, in units of
/// 100 ns: a fifth of a second.
const KEPT: i64 = 2_000_000;

/// Two channels of 32-bit floating point at [`RATE`]. Windows converts.
fn format() -> WAVEFORMATEX {
    WAVEFORMATEX {
        wFormatTag: 3,
        nChannels: 2,
        nSamplesPerSec: RATE,
        nAvgBytesPerSec: RATE * 8,
        nBlockAlign: 8,
        wBitsPerSample: 32,
        cbSize: 0,
    }
}

const CONVERT: u32 = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;

/// A Windows event, closed when let go.
pub struct Event(HANDLE);

// SAFETY: an event may be used and closed from any thread.
unsafe impl Send for Event {}
// SAFETY: as above.
unsafe impl Sync for Event {}

impl Event {
    fn new() -> Result<Self> {
        // SAFETY: an event of our own, without a name.
        unsafe { CreateEventW(None, false, false, None) }.map(Self)
    }

    /// Waits until it is set; `false` if that takes longer than `most` ms.
    pub fn wait(&self, most: u32) -> bool {
        // SAFETY: the handle is open for as long as `self` lives.
        unsafe { WaitForSingleObject(self.0, most) == WAIT_OBJECT_0 }
    }
}

/// A precise timer of this thread's own. It leaves the timer the rest of
/// Windows shares as it is, and rests while nobody waits for it.
pub struct Timer(Event);

impl Timer {
    fn new() -> Result<Self> {
        // SAFETY: a timer of our own, without a name.
        unsafe {
            CreateWaitableTimerExW(
                None,
                None,
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_ALL_ACCESS.0,
            )
        }
        .map(|timer| Self(Event(timer)))
    }

    /// Waits for `event`, but no longer than `most` ms.
    pub fn wait_for(&self, event: &Event, most: u32) {
        let due = -i64::from(most) * 10_000;
        // SAFETY: both handles are open for as long as their owners live.
        unsafe {
            let limit = match SetWaitableTimer(self.0.0, &due, 0, None, None, false) {
                Ok(()) => most * 40,
                Err(_) => most,
            };
            WaitForMultipleObjects(&[event.0, self.0.0], false, limit);
        }
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: closed once, by its owner.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Sound coming in, already running.
pub struct Input {
    client: IAudioClient,
    pub capture: IAudioCaptureClient,
}

// SAFETY: these interfaces may be used from any thread that has started COM
// for many threads, one at a time, which moving them ensures.
unsafe impl Send for Input {}

impl Drop for Input {
    fn drop(&mut self) {
        // SAFETY: a call on a live interface.
        let _ = unsafe { self.client.Stop() };
    }
}

impl Input {
    fn begin(client: IAudioClient, flags: u32) -> Result<Self> {
        // SAFETY: calls on a live interface; the format is a local that
        // outlives the call it is passed to.
        unsafe {
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                flags | CONVERT,
                KEPT,
                0,
                &format(),
                None,
            )?;
            let capture = client.GetService()?;
            client.Start()?;
            Ok(Self { client, capture })
        }
    }
}

/// Sound going out, not yet running.
pub struct Output {
    pub client: IAudioClient,
    pub render: IAudioRenderClient,
    /// Set each time the device has taken some.
    pub wants: Event,
    pub timer: Timer,
    /// How many frames it holds.
    pub room: u32,
}

// SAFETY: as for `Input`.
unsafe impl Send for Output {}

impl Drop for Output {
    fn drop(&mut self) {
        // SAFETY: a call on a live interface.
        let _ = unsafe { self.client.Stop() };
    }
}

fn activate(id: &str) -> Result<IAudioClient> {
    let id = HSTRING::from(id);
    // SAFETY: calls on live interfaces with values that outlive them.
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        devices.GetDevice(&id)?.Activate(CLSCTX_ALL, None)
    }
}

/// Opens the output with this identifier.
pub fn output(id: &str) -> Result<Output> {
    let client = activate(id)?;
    let wants = Event::new()?;
    // SAFETY: calls on a live interface; the event is kept with it.
    unsafe {
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            CONVERT | AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
            0,
            0,
            &format(),
            None,
        )?;
        client.SetEventHandle(wants.0)?;
        Ok(Output {
            room: client.GetBufferSize()?,
            render: client.GetService()?,
            wants,
            timer: Timer::new()?,
            client,
        })
    }
}

/// Listens to the microphone with this identifier.
pub fn microphone(id: &str) -> Result<Input> {
    Input::begin(activate(id)?, 0)
}

/// Told by Windows that a process' sound is ready to be opened.
#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Ready(std::sync::Arc<Event>);

impl IActivateAudioInterfaceCompletionHandler_Impl for Ready_Impl {
    fn ActivateCompleted(&self, _: Ref<IActivateAudioInterfaceAsyncOperation>) -> Result<()> {
        // SAFETY: the event is open for as long as this holds it.
        unsafe { SetEvent(self.0.0) }
    }
}

/// Listens to everything `process` and those it started play.
pub fn process(process: u32) -> Result<Input> {
    /// AUDIOCLIENT_ACTIVATION_PARAMS for process loopback.
    #[repr(C)]
    struct Parameters {
        kind: u32,
        process: u32,
        mode: u32,
    }
    /// A PROPVARIANT that holds a block of bytes. The one from `windows`
    /// would free the block, which is not Windows' to free.
    #[repr(C)]
    struct Block {
        kind: u16,
        reserved: [u16; 3],
        size: u32,
        bytes: *const Parameters,
    }
    const BLOB: u16 = 65;
    let parameters = Parameters {
        kind: 1,
        process,
        mode: 0,
    };
    let block = Block {
        kind: BLOB,
        reserved: [0; 3],
        size: size_of::<Parameters>() as u32,
        bytes: &parameters,
    };
    let ready = std::sync::Arc::new(Event::new()?);
    let handler: IActivateAudioInterfaceCompletionHandler = Ready(ready.clone()).into();
    // SAFETY: the parameters are copied before the call returns; the answer
    // is read after Windows said that it is there.
    let client: IAudioClient = unsafe {
        let asked = ActivateAudioInterfaceAsync(
            w!("VAD\\Process_Loopback"),
            &IAudioClient::IID,
            Some((&raw const block).cast()),
            &handler,
        )?;
        if !ready.wait(3_000) {
            return Err(windows::Win32::Foundation::E_ABORT.into());
        }
        let (mut outcome, mut client) = (HRESULT(0), None::<IUnknown>);
        asked.GetActivateResult(&mut outcome, &mut client)?;
        outcome.ok()?;
        client
            .ok_or(windows::Win32::Foundation::E_POINTER)?
            .cast()?
    };
    Input::begin(client, AUDCLNT_STREAMFLAGS_LOOPBACK)
}

/// The devices of one direction that are on, with their formats.
pub fn ends(flow: EDataFlow) -> Result<Vec<End>> {
    use windows::Win32::Foundation::PROPERTYKEY;
    const NAME: PROPERTYKEY = PROPERTYKEY {
        fmtid: windows::core::GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
        pid: 14,
    };
    /// The format chosen for the device in Windows' settings.
    const FORMAT: PROPERTYKEY = PROPERTYKEY {
        fmtid: windows::core::GUID::from_u128(0xf19f064d_082c_4e27_bc73_6882a1bb8e4c),
        pid: 0,
    };
    const BLOB: u16 = 65;
    /// A `PROPVARIANT` that holds a block of memory.
    #[repr(C)]
    struct Blob {
        kind: u16,
        reserved: [u16; 3],
        size: u32,
        start: *const u8,
    }
    let mut found = Vec::new();
    // SAFETY: calls on live interfaces; what Windows made for the caller is
    // copied and then freed once.
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let all = devices.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE)?;
        for index in 0..all.GetCount()? {
            // One that does not answer must not hide the others.
            let one = || {
                let device = all.Item(index)?;
                let id = device.GetId()?;
                let copy = String::from_utf16_lossy(id.as_wide());
                CoTaskMemFree(Some(id.as_ptr().cast()));
                let name = device
                    .OpenPropertyStore(STGM_READ)?
                    .GetValue(&NAME)?
                    .to_string();
                let format = device.OpenPropertyStore(STGM_READ)?.GetValue(&FORMAT)?;
                let format = &*std::ptr::from_ref(&format).cast::<Blob>();
                if format.kind != BLOB || (format.size as usize) < size_of::<WAVEFORMATEX>() {
                    return Err(windows::Win32::Foundation::E_UNEXPECTED.into());
                }
                let format = format.start.cast::<WAVEFORMATEX>().read_unaligned();
                let (rate, channels) = (format.nSamplesPerSec, format.nChannels);
                let bits = format.wBitsPerSample;
                Result::Ok(End {
                    id: copy,
                    name,
                    rate,
                    channels,
                    bits,
                })
            };
            found.extend(one().ok());
        }
    }
    Ok(found)
}

/// A running program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Process {
    pub id: u32,
    pub parent: u32,
    /// Its file name, in lower case.
    pub program: String,
    /// When it started, in Windows' units, or 0 if Windows does not say.
    pub born: u64,
}

impl Process {
    /// Whether it can have started `child`, whose parent has its number.
    /// Windows uses the numbers of what ended again, so it may be younger.
    fn may_have_started(&self, child: &Process) -> bool {
        self.born == 0 || child.born == 0 || self.born <= child.born
    }
}

/// Everything that is running.
pub fn processes() -> Vec<Process> {
    let mut found = Vec::new();
    // SAFETY: the entry is a local with its size set; the handle is closed.
    unsafe {
        let all = match CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) {
            Ok(all) => all,
            Err(_) => return found,
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut more = Process32FirstW(all, &mut entry).is_ok();
        while more {
            let length = entry
                .szExeFile
                .iter()
                .position(|c| *c == 0)
                .unwrap_or(entry.szExeFile.len());
            let id = entry.th32ProcessID;
            let open = Handle::open(id, PROCESS_QUERY_LIMITED_INFORMATION);
            found.push(Process {
                id,
                parent: entry.th32ParentProcessID,
                program: String::from_utf16_lossy(&entry.szExeFile[..length]).to_lowercase(),
                born: open
                    .ok()
                    .and_then(|open| open.times())
                    .map_or(0, |(born, _)| born),
            });
            more = Process32NextW(all, &mut entry).is_ok();
        }
        let _ = CloseHandle(all);
    }
    found
}

/// The processes of `program`, a file name in lower case, that started
/// those of that name in `sounding`: an app may play its sound from any of
/// its processes, and several apps may share a name. Taking the sound of
/// each takes everything in `sounding` exactly once.
pub fn roots(all: &[Process], program: &str, sounding: &[u32]) -> Vec<u32> {
    let mut roots: Vec<u32> = Vec::new();
    for id in sounding {
        if !all
            .iter()
            .any(|one| one.id == *id && one.program == program)
        {
            continue;
        }
        let root = ancestors(all, *id)
            .into_iter()
            .take_while(|one| one.program == program)
            .last()
            .map_or(*id, |one| one.id);
        if !roots.contains(&root) {
            roots.push(root);
        }
    }
    let within = |id: u32| {
        ancestors(all, id)
            .iter()
            .any(|above| roots.contains(&above.id))
    };
    roots.iter().copied().filter(|id| !within(*id)).collect()
}

/// What started `process`, what started that, and so on.
pub fn ancestors(all: &[Process], process: u32) -> Vec<&Process> {
    let find = |id: u32| all.iter().find(|one| one.id == id);
    let mut above: Vec<&Process> = Vec::new();
    let mut at = find(process);
    while let Some(parent) =
        at.and_then(|one| find(one.parent).filter(|parent| parent.may_have_started(one)))
    {
        // Windows uses numbers again, which can close a ring.
        if parent.id == process || above.iter().any(|one| one.id == parent.id) {
            break;
        }
        above.push(parent);
        at = Some(parent);
    }
    above
}

/// `process` and everything it started, whose sound [`process`] would take
/// along.
pub fn family(all: &[Process], process: u32) -> Vec<&Process> {
    let mut found: Vec<&Process> = all.iter().filter(|one| one.id == process).collect();
    let mut at = 0;
    while let Some(parent) = found.get(at).copied() {
        for one in all {
            if one.parent == parent.id
                && parent.may_have_started(one)
                && !found.iter().any(|known| known.id == one.id)
            {
                found.push(one);
            }
        }
        at += 1;
    }
    found
}

/// The microphone Windows gives to programs that do not choose one.
pub fn default_microphone() -> Option<String> {
    // SAFETY: calls on live interfaces; the text is copied and then freed.
    unsafe {
        let devices: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let id = devices
            .GetDefaultAudioEndpoint(eCapture, eConsole)
            .ok()?
            .GetId()
            .ok()?;
        let copy = String::from_utf16_lossy(id.as_wide());
        CoTaskMemFree(Some(id.as_ptr().cast()));
        Some(copy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_app_of_many_processes_is_found_by_the_one_that_started_them() {
        let all = [
            one(30, 20, "app.exe"),
            one(20, 5, "app.exe"),
            one(5, 1, "shell.exe"),
        ];
        assert_eq!(roots(&all, "app.exe", &[30]), [20]);
        assert!(roots(&all, "other.exe", &[30]).is_empty());
    }

    #[test]
    fn apps_that_share_a_name_are_told_apart_by_who_has_sound_open() {
        let all = [
            one(5, 1, "shell.exe"),
            one(20, 5, "app.exe"),
            one(30, 20, "app.exe"),
            one(40, 5, "app.exe"),
            // Started by the first through another program.
            one(50, 30, "helper.exe"),
            one(60, 50, "app.exe"),
        ];
        assert_eq!(roots(&all, "app.exe", &[40]), [40]);
        assert_eq!(roots(&all, "app.exe", &[30, 40, 20]), [20, 40]);
        // Its sound comes with that of the one above it.
        assert_eq!(roots(&all, "app.exe", &[60, 30]), [20]);
        assert_eq!(roots(&all, "app.exe", &[60]), [60]);
        assert!(roots(&all, "app.exe", &[7]).is_empty());
    }

    #[test]
    fn a_family_holds_everything_a_process_started_and_nothing_else() {
        let all = [
            one(1, 9, "shell.exe"),
            one(2, 1, "launcher.exe"),
            one(3, 2, "discord.exe"),
            one(4, 1, "music.exe"),
            // Windows uses numbers again, which can close a ring.
            one(9, 3, "old.exe"),
        ];
        let family = |id| -> Vec<&str> {
            let family = super::family(&all, id).into_iter();
            family.map(|one| one.program.as_str()).collect()
        };
        assert_eq!(family(4), ["music.exe"]);
        assert!(family(2).contains(&"discord.exe"));
        assert!(family(1).contains(&"discord.exe"));
        let above: Vec<u32> = ancestors(&all, 3).iter().map(|one| one.id).collect();
        assert_eq!(above, [2, 1, 9]);
    }

    #[test]
    fn a_number_that_is_used_again_makes_no_parent() {
        let at = |born, id, parent, program: &str| Process {
            born,
            ..one(id, parent, program)
        };
        // What started the game is gone, and a voice chat has its number now.
        let all = [at(50, 7, 1, "discord.exe"), at(20, 8, 7, "game.exe")];
        assert!(ancestors(&all, 8).is_empty());
        assert_eq!(family(&all, 7).len(), 1);
        // Unless Windows says when, it may be the parent.
        let all = [at(0, 7, 1, "discord.exe"), at(20, 8, 7, "game.exe")];
        assert_eq!(ancestors(&all, 8).len(), 1);
        assert_eq!(family(&all, 7).len(), 2);
    }

    #[test]
    fn windows_says_when_this_program_started() {
        let own = std::process::id();
        let all = processes();
        assert!(all.iter().any(|one| one.id == own && one.born > 0));
    }

    fn one(id: u32, parent: u32, program: &str) -> Process {
        Process {
            id,
            parent,
            program: program.to_owned(),
            born: 0,
        }
    }
}
