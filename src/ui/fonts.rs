//! Fonts, loaded from the Windows font folder at start-up.
//!
//! No font files are bundled. Segoe UI ships with every copy of Windows 11.
//! Characters it does not have, such as Japanese ones or emoji in the name of
//! a song, come from Windows' other fonts, each opened only once a character
//! needs it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use eframe::egui::epaint::text::{FallbackRequest, FontInsert, FontProvider};
use eframe::egui::{self, FontData, FontDefinitions, FontFamily};

/// Family name for semibold text.
pub const SEMIBOLD: &str = "semibold";
/// Family name for bold text.
pub const BOLD: &str = "bold";

fn folder() -> PathBuf {
    std::env::var_os("WINDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| r"C:\Windows".into())
        .join("Fonts")
}

/// Gives `ctx` Tiddy's fonts and the ones they fall back to.
pub fn install(ctx: &egui::Context) {
    ctx.set_fonts(definitions());
    ctx.set_font_providers(
        (0..MOST_FILES)
            .map(|nth| Arc::new(Fallback { nth }) as Arc<dyn FontProvider>)
            .collect(),
    );
}

/// The most files [`files_for`] names.
const MOST_FILES: usize = 4;

/// The fonts of Windows that have `character`, the likeliest first. Not every
/// PC has all of them: some come with a language.
fn files_for(character: char) -> &'static [&'static str] {
    match u32::from(character) {
        // Thai, Lao and Khmer.
        0x0E00..=0x0EFF | 0x1780..=0x17FF | 0x19E0..=0x19FF => &["LeelawUI.ttf"],
        // The scripts of India and Sri Lanka.
        0x0900..=0x0DFF | 0x1CD0..=0x1CFF | 0xA8E0..=0xA8FF => &["Nirmala.ttc", "Nirmala.ttf"],
        // Ethiopic, and other scripts of Africa.
        0x1200..=0x139F | 0x2D30..=0x2DDF | 0x07C0..=0x07FF | 0xA500..=0xA63F => &["ebrima.ttf"],
        // Cherokee and Canadian syllabics.
        0x13A0..=0x167F | 0xAB70..=0xABBF => &["gadugi.ttf"],
        // Korean.
        0x1100..=0x11FF | 0x3130..=0x318F | 0xA960..=0xA97F | 0xAC00..=0xD7FF => {
            &["malgun.ttf", "msyh.ttc"]
        }
        // Chinese and Japanese, and the punctuation and wide letters used
        // with them.
        0x2E80..=0x312F | 0x3190..=0x9FFF | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFFEF => {
            &["YuGothR.ttc", "msyh.ttc", "msjh.ttc", "msgothic.ttc"]
        }
        0x20000..=0x3FFFF => &["msyh.ttc", "msjh.ttc", "simsunb.ttf"],
        // Emoji.
        0x1F000..=0x1FBFF => &["seguiemj.ttf", "seguisym.ttf"],
        // Symbols, and whatever else there is.
        _ => &["seguisym.ttf", "seguiemj.ttf"],
    }
}

/// Offers the font at place `nth` among those for a character. One of these
/// for each place, since each can answer only once.
struct Fallback {
    nth: usize,
}

impl FontProvider for Fallback {
    fn font_for(&self, request: &FallbackRequest<'_>) -> Option<FontInsert> {
        let file = *files_for(request.cluster.chars().next()?).get(self.nth)?;
        Some(FontInsert {
            name: file.to_owned(),
            data: FontData::from_static(mapped(&folder(), file)?),
            families: Vec::new(),
        })
    }
}

