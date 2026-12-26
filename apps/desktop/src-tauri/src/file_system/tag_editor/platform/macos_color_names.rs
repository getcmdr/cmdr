//! Every name macOS gives the seven system color tags, in every language it ships, so a "Red"
//! tag Finder wrote as "Piros" on a Hungarian Mac reads as the red tag in Cmdr whatever
//! either app's language is now. Finder writes the color's name in the macOS language at the
//! time of tagging and keeps it, so the current language alone isn't enough. The search dialog's
//! `tag:` example is the one place that wants the current one (`SystemTagColorNames::current_red`).
//!
//! The source is Finder's own string table, `FinderKit.framework`'s `LocalizableMerged.loctable`:
//! keys `TG_COLOR_1` … `TG_COLOR_7` per locale, the exact names Finder writes (verified on macOS
//! 27.2.1: 44 locales, `hu` maps 3 → "Bíbor" and 6 → "Piros", `en_GB` 1 → "Grey"; read with
//! `plistlib`, 2026-12-21). `NSWorkspace.fileLabels` was the other candidate and answers the
//! current language only. Read-only, once; a missing or reshaped table (a private framework can
//! move) reads as none, and the English names still match.

use std::sync::LazyLock;

use super::super::super::SystemTagColorNames;
use super::super::color_names::ColorNames;

/// Finder's string table holding the tag color names.
const FINDER_STRINGS: &str =
    "/System/Library/PrivateFrameworks/FinderKit.framework/Versions/A/Resources/LocalizableMerged.loctable";

static NAMES: LazyLock<ColorNames> = LazyLock::new(|| read(FINDER_STRINGS));

/// Every name macOS uses for each color, and red's in the language this Mac speaks now.
pub(crate) fn system_color_names() -> SystemTagColorNames {
    NAMES.for_languages(&cmdr_os_shell::platform::apple_languages())
}

fn read(path: &str) -> ColorNames {
    let table = plist::Value::from_file(cmdr_fs::native_text::os_path(path)).unwrap_or_else(|_| {
        log::info!(target: "tags", "Finder's tag color names aren't where they were; English names only");
        plist::Value::Dictionary(plist::Dictionary::new())
    });
    ColorNames::in_table(&table)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The real table, where this Mac has it: Hungarian's red is there, and so is the red of a
    /// Mac in Chinese, whose locale the table names its own way.
    #[test]
    fn this_macs_table_knows_piros() {
        let table = read(FINDER_STRINGS);
        let names = table.for_languages(&["hu-HU".to_string()]);
        if names.by_color.iter().all(Vec::is_empty) {
            return; // A macOS without the table: the fallback is the English names.
        }
        assert_eq!(names.current_red.as_deref(), Some("Piros"));
        assert!(
            names.by_color[5].iter().any(|n| n == "Piros"),
            "{:?}",
            names.by_color[5]
        );
        assert!(names.by_color[0].iter().any(|n| n == "Grey"), "{:?}", names.by_color[0]);
        for language in ["zh-Hans-CN", "zh-Hant-TW", "nb-NO", "pt-BR", "de-DE"] {
            let red = table.for_languages(&[language.to_string()]).current_red;
            assert!(red.is_some(), "no red for {language}");
        }
    }
}
