//! Looking at what is running. All of it is asked of Windows directly;
//! nothing is read from inside another program.
//!
//! A [`Reader`] holds a handle to each process while it is in use. That
//! makes every look after the first a few quick questions for each, and
//! Windows does not give a process's number away while a handle is open.

use std::collections::HashMap;
use std::sync::Arc;

use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, HWND};
use windows::Win32::System::Threading::{
    GetProcessIoCounters, GetProcessTimes, GetSystemTimes, IO_COUNTERS, OpenProcess,
    PROCESS_ACCESS_RIGHTS, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use windows::core::{BOOL, PCWSTR, PWSTR, w};

use super::{
    FRAME_HOST, Facts, Key, Process, Totals, View, Why, Window, gpu, group, never_by_program,
};
use crate::peek::window;

/// An open process, closed again when it is let go.
pub struct Handle(pub HANDLE);

impl Handle {
    pub fn open(id: u32, rights: PROCESS_ACCESS_RIGHTS) -> windows::core::Result<Self> {
        // SAFETY: the handle is owned by what is returned.
        unsafe { OpenProcess(rights, false, id) }.map(Self)
    }

    /// When the process started, in Windows' units, and the processor time
    /// it has used.
    pub fn times(&self) -> Option<(u64, u64)> {
        let [mut born, mut ended, mut kernel, mut user] = [FILETIME::default(); 4];
        // SAFETY: the handle is open and the times are locals.
        unsafe { GetProcessTimes(self.0, &mut born, &mut ended, &mut kernel, &mut user) }.ok()?;
        Some((ticks(born), ticks(kernel) + ticks(user)))
    }

    fn path(&self) -> String {
        let mut buffer = [0_u16; 1024];
        let mut length = buffer.len() as u32;
        // SAFETY: the buffer is a local of the length passed.
        let named = unsafe {
            QueryFullProcessImageNameW(
                self.0,
                PROCESS_NAME_WIN32,
                PWSTR(buffer.as_mut_ptr()),
                &mut length,
            )
        };
        match named {
            Ok(()) => String::from_utf16_lossy(&buffer[..length as usize]),
            Err(_) => String::new(),
        }
    }

    /// The memory only this process uses, as Task Manager counts it.
    fn memory(&self) -> Option<u64> {
        use windows::Win32::System::ProcessStatus::{
            K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX2,
        };
        let mut memory = PROCESS_MEMORY_COUNTERS_EX2::default();
        let size = size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32;
        memory.cb = size;
        let start = std::ptr::from_mut(&mut memory).cast::<PROCESS_MEMORY_COUNTERS>();
        // SAFETY: the structure begins with the one named, and its size is
        // passed.
        unsafe { K32GetProcessMemoryInfo(self.0, start, size) }
            .as_bool()
            .then_some(memory.PrivateWorkingSetSize as u64)
    }

    fn io(&self) -> Option<u64> {
        let mut io = IO_COUNTERS::default();
        // SAFETY: the handle is open and the counters are a local.
        unsafe { GetProcessIoCounters(self.0, &mut io) }.ok()?;
        Some(io.ReadTransferCount + io.WriteTransferCount)
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle is this one's own.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn ticks(time: FILETIME) -> u64 {
    u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime)
}

/// Now, in the units of [`Key::born`].
pub fn now() -> u64 {
    // SAFETY: takes no arguments.
    ticks(unsafe { windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime() })
}

/// What Windows itself says against ending a process. This is asked anew
/// just before anything is ended.
pub fn never_by_windows(process: &Handle, id: u32) -> Option<Why> {
    use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
    use windows::Win32::System::Threading::{
        GetProcessInformation, IsProcessCritical, PROCESS_PROTECTION_LEVEL_INFORMATION,
        PROTECTION_LEVEL_NONE, ProcessProtectionLevelInfo,
    };
    let mut critical = BOOL::default();
    let mut protection = PROCESS_PROTECTION_LEVEL_INFORMATION::default();
    let mut session = 0;
    // SAFETY: the handle is open, and every answer goes to a local of the
    // size passed.
    unsafe {
        if IsProcessCritical(process.0, &mut critical).is_err() {
            return Some(Why::Unknown);
        }
        if critical.as_bool() {
            return Some(Why::Critical);
        }
        let asked = GetProcessInformation(
            process.0,
            ProcessProtectionLevelInfo,
            std::ptr::from_mut(&mut protection).cast(),
            size_of::<PROCESS_PROTECTION_LEVEL_INFORMATION>() as u32,
        );
        if asked.is_err() {
            return Some(Why::Unknown);
        }
        if protection.ProtectionLevel != PROTECTION_LEVEL_NONE {
            return Some(Why::Protected);
        }
        // Services, and Windows' own processes, are in a session apart.
        if ProcessIdToSessionId(id, &mut session).is_err() {
            return Some(Why::Unknown);
        }
    }
    if session == 0 {
        return Some(Why::System);
    }
    match account(process) {
        Some(true) => Some(Why::System),
        Some(false) => None,
        None => Some(Why::Unknown),
    }
}

/// Whether the process runs as Windows itself and not as a person. `None`
/// if that cannot be told.
fn account(process: &Handle) -> Option<bool> {
    use windows::Win32::Security::{
        GetSidSubAuthority, IsWellKnownSid, TOKEN_USER, TokenUser, WinLocalServiceSid,
        WinLocalSystemSid, WinNetworkServiceSid,
    };
    // The structure and the longest account there is, aligned for it.
    let mut buffer = [0_u64; 16];
    token(process, TokenUser, &mut buffer)?;
    // SAFETY: Windows filled the buffer with this structure, and the
    // account it points at is in the same buffer.
    unsafe {
        let user = (*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        let system = [WinLocalSystemSid, WinLocalServiceSid, WinNetworkServiceSid]
            .into_iter()
            .any(|kind| IsWellKnownSid(user, kind).as_bool());
        // The accounts that draw windows and letters: S-1-5-90 and -96.
        Some(system || matches!(*GetSidSubAuthority(user, 0), 90 | 96))
    }
}

fn is_elevated(process: &Handle) -> bool {
    let mut buffer = [0_u64; 1];
    token(
        process,
        windows::Win32::Security::TokenElevation,
        &mut buffer,
    )
    .is_some()
        && buffer[0] as u32 != 0
}

/// Reads one thing about whom a process runs as into `buffer`.
fn token(
    process: &Handle,
    what: windows::Win32::Security::TOKEN_INFORMATION_CLASS,
    buffer: &mut [u64],
) -> Option<()> {
    use windows::Win32::Security::{GetTokenInformation, TOKEN_QUERY};
    use windows::Win32::System::Threading::OpenProcessToken;
    let mut opened = HANDLE::default();
    let mut size = 0;
    // SAFETY: the token is closed when `opened` goes, and the buffer is
    // passed with its own size.
    unsafe {
        OpenProcessToken(process.0, TOKEN_QUERY, &mut opened).ok()?;
        let opened = Handle(opened);
        let room = size_of_val(buffer) as u32;
        GetTokenInformation(
            opened.0,
            what,
            Some(buffer.as_mut_ptr().cast()),
            room,
            &mut size,
        )
        .ok()
    }
}

/// The process that draws the desktop, or 0.
pub fn shell() -> u32 {
    // SAFETY: takes no arguments.
    window::process_id(window::raw(unsafe {
        windows::Win32::UI::WindowsAndMessaging::GetShellWindow()
    }))
}

/// Why a process is never ended, from everything there is to go by.
pub fn never(process: &Handle, id: u32, path: &str, program: &str) -> Option<Why> {
    if id == std::process::id() {
        return Some(Why::Tiddy);
    }
    if id == shell() {
        return Some(Why::Shell);
    }
    let nameless = path.is_empty().then_some(Why::Unknown);
    never_by_program(path, program)
        .or_else(|| never_by_windows(process, id))
        .or(nameless)
}

/// The text up to its closing zero. Some programs give its length in bytes,
/// and what follows it is not part of it.
fn words(units: &[u16]) -> String {
    let end = units
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end]).trim().to_owned()
}

