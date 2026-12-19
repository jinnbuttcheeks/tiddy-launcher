//! Fonts, loaded from the Windows font folder at start-up.
//!
//! No font files are bundled. Segoe UI ships with every copy of Windows 11.

use std::sync::Arc;

use eframe::egui::{FontData, FontDefinitions, FontFamily};

/// Family name for semibold text.
pub const SEMIBOLD: &str = "semibold";
/// Family name for bold text.
pub const BOLD: &str = "bold";

/// Builds the font set. Weights that cannot be read fall back to regular.
pub fn definitions() -> FontDefinitions {
    let dir = std::env::var_os("WINDIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| r"C:\Windows".into())
        .join("Fonts");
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
