//! Temperatures and frame rate, read from MSI Afterburner.
//!
//! Afterburner publishes everything it monitors in a block of shared
//! memory named `MAHMSharedMemory`: a header, then one entry per reading
//! with its name, its unit and its value. Tiddy only reads it, and only
//! while Afterburner is running; nothing of Afterburner's is changed.

/// The readings Tiddy shows. Each is `None` when Afterburner does not
/// publish it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Stats {
    /// Graphics card temperature, in degrees Celsius.
    pub gpu_temp: Option<f32>,
    /// Processor temperature, in degrees Celsius.
    pub cpu_temp: Option<f32>,
    /// Frames a second of the game in front. Zero when no game is drawing.
    pub fps: Option<f32>,
    /// How busy the graphics card is, in percent.
    pub gpu_load: Option<f32>,
}

/// Which readings the owner wants on the bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Shown {
    pub gpu_temp: bool,
    pub cpu_temp: bool,
    pub gpu_load: bool,
    pub fps: bool,
}

impl Default for Shown {
    fn default() -> Self {
        Self {
            gpu_temp: true,
            cpu_temp: true,
            gpu_load: false,
            fps: true,
        }
    }
}

impl Shown {
    fn bits(self) -> u8 {
        u8::from(self.gpu_temp)
            | u8::from(self.cpu_temp) << 1
            | u8::from(self.gpu_load) << 2
            | u8::from(self.fps) << 3
    }

    fn from_bits(bits: u8) -> Self {
        Self {
            gpu_temp: bits & 1 != 0,
            cpu_temp: bits & 2 != 0,
            gpu_load: bits & 4 != 0,
            fps: bits & 8 != 0,
        }
    }
}

/// The owner's choice of readings, shared with the thread that reads them.
/// It starts as the default choice: both temperatures and the frame rate.
static SHOWN: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0b1011);

/// Sets which readings the bar shows. The reading thread is woken, so the
/// change shows at once.
pub fn set_shown(shown: Shown) {
    if SHOWN.swap(shown.bits(), std::sync::atomic::Ordering::Relaxed) != shown.bits() {
        crate::quiet::ring();
    }
}

impl Stats {
    /// True while a game is drawing frames: the only time the readings are
    /// shown.
    pub fn in_game(&self) -> bool {
        self.fps.is_some_and(|fps| fps >= 1.0)
    }

    /// The readings as a short line, such as `64° · 66° · 144 fps`: the
    /// graphics card, the processor, the frame rate.
    pub fn line(&self) -> String {
        self.line_of(Shown::default())
    }

    /// The readings the owner chose, as a short line, always in the same
    /// order: the graphics card's temperature, the processor's, the
    /// graphics card's load, the frame rate.
    pub fn line_of(&self, shown: Shown) -> String {
        let degrees = |value: Option<f32>| value.map(|value| format!("{value:.0}\u{b0}"));
        [
            degrees(self.gpu_temp).filter(|_| shown.gpu_temp),
            degrees(self.cpu_temp).filter(|_| shown.cpu_temp),
            self.gpu_load
                .map(|load| format!("{load:.0}%"))
                .filter(|_| shown.gpu_load),
            self.fps.map(|fps| format!("{fps:.0} fps")).filter(|_| shown.fps),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" \u{b7} ")
    }
}

/// `MAHM`, the mark at the start of a block Afterburner is keeping up to
/// date. Afterburner overwrites it when it closes.
const SIGNATURE: u32 = 0x4D41_484D;
/// Length of each text field in an entry.
const TEXT: usize = 260;
/// Where an entry's value is: after its name, unit, both again in the
/// owner's language, and its number format.
const VALUE_AT: usize = TEXT * 5;

fn number(block: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(block.get(at..at + 4)?.try_into().ok()?))
}

fn text(field: &[u8]) -> &str {
    let end = field.iter().position(|byte| *byte == 0).unwrap_or(field.len());
    std::str::from_utf8(&field[..end]).unwrap_or("")
}

/// Reads the readings out of a copy of the shared block. `None` when the
/// block is not Afterburner's or is cut short.
pub fn parse(block: &[u8]) -> Option<Stats> {
    let layout = Layout::find(block)?;
    let value = |index: Option<usize>| {
        let at = layout.value_at(index?);
        let value = f32::from_le_bytes(block.get(at..at + 4)?.try_into().ok()?);
        // Afterburner marks a reading it could not take with the largest
        // number there is.
        (value.is_finite() && value < f32::MAX).then_some(value)
    };
    Some(Stats {
        gpu_temp: value(layout.gpu_temp),
        cpu_temp: value(layout.cpu_temp),
        fps: value(layout.fps),
        gpu_load: value(layout.gpu_load),
    })
}

/// The largest block that is copied. Afterburner's is a few hundred
/// kilobytes.
const LARGEST: usize = 8 * 1024 * 1024;