/// What a program's file says of itself: its name and its maker.
fn signs(path: &str) -> Option<(String, String)> {
    use windows::Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
    };
    use windows::core::HSTRING;
    let file = HSTRING::from(path);
    // SAFETY: the buffer has the size Windows asked for, and what is
    // pointed at lies within it.
    unsafe {
        let size = GetFileVersionInfoSizeW(&file, None);
        if size == 0 {
            return None;
        }
        let mut data = vec![0_u8; size as usize];
        GetFileVersionInfoW(&file, None, size, data.as_mut_ptr().cast()).ok()?;
        let find = |what: PCWSTR| {
            let mut at = std::ptr::null_mut();
            let mut length = 0;
            VerQueryValueW(data.as_ptr().cast(), what, &mut at, &mut length)
                .as_bool()
                .then_some((at.cast::<u16>().cast_const(), length as usize))
                .filter(|(at, length)| !at.is_null() && *length > 0)
        };
        // Two numbers: the language, and the letters it is written in.
        let (language, _) =
            find(w!("\\VarFileInfo\\Translation")).filter(|(_, bytes)| *bytes >= 4)?;
        let (language, letters) = (language.read_unaligned(), language.add(1).read_unaligned());
        let text = |what: &str| {
            let what = HSTRING::from(format!(
                "\\StringFileInfo\\{language:04x}{letters:04x}\\{what}"
            ));
            let (at, length) = find(PCWSTR(what.as_ptr()))?;
            Some(words(std::slice::from_raw_parts(at, length)))
        };
        Some((
            text("FileDescription").unwrap_or_default(),
            text("CompanyName").unwrap_or_default(),
        ))
    }
}

