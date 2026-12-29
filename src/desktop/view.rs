//! The real desktop, reached through the Windows shell's folder view.
//!
//! The desktop is a shell folder view owned by Explorer. `IFolderView2`
//! reports each icon's position and the grid spacing, and can place an icon
//! at a point. This is the documented way to arrange desktop icons and needs
//! no admin rights.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    IPersistFile, IServiceProvider, STGM_READ,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    FWF_AUTOARRANGE, IFolderView2, IShellBrowser, IShellFolder, IShellLinkW, IShellView,
    IShellWindows, SHGDN_FORPARSING, SHGDN_NORMAL, SID_STopLevelBrowser, SVGIO_ALLVIEW,
    SVSI_POSITIONITEM, SWC_DESKTOP, SWFO_NEEDDISPATCH, ShellLink, ShellWindows, StrRetToStrW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, SPI_GETWORKAREA, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};
use windows::core::{HSTRING, Interface};

use super::group::IconInfo;
use super::{IconView, Point, Screen};

/// One icon on the desktop.
#[derive(Debug, Clone)]
pub struct DesktopIcon {
    /// What identifies the icon: its full path, or a shell name for items
    /// such as the Recycle Bin.
    pub key: String,
    pub info: IconInfo,
    pub position: Point,
}

/// An owned shell item id, freed when dropped.
struct Pidl(*mut ITEMIDLIST);

impl Drop for Pidl {
    fn drop(&mut self) {
        // SAFETY: the pointer came from the shell's allocator and is freed once.
        unsafe { CoTaskMemFree(Some(self.0.cast())) };
    }
}

/// The desktop's icon view.
pub struct Desktop {
    view: IFolderView2,
    folder: IShellFolder,
    shell_view: IShellView,
}