/// The readings right now. `None` when Afterburner is not running.
pub fn read() -> Option<Stats> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Memory::{
        FILE_MAP_READ, MEMORY_BASIC_INFORMATION, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile,
        VirtualQuery,
    };
    use windows::core::w;

    // SAFETY: the mapping is opened for reading and closed here. Only as
    // many bytes as Windows says the view holds are copied out of it, and
    // the copy is all that is used afterwards.
    unsafe {
        let mapping = OpenFileMappingW(FILE_MAP_READ.0, false, w!("MAHMSharedMemory")).ok()?;
        let view = MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, 0);
        let copy = (!view.Value.is_null()).then(|| {
            let mut about = MEMORY_BASIC_INFORMATION::default();
            let known = VirtualQuery(
                Some(view.Value),
                &mut about,
                std::mem::size_of::<MEMORY_BASIC_INFORMATION>(),
            );
            let length = if known == 0 { 0 } else { about.RegionSize.min(LARGEST) };
            let bytes = std::slice::from_raw_parts(view.Value.cast::<u8>(), length).to_vec();
            let _ = UnmapViewOfFile(view);
            bytes
        });
        let _ = CloseHandle(mapping);
        parse(&copy?)
    }
}

/// Where in Afterburner's block each reading Tiddy shows sits: the block's
/// layout, and the entry index of each reading, found by name once.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Layout {
    header: usize,
    count: usize,
    size: usize,
    gpu_temp: Option<usize>,
    cpu_temp: Option<usize>,
    fps: Option<usize>,
    gpu_load: Option<usize>,
}

impl Layout {
    /// Finds the readings in a copy of the block's header and entries, the
    /// same way [`parse`] does.
    pub fn find(block: &[u8]) -> Option<Layout> {
        if number(block, 0)? != SIGNATURE {
            return None;
        }
        let header = number(block, 8)? as usize;
        let count = number(block, 12)? as usize;
        let size = number(block, 16)? as usize;
        if size < VALUE_AT + 4 || count > 4096 {
            return None;
        }
        let mut layout = Layout {
            header,
            count,
            size,
            ..Layout::default()
        };
        for index in 0..count {
            let entry = block.get(header + index * size..header + (index + 1) * size)?;
            let slot = match text(&entry[..TEXT]) {
                // With more than one graphics card the first is numbered.
                "GPU temperature" | "GPU1 temperature" => &mut layout.gpu_temp,
                "CPU temperature" => &mut layout.cpu_temp,
                "Framerate" => &mut layout.fps,
                "GPU usage" | "GPU1 usage" => &mut layout.gpu_load,
                _ => continue,
            };
            if slot.is_none() {
                *slot = Some(index);
            }
        }
        Some(layout)
    }

    /// Where the value of entry `index` is, from the start of the block.
    fn value_at(&self, index: usize) -> usize {
        self.header + index * self.size + VALUE_AT
    }

    /// The bytes the header and all the entries take.
    fn length(&self) -> usize {
        self.header + self.count * self.size
    }
}

/// Afterburner's block, kept open between reads. Each read looks at the
/// header and the few values Tiddy shows, instead of copying the whole
/// block; the entries are searched by name again only when the block's
/// layout changes.
#[derive(Default)]
pub struct Reader {
    /// The mapping's handle and the address and length of its view.
    open: Option<(isize, usize, usize)>,
    layout: Option<Layout>,
}

impl Reader {
    /// The readings right now. `None` when Afterburner is not running.
    pub fn read(&mut self) -> Option<Stats> {
        if self.open.is_none() {
            self.open = open_block();
            self.layout = None;
        }
        let (_, address, length) = self.open?;
        let bytes = |at: usize, count: usize| -> Option<Vec<u8>> {
            (at + count <= length).then(|| {
                // SAFETY: the range lies inside the mapped view, which stays
                // mapped until `close`. Afterburner may be writing it at the
                // same time; the bytes are copied out and checked before use.
                unsafe { std::slice::from_raw_parts((address + at) as *const u8, count).to_vec() }
            })
        };
        let header = bytes(0, 20);
        let current = header.as_deref().and_then(|header| {
            (number(header, 0)? == SIGNATURE).then_some((
                number(header, 8)? as usize,
                number(header, 12)? as usize,
                number(header, 16)? as usize,
            ))
        });
        let Some((header, count, size)) = current else {
            // Afterburner has closed and marked its block so.
            self.close();
            return None;
        };
        let known = self
            .layout
            .as_ref()
            .is_some_and(|l| (l.header, l.count, l.size) == (header, count, size));
        if !known {
            let whole = header.checked_add(count.checked_mul(size)?)?;
            self.layout = bytes(0, whole).as_deref().and_then(Layout::find);
        }
        let layout = self.layout.clone()?;
        if layout.length() > length {
            self.close();
            return None;
        }
        let value = |index: Option<usize>| -> Option<f32> {
            let raw = bytes(layout.value_at(index?), 4)?;
            let value = f32::from_le_bytes(raw.try_into().ok()?);
            // Afterburner marks a reading it could not take with the
            // largest number there is.
            (value.is_finite() && value < f32::MAX).then_some(value)
        };
        Some(Stats {
            gpu_temp: value(layout.gpu_temp),
            cpu_temp: value(layout.cpu_temp),
            fps: value(layout.fps),
            gpu_load: value(layout.gpu_load),
        })
    }