/// A process that has been seen before.
struct Held {
    /// `None` if Windows would not open it.
    process: Option<Handle>,
    key: Key,
    facts: Arc<Facts>,
    /// The processor time and the bytes it had used at the last look.
    before: Option<(u64, u64)>,
}

/// Keeps what is needed from one look to the next.
#[derive(Default)]
pub struct Reader {
    held: HashMap<u32, Held>,
    /// What the files say of themselves: many processes share one.
    signs: HashMap<String, (String, String)>,
    /// When the last look was, and the PC's idle and busy time then.
    last: Option<(std::time::Instant, u64, u64)>,
    gpu: Option<gpu::Meter>,
}

impl Reader {
    /// Starts to read the graphics card as well. That takes a moment, so a
    /// first look can be had before it.
    pub fn with_gpu(&mut self) {
        if self.gpu.is_none() {
            self.gpu = gpu::Meter::open();
        }
    }

    pub fn look(&mut self) -> View {
        let moment = std::time::Instant::now();
        let since = self
            .last
            .map(|(last, ..)| moment.duration_since(last).as_secs_f64());
        let processors = std::thread::available_parallelism().map_or(1, usize::from) as f64;
        let gpu = self.gpu.as_mut().map(gpu::Meter::read).unwrap_or_default();

        let found = crate::trimmer::windows::process_list().unwrap_or_default();
        let mut before = std::mem::take(&mut self.held);
        let mut processes = Vec::with_capacity(found.len());
        for one in found {
            // The idle time is not a program.
            if one.id == 0 {
                continue;
            }
            // A process that is still open cannot have lost its number. One
            // that could not be opened is tried again.
            let known = before.remove(&one.id).filter(|held| held.process.is_some());
            let mut held = known.unwrap_or_else(|| self.meet(one.id, &one.name));
            let used = held
                .process
                .as_ref()
                .and_then(|process| Some((process.times()?.1, process.io()?)));
            let rate = |now: u64, then: u64| {
                since
                    .filter(|s| *s > 0.0)
                    .map(|s| now.saturating_sub(then) as f64 / s)
            };
            let (cpu, io) = match (used, held.before) {
                (Some(now), Some(then)) => (
                    // In units of 100 nanoseconds, of every processor.
                    rate(now.0, then.0).map(|r| (r / 1e7 / processors * 100.0).min(100.0) as f32),
                    rate(now.1, then.1).map(|r| r as u64),
                ),
                _ => (None, None),
            };
            held.before = used;
            processes.push(Process {
                key: held.key,
                parent: one.parent,
                facts: held.facts.clone(),
                cpu,
                memory: held.process.as_ref().and_then(Handle::memory),
                io,
                // Windows names only the processes that use the card.
                gpu: gpu
                    .total
                    .map(|_| gpu.by_process.get(&one.id).copied().unwrap_or(0.0)),
            });
            self.held.insert(one.id, held);
        }

        let totals = Totals {
            cpu: self.processor(moment),
            memory: memory(),
            gpu: gpu.total,
            gpu_memory: gpu.memory,
        };
        let (apps, background) = group(processes, windows());
        View {
            apps,
            background,
            totals,
            at: now(),
        }
    }