impl Desktop {
    /// Connects to Explorer's desktop view. `None` if Explorer is not running
    /// or the view cannot be reached.
    pub fn open() -> Option<Self> {
        // SAFETY: COM is initialised on this thread before use, and every
        // interface is obtained through the shell's documented calls.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL).ok()?;
            let mut handle = 0_i32;
            let empty = VARIANT::default();
            let dispatch = windows
                .FindWindowSW(&empty, &empty, SWC_DESKTOP, &mut handle, SWFO_NEEDDISPATCH)
                .ok()?;
            let provider: IServiceProvider = dispatch.cast().ok()?;
            let browser: IShellBrowser = provider.QueryService(&SID_STopLevelBrowser).ok()?;
            let shell_view = browser.QueryActiveShellView().ok()?;
            let view: IFolderView2 = shell_view.cast().ok()?;
            let folder: IShellFolder = view.GetFolder().ok()?;
            Some(Self {
                view,
                folder,
                shell_view,
            })
        }
    }

    /// The ids of every icon in the view.
    fn items(&self) -> Vec<Pidl> {
        // SAFETY: indexes below the reported count are valid, and each
        // returned id is owned by the `Pidl` that wraps it.
        unsafe {
            let count = self.view.ItemCount(SVGIO_ALLVIEW).unwrap_or(0);
            (0..count)
                .filter_map(|index| self.view.Item(index).ok())
                .map(Pidl)
                .collect()
        }
    }

    fn name(&self, item: &Pidl, parsing: bool) -> Option<String> {
        let flags = if parsing {
            SHGDN_FORPARSING
        } else {
            SHGDN_NORMAL
        };
        // SAFETY: the id belongs to this folder, and the returned string is
        // freed after being copied.
        unsafe {
            let mut raw = Default::default();
            self.folder.GetDisplayNameOf(item.0, flags, &mut raw).ok()?;
            let mut text = windows::core::PWSTR::null();
            StrRetToStrW(&mut raw, Some(item.0), &mut text).ok()?;
            let name = text.to_string().ok();
            CoTaskMemFree(Some(text.as_ptr().cast()));
            name
        }
    }

    /// Every icon with what is known about it and where it is.
    pub fn icons(&self) -> Vec<DesktopIcon> {
        self.items()
            .iter()
            .filter_map(|item| {
                let key = self.name(item, true)?;
                let name = self.name(item, false).unwrap_or_default();
                // SAFETY: the id belongs to this view.
                let position = unsafe { self.view.GetItemPosition(item.0) }.ok()?;
                Some(DesktopIcon {
                    info: describe(&key, name),
                    key,
                    position: (position.x, position.y),
                })
            })
            .collect()
    }

    /// The distance between icons on the desktop's grid.
    pub fn spacing(&self) -> Point {
        let mut spacing = POINT::default();
        // SAFETY: `spacing` is a valid, writable POINT.
        let _ = unsafe { self.view.GetSpacing(&mut spacing) };
        (spacing.x.max(1), spacing.y.max(1))
    }

    /// True when Windows' "Auto arrange icons" is on, which would undo any
    /// position Tiddy sets.
    pub fn auto_arrange(&self) -> bool {
        // SAFETY: the call takes no arguments and returns the view's flags.
        let flags = unsafe { self.view.GetCurrentFolderFlags() }.unwrap_or(0);
        flags & FWF_AUTOARRANGE.0 as u32 != 0
    }

    /// The primary display's work area (the display minus the taskbar) as
    /// `(left, top, right, bottom)` in the view's own coordinates.
    pub fn work_area(&self) -> Option<(i32, i32, i32, i32)> {
        // SAFETY: both calls write into locals of the right type.
        unsafe {
            let mut work = RECT::default();
            SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                Some((&raw mut work).cast()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
            .ok()?;
            let origin = self.corner()?;
            Some((
                work.left - origin.left,
                work.top - origin.top,
                work.right - origin.left,
                work.bottom - origin.top,
            ))
        }
    }

    /// The view's rectangle on the screen. Icon positions are measured from
    /// its top left corner, which is not the primary display's corner when
    /// another display sits to its left or above it.
    fn corner(&self) -> Option<RECT> {
        let mut view = RECT::default();
        // SAFETY: the call writes into a local of the right type.
        unsafe { GetWindowRect(self.shell_view.GetWindow().ok()?, &mut view) }.ok()?;
        Some(view)
    }

    fn move_to(&self, item: &Pidl, to: Point) -> bool {
        let point = POINT { x: to.0, y: to.1 };
        let ids = [item.0.cast_const()];
        // SAFETY: one id and one point are passed, matching the count of 1.
        unsafe {
            self.view
                .SelectAndPositionItems(1, ids.as_ptr(), Some(&point), SVSI_POSITIONITEM.0 as u32)
                .is_ok()
        }
    }
}

impl IconView for Desktop {
    fn positions(&self) -> Vec<(String, Point)> {
        self.icons()
            .into_iter()
            .map(|icon| (icon.key, icon.position))
            .collect()
    }

    fn place(&mut self, key: &str, to: Point) -> bool {
        self.place_all(&[(key.to_owned(), to)]) == [true]
    }

    fn place_all(&mut self, targets: &[(String, Point)]) -> Vec<bool> {
        // Every question to the view goes to Explorer and back, so the names
        // are asked for once and not again for each icon.
        let mut items: HashMap<String, Pidl> = HashMap::new();
        for item in self.items() {
            if let Some(name) = self.name(&item, true) {
                items.entry(name).or_insert(item);
            }
        }
        targets
            .iter()
            .map(|(key, to)| items.get(key).is_some_and(|item| self.move_to(item, *to)))
            .collect()
    }

    fn screen(&self) -> Option<Screen> {
        let displays = crate::monitors::displays();
        let primary = displays.iter().find(|display| display.primary)?.monitor;
        let origin = self.corner()?;
        Some(Screen {
            origin: (origin.left, origin.top),
            size: (primary.width(), primary.height()),
            percent: (primary.scale * 100.0).round() as u32,
            displays: displays
                .iter()
                .map(|display| display.monitor)
                .map(|m| (m.left, m.top, m.right, m.bottom))
                .collect(),
        })
    }
}

