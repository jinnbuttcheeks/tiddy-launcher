//! The graphics card's load and memory, from the counters Windows keeps:
//! the same ones Task Manager shows, for any maker's card.

use std::collections::HashMap;

use windows::Win32::System::Performance::{
    PDH_FMT, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_FMT_LARGE, PDH_HCOUNTER, PDH_HQUERY,
    PDH_MORE_DATA, PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData,
    PdhGetFormattedCounterArrayW, PdhOpenQueryW,
};
use windows::core::{PCWSTR, w};

/// What the card is doing.
#[derive(Debug, Default)]
pub struct Reading {
    /// How busy its busiest part is, in percent. `None` if not known yet.
    pub total: Option<f32>,
    /// The same for each process that uses it.
    pub by_process: HashMap<u32, f32>,
    /// Its own memory: in use, and there is.
    pub memory: Option<(u64, u64)>,
}

/// The open counters, closed again when this is let go.
pub struct Meter {
    query: PDH_HQUERY,
    engines: PDH_HCOUNTER,
    memory: PDH_HCOUNTER,
    /// How much memory the largest card has.
    size: u64,
    /// A load needs two readings.
    ready: bool,
    buffer: Vec<PDH_FMT_COUNTERVALUE_ITEM_W>,
}

impl Meter {
    /// `None` on a PC without these counters.
    pub fn open() -> Option<Self> {
        let mut meter = Self {
            query: PDH_HQUERY::default(),
            engines: PDH_HCOUNTER::default(),
            memory: PDH_HCOUNTER::default(),
            size: card_memory(),
            ready: false,
            buffer: Vec::new(),
        };
        // SAFETY: the query and its counters are closed when `meter` goes.
        unsafe {
            if PdhOpenQueryW(PCWSTR::null(), 0, &mut meter.query) != 0 {
                return None;
            }
            let engines = w!("\\GPU Engine(*)\\Utilization Percentage");
            let memory = w!("\\GPU Adapter Memory(*)\\Dedicated Usage");
            if PdhAddEnglishCounterW(meter.query, engines, 0, &mut meter.engines) != 0
                || PdhAddEnglishCounterW(meter.query, memory, 0, &mut meter.memory) != 0
            {
                return None;
            }
            PdhCollectQueryData(meter.query);
        }
        Some(meter)
    }

    pub fn read(&mut self) -> Reading {
        // SAFETY: the query is open.
        if unsafe { PdhCollectQueryData(self.query) } != 0 {
            return Reading::default();
        }
        let mut reading = Reading::default();
        let mut used = 0;
        // SAFETY: each value is read as the kind that was asked for.
        self.each(self.memory, PDH_FMT_LARGE, |_, value| {
            used = used.max(unsafe { value.largeValue }.max(0) as u64)
        });
        reading.memory = (self.size > 0).then_some((used, self.size));
        let mut engines: Vec<(String, f32)> = Vec::new();
        self.each(self.engines, PDH_FMT_DOUBLE, |name, value| {
            engines.push((name, unsafe { value.doubleValue } as f32));
        });
        if std::mem::replace(&mut self.ready, true) {
            let (total, by_process) = busiest(&engines);
            reading.total = Some(total);
            reading.by_process = by_process;
        }
        reading
    }

    fn each(
        &mut self,
        counter: PDH_HCOUNTER,
        kind: PDH_FMT,
        mut take: impl FnMut(String, &windows::Win32::System::Performance::PDH_FMT_COUNTERVALUE_0),
    ) {
        let item = size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>();
        // Processes come and go between asking for the size and the values.
        for _ in 0..3 {
            let mut bytes = (self.buffer.len() * item) as u32;
            let mut count = 0;
            let into = (bytes > 0).then_some(self.buffer.as_mut_ptr());
            // SAFETY: the buffer is passed with its size. The names lie in
            // the same buffer, behind the values.
            unsafe {
                match PdhGetFormattedCounterArrayW(counter, kind, &mut bytes, &mut count, into) {
                    0 if into.is_some() => {
                        for one in &self.buffer[..count as usize] {
                            // 0 and 1 are the two that say the value is good.
                            if one.FmtValue.CStatus <= 1 {
                                take(
                                    one.szName.to_string().unwrap_or_default(),
                                    &one.FmtValue.Anonymous,
                                );
                            }
                        }
                        return;
                    }
                    PDH_MORE_DATA => {
                        let room = bytes as usize / item + 64;
                        self.buffer.resize_with(room, Default::default);
                    }
                    _ => return,
                }
            }
        }
    }
}

impl Drop for Meter {
    fn drop(&mut self) {
        // SAFETY: the query is this one's own; its counters go with it.
        unsafe {
            PdhCloseQuery(self.query);
        }
    }
}

/// From each process's use of each part of the card, how busy the busiest
/// part is: in all, and for each process. A part is named like
/// `pid_1234_luid_0x00000000_0x0000C1D2_phys_0_eng_3_engtype_3D`.
fn busiest(engines: &[(String, f32)]) -> (f32, HashMap<u32, f32>) {
    let mut parts: HashMap<&str, f32> = HashMap::new();
    let mut by_process: HashMap<u32, f32> = HashMap::new();
    for (name, load) in engines {
        let Some((id, part)) = name
            .strip_prefix("pid_")
            .and_then(|rest| rest.split_once('_'))
        else {
            continue;
        };
        let Ok(id) = id.parse() else { continue };
        *parts.entry(part).or_default() += load;
        let most = by_process.entry(id).or_default();
        *most = most.max(*load);
    }
    let total = parts.into_values().fold(0.0, f32::max);
    (total.min(100.0), by_process)
}

/// The most memory any card in this PC has of its own.
fn card_memory() -> u64 {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
    // SAFETY: the factory and the cards are let go here.
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else {
            return 0;
        };
        (0..)
            .map_while(|at| factory.EnumAdapters1(at).ok())
            .filter_map(|card| card.GetDesc1().ok())
            .map(|card| card.DedicatedVideoMemory as u64)
            .max()
            .unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_busiest_part_counts_and_not_the_sum_of_all() {
        let engines = [
            (
                "pid_7_luid_0x0_0x1_phys_0_eng_0_engtype_3D".to_owned(),
                60.0,
            ),
            (
                "pid_7_luid_0x0_0x1_phys_0_eng_5_engtype_Copy".to_owned(),
                30.0,
            ),
            (
                "pid_8_luid_0x0_0x1_phys_0_eng_0_engtype_3D".to_owned(),
                15.0,
            ),
            ("something else".to_owned(), 99.0),
        ];
        let (total, by_process) = busiest(&engines);
        assert_eq!(total, 75.0);
        assert_eq!((by_process[&7], by_process[&8]), (60.0, 15.0));
        assert_eq!(by_process.len(), 2);
    }
}