    /// A process seen for the first time.
    fn meet(&mut self, id: u32, name: &str) -> Held {
        let program = name.to_lowercase();
        let stem = name
            .rsplit_once('.')
            .map_or(name, |(stem, _)| stem)
            .to_owned();
        let Ok(process) = Handle::open(id, PROCESS_QUERY_LIMITED_INFORMATION) else {
            let never = never_by_program("", &program).or(Some(Why::Unknown));
            let facts = Facts {
                program,
                name: stem,
                never,
                ..Facts::default()
            };
            return Held {
                process: None,
                key: Key { id, born: 0 },
                facts: Arc::new(facts),
                before: None,
            };
        };
        let path = process.path();
        let (says, maker) = match self.signs.get(&path) {
            Some(known) => known.clone(),
            None => {
                let read = signs(&path).unwrap_or_default();
                self.signs.insert(path.clone(), read.clone());
                read
            }
        };
        let facts = Facts {
            never: never(&process, id, &path, &program),
            windows: in_windows(&path),
            elevated: is_elevated(&process),
            name: if says.is_empty() { stem } else { says },
            maker,
            program,
            path,
        };
        let born = process.times().map_or(0, |(born, _)| born);
        Held {
            process: Some(process),
            key: Key { id, born },
            facts: Arc::new(facts),
            before: None,
        }
    }

    /// How busy all the processors are together.
    fn processor(&mut self, moment: std::time::Instant) -> Option<f32> {
        let [mut idle, mut kernel, mut user] = [FILETIME::default(); 3];
        // SAFETY: the times are locals.
        unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.ok()?;
        // Windows counts idle time as time in the kernel.
        let (idle, all) = (ticks(idle), ticks(kernel) + ticks(user));
        let (_, idle_then, all_then) = self.last.replace((moment, idle, all))?;
        let all = all.saturating_sub(all_then);
        let busy = all.saturating_sub(idle.saturating_sub(idle_then));
        (all > 0).then(|| (busy as f64 / all as f64 * 100.0) as f32)
    }
}

/// Whether a program is in Windows' own folder.
fn in_windows(path: &str) -> bool {
    let folder = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_owned());
    path.get(..folder.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(&folder))
        && path[folder.len()..].starts_with('\\')
}

/// The PC's memory: in use, and there is.
fn memory() -> (u64, u64) {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut memory = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: the structure is a local with its size set.
    match unsafe { GlobalMemoryStatusEx(&mut memory) } {
        Ok(()) => (
            memory.ullTotalPhys - memory.ullAvailPhys,
            memory.ullTotalPhys,
        ),
        Err(_) => (0, 0),
    }
}