/// Works out what an icon is from its path.
pub(crate) fn describe(key: &str, name: String) -> IconInfo {
    let path = Path::new(key);
    // Shell items such as the Recycle Bin have names starting "::" and are
    // not files.
    if key.starts_with("::") || !path.is_absolute() {
        return IconInfo {
            name,
            ..Default::default()
        };
    }
    let extension = path
        .extension()
        .map(|ext| ext.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let is_folder = path.is_dir();
    IconInfo {
        name,
        is_folder,
        target: (extension == "lnk")
            .then(|| shortcut_target(path))
            .flatten(),
        url: (extension == "url").then(|| url_of(path)).flatten(),
        extension: if is_folder { String::new() } else { extension },
    }
}

/// The address inside a `.url` file.
fn url_of(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    parse_url_file(&text)
}

/// Finds the `URL=` line of an internet shortcut.
pub fn parse_url_file(text: &str) -> Option<String> {
    text.lines()
        .filter_map(|line| line.trim().split_once('='))
        .find(|(key, _)| key.trim().eq_ignore_ascii_case("URL"))
        .map(|(_, value)| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

/// Where a `.lnk` shortcut points, read on whatever thread asks.
pub(crate) fn shortcut_target(path: &Path) -> Option<PathBuf> {
    // SAFETY: COM is initialised on this thread before use, which may be
    // done more than once. The path buffer is passed with its length by the
    // slice.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_ALL).ok()?;
        let file: IPersistFile = link.cast().ok()?;
        file.Load(&HSTRING::from(path.as_os_str()), STGM_READ)
            .ok()?;
        let mut buffer = [0_u16; 1024];
        link.GetPath(&mut buffer, std::ptr::null_mut(), 0).ok()?;
        let length = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
        let target = String::from_utf16_lossy(&buffer[..length]);
        (!target.is_empty()).then(|| PathBuf::from(target))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_files_give_their_address() {
        let text = "[{000214A0-0000-0000-C000-000000000046}]\r\nProp3=19,0\r\n[InternetShortcut]\r\nIDList=\r\nIconIndex=0\r\nURL=steam://rungameid/381210\r\nIconFile=C:\\x.ico\r\n";
        assert_eq!(
            parse_url_file(text).as_deref(),
            Some("steam://rungameid/381210")
        );
    }

    #[test]
    fn url_files_without_an_address_give_none() {
        assert_eq!(
            parse_url_file("[InternetShortcut]\r\nIconIndex=0\r\n"),
            None
        );
        assert_eq!(parse_url_file("URL=\r\n"), None);
        assert_eq!(parse_url_file(""), None);
    }

    #[test]
    fn a_shortcut_is_read_on_a_thread_that_did_nothing_before() {
        let dir = tempfile::tempdir().unwrap();
        let (program, link) = (dir.path().join("game.exe"), dir.path().join("Game.lnk"));
        std::fs::write(&program, b"x").unwrap();
        // SAFETY: COM is initialised on this thread before use, and the
        // strings outlive the calls they are passed to.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let made: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_ALL).unwrap();
            made.SetPath(&HSTRING::from(program.as_os_str())).unwrap();
            let file: IPersistFile = made.cast().unwrap();
            file.Save(&HSTRING::from(link.as_os_str()), true).unwrap();
        }
        let read = std::thread::spawn(move || shortcut_target(&link))
            .join()
            .unwrap();
        assert_eq!(
            read.and_then(|target| target.file_name().map(|name| name.to_owned())),
            Some("game.exe".into())
        );
    }

    #[test]
    fn shell_items_are_not_treated_as_files() {
        let bin = describe(
            "::{645FF040-5081-101B-9F08-00AA002F954E}",
            "Recycle Bin".into(),
        );
        assert_eq!(bin.name, "Recycle Bin");
        assert!(!bin.is_folder);
        assert!(bin.extension.is_empty());
    }
}