    /// Lets go of the block.
    pub fn close(&mut self) {
        use windows::Win32::Foundation::{CloseHandle, HANDLE};
        use windows::Win32::System::Memory::{MEMORY_MAPPED_VIEW_ADDRESS, UnmapViewOfFile};
        if let Some((mapping, address, _)) = self.open.take() {
            // SAFETY: the view and the handle were made by `open_block` and
            // are released exactly once.
            unsafe {
                let _ = UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS {
                    Value: address as *mut _,
                });
                let _ = CloseHandle(HANDLE(mapping as *mut _));
            }
        }
        self.layout = None;
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.close();
    }
}

/// Opens Afterburner's block for reading: the mapping's handle and the
/// address and length of a view of it.
fn open_block() -> Option<(isize, usize, usize)> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Memory::{
        FILE_MAP_READ, MEMORY_BASIC_INFORMATION, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile,
        VirtualQuery,
    };
    use windows::core::w;
    // SAFETY: the mapping is opened for reading only; a view that cannot be
    // measured is released again at once.
    unsafe {
        let mapping = OpenFileMappingW(FILE_MAP_READ.0, false, w!("MAHMSharedMemory")).ok()?;
        let view = MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, 0);
        let mut about = MEMORY_BASIC_INFORMATION::default();
        let known = !view.Value.is_null()
            && VirtualQuery(
                Some(view.Value),
                &mut about,
                std::mem::size_of::<MEMORY_BASIC_INFORMATION>(),
            ) != 0;
        if !known {
            if !view.Value.is_null() {
                let _ = UnmapViewOfFile(view);
            }
            let _ = CloseHandle(mapping);
            return None;
        }
        Some((
            mapping.0 as isize,
            view.Value as usize,
            about.RegionSize.min(LARGEST),
        ))
    }
}

/// The line the pill shows, kept up to date by [`watch`]. `None` while no
/// game is drawing or Afterburner is not running.
pub type Line = std::sync::Arc<std::sync::Mutex<Option<String>>>;

/// The owner's choice to show the readings at all, shared with the thread
/// that reads them.
static ENABLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Switches the readings on or off. While off, nothing is read.
pub fn set_enabled(enabled: bool) {
    if ENABLED.swap(enabled, std::sync::atomic::Ordering::Relaxed) != enabled {
        crate::quiet::ring();
    }
}

/// How long the reading thread waits before its next read: once a second
/// while a game is drawing, every three seconds otherwise to notice one
/// starting, and not at all (`None`: until it is woken) while the readings
/// cannot be seen, because they are switched off or the pill is hidden.
pub fn next_read(wanted: bool, in_game: bool) -> Option<std::time::Duration> {
    match (wanted, in_game) {
        (false, _) => None,
        (true, true) => Some(std::time::Duration::from_secs(1)),
        (true, false) => Some(std::time::Duration::from_secs(3)),
    }
}