/// Every window the owner would call one, with the number of its process.
/// No window is sent anything, so one that hangs does not hold this up.
pub fn windows() -> Vec<(u32, Window)> {
    use windows::Win32::UI::WindowsAndMessaging::{IsHungAppWindow, IsIconic};
    let mut frame_host = HashMap::new();
    let mut found = Vec::new();
    for at in window::top_level() {
        if !window::is_visible(at) || is_aside(at) || is_stand_in(at) {
            continue;
        }
        let title = window::title(at);
        if title.is_empty() {
            continue;
        }
        let holder = window::process_id(at);
        let mut id = holder;
        let hosted = *frame_host.entry(id).or_insert_with(|| is_frame_host(id));
        if hosted {
            id = inside_frame(at).unwrap_or(id);
        }
        // SAFETY: questions about a window, which may already be gone.
        let (hung, minimized) = unsafe {
            (
                IsHungAppWindow(window::handle(at)).as_bool(),
                IsIconic(window::handle(at)).as_bool(),
            )
        };
        found.push((
            id,
            Window {
                handle: at,
                holder,
                title,
                hung,
                minimized,
            },
        ));
    }
    found
}

fn is_frame_host(id: u32) -> bool {
    window::file_name(&window::program_of(id)) == FRAME_HOST
}

/// The number of the process whose app is in the window `at`: for a Store
/// app that is not the one that made the window, as long as Windows says.
pub fn app_in(at: isize) -> u32 {
    let id = window::process_id(at);
    match is_frame_host(id) {
        true => inside_frame(at).unwrap_or(id),
        false => id,
    }
}

/// Whether this is the picture that Windows lays over a window that hangs.
/// It belongs to Windows and not to the program, which is still listed.
fn is_stand_in(at: isize) -> bool {
    window::class_name(at) == "Ghost"
}

/// The window that hangs behind `at`, if `at` is Windows' picture of one;
/// otherwise `at` itself.
pub fn behind(at: isize) -> isize {
    use windows::Win32::UI::WindowsAndMessaging::IsHungAppWindow;
    if !is_stand_in(at) {
        return at;
    }
    let shown = window::title(at);
    let hangs = |other: isize| {
        // SAFETY: a question about a window, which may already be gone.
        unsafe { IsHungAppWindow(window::handle(other)) }.as_bool()
    };
    let the_one = |other: &isize| {
        let title = window::title(*other);
        !title.is_empty() && shown.starts_with(&title) && !is_stand_in(*other) && hangs(*other)
    };
    window::top_level().into_iter().find(the_one).unwrap_or(at)
}

/// Whether a window is a tool's, belongs to another one, is the desktop,
/// or is one that Windows keeps out of sight.
fn is_aside(at: isize) -> bool {
    use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
    use windows::Win32::UI::WindowsAndMessaging::{
        GW_OWNER, GWL_EXSTYLE, GetWindow, GetWindowLongPtrW, WS_EX_APPWINDOW, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW,
    };
    let handle: HWND = window::handle(at);
    let mut cloaked = 0_u32;
    // SAFETY: questions about a window, which may already be gone; the
    // answer is written to a local of the size passed.
    unsafe {
        let style = GetWindowLongPtrW(handle, GWL_EXSTYLE) as u32;
        if style & WS_EX_TOOLWINDOW.0 != 0 {
            return true;
        }
        if style & WS_EX_APPWINDOW.0 == 0
            && (style & WS_EX_NOACTIVATE.0 != 0
                || GetWindow(handle, GW_OWNER).is_ok_and(|owner| !owner.is_invalid()))
        {
            return true;
        }
        let into = std::ptr::from_mut(&mut cloaked).cast();
        let _ = DwmGetWindowAttribute(handle, DWMWA_CLOAKED, into, size_of::<u32>() as u32);
    }
    cloaked != 0 || crate::pill::fullscreen::is_shell_class(&window::class_name(at))
}