/// The contents of one of Windows' fonts, mapped rather than read: they are
/// up to 20 MB each, of which a few characters are used. Stays mapped as long
/// as Tiddy runs, once for each file.
fn mapped(folder: &Path, file: &'static str) -> Option<&'static [u8]> {
    type Files = HashMap<&'static str, Option<&'static [u8]>>;
    static MAPPED: Mutex<Option<Files>> = Mutex::new(None);
    let mut mapped = MAPPED.lock().ok()?;
    *mapped
        .get_or_insert_default()
        .entry(file)
        .or_insert_with(|| map(&folder.join(file)))
}

fn map(path: &Path) -> Option<&'static [u8]> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::Memory::{
        CreateFileMappingW, FILE_MAP_READ, MapViewOfFile, PAGE_READONLY,
    };
    let file = std::fs::File::open(path).ok()?;
    let length = usize::try_from(file.metadata().ok()?.len()).ok()?;
    if length == 0 {
        return None;
    }
    // SAFETY: the view is of the whole file and never taken down, and while
    // it is there Windows lets nobody cut the file short.
    unsafe {
        let mapping = CreateFileMappingW(
            HANDLE(file.as_raw_handle()),
            None,
            PAGE_READONLY,
            0,
            0,
            None,
        )
        .ok()?;
        let view = MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, 0);
        let _ = CloseHandle(mapping);
        (!view.Value.is_null())
            .then(|| std::slice::from_raw_parts(view.Value.cast::<u8>().cast_const(), length))
    }
}

/// Builds the font set. Weights that cannot be read fall back to regular.
fn definitions() -> FontDefinitions {
    let dir = folder();
    let mut fonts = FontDefinitions::empty();
    let mut add = |key: &str, file: &str| -> bool {
        match std::fs::read(dir.join(file)) {
            Ok(bytes) => {
                fonts
                    .font_data
                    .insert(key.to_owned(), Arc::new(FontData::from_owned(bytes)));
                true
            }
            Err(_) => false,
        }
    };
    let regular = add("regular", "segoeui.ttf");
    let semibold = add(SEMIBOLD, "seguisb.ttf");
    let bold = add(BOLD, "segoeuib.ttf");

    let pick = |have: bool, key: &str| -> Vec<String> {
        if have {
            vec![key.to_owned()]
        } else if regular {
            vec!["regular".to_owned()]
        } else {
            Vec::new()
        }
    };
    fonts
        .families
        .insert(FontFamily::Proportional, pick(regular, "regular"));
    fonts
        .families
        .insert(FontFamily::Monospace, pick(regular, "regular"));
    fonts
        .families
        .insert(FontFamily::Name(SEMIBOLD.into()), pick(semibold, SEMIBOLD));
    fonts
        .families
        .insert(FontFamily::Name(BOLD.into()), pick(bold, BOLD));
    fonts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_character_names_a_font_and_not_too_many() {
        for character in (0..=0x10_FFFF).filter_map(char::from_u32) {
            assert!((1..=MOST_FILES).contains(&files_for(character).len()));
        }
    }

    /// Needs the fonts of an ordinary Windows 11.
    #[test]
    fn names_in_other_scripts_and_emoji_are_readable() {
        let ctx = egui::Context::default();
        let has = |ctx: &egui::Context, family: FontFamily, text: &str| {
            let font = egui::FontId::new(16.0, family);
            ctx.fonts_mut(|fonts| fonts.has_glyphs(&font, text))
        };
        let words = "\u{30b2}\u{30fc}\u{30e0}\u{65e5}\u{672c}\u{1f3ae}\u{2605}";
        ctx.set_fonts(definitions());
        ctx.run_ui(Default::default(), |_| {}).textures_delta.clear();
        assert!(!has(&ctx, FontFamily::Proportional, words), "nothing to fall back to");
        install(&ctx);
        ctx.run_ui(Default::default(), |_| {}).textures_delta.clear();
        for family in [FontFamily::Proportional, FontFamily::Name(SEMIBOLD.into())] {
            for character in words.chars() {
                assert!(has(&ctx, family.clone(), &character.to_string()), "{character:?}");
            }
            assert!(has(&ctx, family, "Tiddy"));
        }
    }
}
