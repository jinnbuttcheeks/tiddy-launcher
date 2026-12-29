//! The displays, in pixels, and where the pill goes on each.

/// One display: its rectangle on the desktop in pixels, and its scale
/// (1.5 for 150 %).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Monitor {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
    pub scale: f32,
}

impl Monitor {
    pub fn width(&self) -> i32 {
        self.right - self.left
    }

    pub fn height(&self) -> i32 {
        self.bottom - self.top
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }

    /// The pixel rectangle `(x, y, width, height)` of a window of `size`
    /// points hung from the top centre of this display. A window larger
    /// than the display is cut down to it.
    pub fn top_centre(&self, size: (f32, f32)) -> (i32, i32, i32, i32) {
        let width = ((size.0 * self.scale).round() as i32).min(self.width());
        let height = ((size.1 * self.scale).round() as i32).min(self.height());
        (
            self.left + (self.width() - width) / 2,
            self.top,
            width,
            height,
        )
    }

    /// True when the point is on this display's top edge, within a strip
    /// `width` points wide at its centre: where the pill's sliver sits.
    pub fn at_top_centre(&self, x: i32, y: i32, width: f32) -> bool {
        let (left, top, strip, _) = self.top_centre((width, 1.0));
        y >= top && y <= top + 1 && x >= left && x < left + strip
    }
}

/// What Windows calls a display, such as `\\.\DISPLAY1`. It stays the same
/// when the display's resolution, scale or place on the desktop changes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Name(pub [u16; 32]);

impl std::fmt::Debug for Name {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let end = self.0.iter().position(|unit| *unit == 0).unwrap_or(self.0.len());
        f.write_str(&String::from_utf16_lossy(&self.0[..end]))
    }
}

/// A display by its name, with what it is like at the moment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Display {
    pub name: Name,
    pub primary: bool,
    pub monitor: Monitor,
}

/// The display something that belongs on `home` goes on: that one while it
/// is there, and otherwise the primary one.
pub fn intended(displays: &[Display], home: Option<Name>) -> Option<Display> {
    let named = home.and_then(|home| displays.iter().find(|display| display.name == home));
    named
        .or_else(|| displays.iter().find(|display| display.primary))
        .or_else(|| displays.first())
        .copied()
}

/// A display other than the primary one, if there is one.
pub fn second() -> Option<Monitor> {
    second_display().map(|display| display.monitor)
}

/// As [`second`], with its name.
pub fn second_display() -> Option<Display> {
    displays().into_iter().find(|display| !display.primary)
}

/// Every display that is part of the desktop.
pub fn all() -> Vec<Monitor> {
    displays().into_iter().map(|display| display.monitor).collect()
}

/// Test hook: displays that stand in for the real ones.
static PRETEND: std::sync::Mutex<Option<Vec<Display>>> = std::sync::Mutex::new(None);

/// Test hook: has everything believe that the display `name` is `monitor`,
/// or with `None` that all are as they are. Changes nothing in Windows.
pub fn pretend(name: Name, monitor: Option<Monitor>) {
    if let Ok(mut pretend) = PRETEND.lock() {
        *pretend = None;
        if let Some(monitor) = monitor {
            let mut displays = real();
            for display in displays.iter_mut().filter(|display| display.name == name) {
                display.monitor = monitor;
            }
            *pretend = Some(displays);
        }
    }
}

/// Every display that is part of the desktop, by name, as Windows has them
/// at this moment.
pub fn displays() -> Vec<Display> {
    match PRETEND.lock() {
        Ok(pretend) if pretend.is_some() => pretend.clone().unwrap_or_default(),
        _ => real(),
    }
}

fn real() -> Vec<Display> {
    use windows::Win32::Foundation::{LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{
        EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW,
    };
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    use windows::core::BOOL;

    unsafe extern "system" fn each(
        monitor: HMONITOR,
        _: HDC,
        rect: *mut RECT,
        found: LPARAM,
    ) -> BOOL {
        // SAFETY: Windows passes a valid rectangle, and `found` is the
        // pointer to the list given to EnumDisplayMonitors below, which
        // outlives the enumeration.
        unsafe {
            let found = &mut *(found.0 as *mut Vec<Display>);
            let rect = *rect;
            let (mut dpi, mut dpi_y) = (96_u32, 96_u32);
            let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y);
            let mut about = MONITORINFOEXW::default();
            about.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
            let known = GetMonitorInfoW(monitor, (&raw mut about).cast::<MONITORINFO>()).as_bool();
            /// `MONITORINFOF_PRIMARY`.
            const PRIMARY: u32 = 1;
            found.push(Display {
                name: Name(about.szDevice),
                primary: if known {
                    about.monitorInfo.dwFlags & PRIMARY != 0
                } else {
                    (rect.left, rect.top) == (0, 0)
                },
                monitor: Monitor {
                    left: rect.left,
                    top: rect.top,
                    right: rect.right,
                    bottom: rect.bottom,
                    scale: (dpi as f32 / 96.0).max(1.0),
                },
            });
        }
        true.into()
    }

    let mut found: Vec<Display> = Vec::new();
    // SAFETY: the callback only runs during this call and writes only to
    // `found`, which it is given by pointer.
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(each),
            LPARAM(std::ptr::from_mut(&mut found) as isize),
        );
    }
    found
}

/// The display that holds the desktop's origin: the primary one.
pub fn primary(monitors: &[Monitor]) -> Option<Monitor> {
    monitors.iter().copied().find(|monitor| monitor.contains(0, 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAIN: Monitor = Monitor {
        left: 0,
        top: 0,
        right: 3840,
        bottom: 2160,
        scale: 1.5,
    };
    const SIDE: Monitor = Monitor {
        left: -1920,
        top: 540,
        right: 0,
        bottom: 1620,
        scale: 1.0,
    };

    #[test]
    fn a_window_hangs_from_the_top_centre_at_the_displays_own_scale() {
        // 150 by 36 points is 225 by 54 pixels at 150 %.
        assert_eq!(MAIN.top_centre((150.0, 36.0)), (1807, 0, 225, 54));
        assert_eq!(SIDE.top_centre((150.0, 36.0)), (-1035, 540, 150, 36));
        // The panel is cut down to a display too small for it.
        let small = Monitor {
            right: 600,
            bottom: 400,
            scale: 1.0,
            ..MAIN
        };
        assert_eq!(small.top_centre((760.0, 600.0)), (0, 0, 600, 400));
    }

    #[test]
    fn the_strip_at_the_top_centre_is_found_on_each_display() {
        assert!(SIDE.at_top_centre(-960, 540, 150.0));
        assert!(SIDE.at_top_centre(-1035, 541, 150.0));
        assert!(!SIDE.at_top_centre(-1036, 540, 150.0));
        assert!(!SIDE.at_top_centre(-960, 545, 150.0));
        // The same spot is not on the other display's strip.
        assert!(!MAIN.at_top_centre(-960, 540, 150.0));
        assert!(MAIN.at_top_centre(1920, 0, 150.0));
    }

    #[test]
    fn the_primary_display_holds_the_origin() {
        assert_eq!(primary(&[SIDE, MAIN]), Some(MAIN));
        assert_eq!(primary(&[SIDE]), None);
    }
}