/// The process of the Store app shown in a frame of Windows'.
fn inside_frame(frame: isize) -> Option<u32> {
    use windows::Win32::UI::WindowsAndMessaging::FindWindowExW;
    // SAFETY: a question about a window, which may already be gone.
    let inside = unsafe {
        FindWindowExW(
            Some(window::handle(frame)),
            None,
            w!("Windows.UI.Core.CoreWindow"),
            PCWSTR::null(),
        )
    };
    inside
        .ok()
        .map(|inside| window::process_id(window::raw(inside)))
        .filter(|id| *id != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_ends_at_its_closing_zero() {
        let units = |text: &str| text.encode_utf16().collect::<Vec<u16>>();
        assert_eq!(words(&units("Paint\0\u{4}Comp")), "Paint");
        assert_eq!(words(&units(" Paint ")), "Paint");
        assert_eq!(words(&[]), "");
    }

    #[test]
    fn windows_own_processes_are_never_ended_whatever_their_name() {
        // Only looks: these are always there.
        let mut reader = Reader::default();
        let view = reader.look();
        let why = |program: &str| {
            let found: Vec<_> = view
                .processes()
                .filter(|one| one.facts.program == program)
                .collect();
            assert!(!found.is_empty(), "{program} is not running");
            found.iter().all(|one| one.facts.never.is_some())
        };
        for program in [
            "csrss.exe",
            "wininit.exe",
            "services.exe",
            "lsass.exe",
            "winlogon.exe",
            "dwm.exe",
        ] {
            assert!(why(program), "{program}");
        }
    }

    #[test]
    fn this_test_is_seen_with_what_it_uses() {
        let mut reader = Reader::default();
        reader.look();
        std::thread::sleep(std::time::Duration::from_millis(60));
        let view = reader.look();
        let own = view
            .processes()
            .find(|one| one.key.id == std::process::id())
            .expect("this process");
        assert!(own.key.born != 0 && own.key.born < view.at);
        assert!(own.memory.is_some_and(|memory| memory > 100_000));
        assert!(own.cpu.is_some() && own.io.is_some());
        assert_eq!(own.facts.never, Some(Why::Tiddy));
        assert!(view.totals.cpu.is_some() && view.totals.memory.0 < view.totals.memory.1);
    }

    #[test]
    fn only_the_windows_folder_itself_is_windows() {
        assert!(
            in_windows(r"C:\Windows\System32\cmd.exe") && in_windows(r"c:\windows\explorer.exe")
        );
        assert!(
            !in_windows(r"C:\WindowsApps\a.exe")
                && !in_windows(r"D:\Windows\a.exe")
                && !in_windows("")
        );
    }

    /// What a look costs on this PC: `cargo test --release -- --ignored
    /// --nocapture what_a_look_costs`.
    #[test]
    #[ignore = "measures this PC"]
    fn what_a_look_costs() {
        let mut reader = Reader::default();
        let time = |what: &str, work: &mut dyn FnMut()| {
            let began = std::time::Instant::now();
            work();
            println!("{what}: {:.1} ms", began.elapsed().as_secs_f64() * 1000.0);
        };
        time("first look", &mut || drop(reader.look()));
        time("second look", &mut || drop(reader.look()));
        time("opening the graphics counters", &mut || reader.with_gpu());
        for _ in 0..5 {
            std::thread::sleep(std::time::Duration::from_millis(500));
            time("look with graphics", &mut || drop(reader.look()));
            let view = reader.look();
            println!(
                "  {:?}, {} apps, {} beside",
                view.totals,
                view.apps.len(),
                view.background.len()
            );
        }
        let view = reader.look();
        for app in &view.apps {
            println!(
                "{} [{}] {} processes, {:?}, {:?}, {:?}",
                app.name(),
                app.main().facts.program,
                app.processes.len(),
                app.windows.iter().map(|w| w.handle).collect::<Vec<_>>(),
                app.main().facts.never,
                app.load()
            );
        }
        for app in view.background.iter().filter(|app| !app.is_system()) {
            println!(
                "  - {} ({}) {}",
                app.name(),
                app.main().facts.program,
                app.processes.len()
            );
        }
    }
}