/// Starts a thread that keeps the readings up to date on the schedule of
/// [`next_read`]. `visible` says whether the pill can be seen. `changed` is
/// called only when the line to show is different and can be seen, so
/// nothing is drawn for a reading that has not moved.
pub fn watch(
    visible: impl Fn() -> bool + Send + 'static,
    changed: impl Fn() + Send + 'static,
) -> Line {
    let line = Line::default();
    let shared = line.clone();
    crate::quiet::spawn("tiddy-readings", move || {
        crate::quiet::background_thread();
        let doorbell = crate::quiet::Doorbell::new();
        let mut reader = Reader::default();
        loop {
            let wanted = ENABLED.load(std::sync::atomic::Ordering::Relaxed) && visible();
            let now = if wanted {
                crate::quiet::count(crate::quiet::Source::ReadingsRead);
                reader
                    .read()
                    .filter(Stats::in_game)
                    .map(|stats| {
                        let shown = SHOWN.load(std::sync::atomic::Ordering::Relaxed);
                        stats.line_of(Shown::from_bits(shown))
                    })
                    .filter(|line| !line.is_empty())
            } else {
                // Nothing can be seen: let go of the block, and forget the
                // line so an old one never shows when the pill comes back.
                reader.close();
                None
            };
            let in_game = now.is_some();
            if let Ok(mut shown) = shared.lock()
                && *shown != now
            {
                *shown = now;
                drop(shown);
                if wanted {
                    changed();
                }
            }
            doorbell.wait(next_read(wanted, in_game));
        }
    });
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(entries: &[(&str, f32)]) -> Vec<u8> {
        let (header, size) = (32_usize, VALUE_AT + 16);
        let mut block = vec![0_u8; header + entries.len() * size];
        block[0..4].copy_from_slice(&SIGNATURE.to_le_bytes());
        block[8..12].copy_from_slice(&(header as u32).to_le_bytes());
        block[12..16].copy_from_slice(&(entries.len() as u32).to_le_bytes());
        block[16..20].copy_from_slice(&(size as u32).to_le_bytes());
        for (index, (name, value)) in entries.iter().enumerate() {
            let at = header + index * size;
            block[at..at + name.len()].copy_from_slice(name.as_bytes());
            block[at + VALUE_AT..at + VALUE_AT + 4].copy_from_slice(&value.to_le_bytes());
        }
        block
    }

    #[test]
    fn the_three_readings_are_found_by_name() {
        let stats = parse(&block(&[
            ("GPU1 temperature", 64.0),
            ("GPU2 temperature", 40.0),
            ("GPU1 usage", 99.0),
            ("CPU1 temperature", 50.0),
            ("CPU temperature", 66.4),
            ("Framerate", 143.6),
        ]))
        .unwrap();
        assert_eq!(stats.gpu_temp, Some(64.0));
        assert_eq!(stats.cpu_temp, Some(66.4));
        assert_eq!(stats.fps, Some(143.6));
        assert!(stats.in_game());
        assert_eq!(stats.line(), "64\u{b0} \u{b7} 66\u{b0} \u{b7} 144 fps");
    }

    #[test]
    fn the_owner_chooses_which_readings_show_and_the_order_stays() {
        let stats = parse(&block(&[
            ("GPU1 temperature", 64.0),
            ("GPU1 usage", 97.6),
            ("CPU temperature", 66.0),
            ("Framerate", 144.0),
        ]))
        .unwrap();
        let all = Shown {
            gpu_load: true,
            ..Shown::default()
        };
        assert_eq!(
            stats.line_of(all),
            "64\u{b0} \u{b7} 66\u{b0} \u{b7} 98% \u{b7} 144 fps"
        );
        let only_fps = Shown {
            gpu_temp: false,
            cpu_temp: false,
            gpu_load: false,
            fps: true,
        };
        assert_eq!(stats.line_of(only_fps), "144 fps");
        // The frame rate still says a game is running when it is not shown.
        assert!(stats.in_game());
        // The choice survives being packed for the reading thread.
        assert_eq!(Shown::from_bits(all.bits()), all);
        assert_eq!(Shown::default().bits(), 0b1011);
    }

    #[test]
    fn readings_that_are_missing_or_could_not_be_taken_are_left_out() {
        let stats = parse(&block(&[("GPU temperature", 55.0), ("Framerate", f32::MAX)])).unwrap();
        assert_eq!(stats.gpu_temp, Some(55.0));
        assert_eq!(stats.fps, None);
        assert!(!stats.in_game());
        assert_eq!(stats.line(), "55\u{b0}");
        // No game drawing: the frame rate reads zero.
        assert!(!parse(&block(&[("Framerate", 0.0)])).unwrap().in_game());
    }

    #[test]
    fn the_layout_points_at_each_readings_value() {
        let whole = block(&[
            ("Fan speed", 40.0),
            ("Framerate", 120.0),
            ("GPU1 temperature", 61.0),
        ]);
        let layout = Layout::find(&whole).unwrap();
        assert_eq!(layout.fps, Some(1));
        assert_eq!(layout.gpu_temp, Some(2));
        assert_eq!(layout.cpu_temp, None);
        let at = layout.value_at(1);
        assert_eq!(f32::from_le_bytes(whole[at..at + 4].try_into().unwrap()), 120.0);
        assert_eq!(layout.length(), whole.len());
    }

    #[test]
    fn readings_are_read_only_while_they_can_be_seen() {
        use std::time::Duration;
        assert_eq!(next_read(false, true), None);
        assert_eq!(next_read(false, false), None);
        assert_eq!(next_read(true, true), Some(Duration::from_secs(1)));
        assert_eq!(next_read(true, false), Some(Duration::from_secs(3)));
    }

    #[test]
    fn a_block_that_is_not_afterburners_or_is_cut_short_gives_nothing() {
        assert_eq!(parse(&[]), None);
        assert_eq!(parse(&[0_u8; 64]), None);
        let whole = block(&[("GPU temperature", 55.0), ("CPU temperature", 60.0)]);
        assert_eq!(parse(&whole[..whole.len() - 8]), None);
    }
}
