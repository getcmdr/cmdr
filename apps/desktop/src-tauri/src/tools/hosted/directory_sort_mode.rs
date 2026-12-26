//! The app's answer to the host's folder-placement value: the person's `listing.directorySortMode`
//! setting, read from the stored `settings.json` per call (the frontend owns the setting and
//! persists it there), so `list_dir` places folders the way the panes do. A missing, unreadable,
//! or unknown value reads as the setting's default.

use crate::tools::from_app::from_app;
use cmdr_listing::DirectorySortMode;

/// The setting's stored key.
const KEY: &str = "listing.directorySortMode";

/// The stored mode, or the default.
pub(super) fn read() -> DirectorySortMode {
    (from_app().data_dir_place)()
        .and_then(|dir| std::fs::read_to_string(dir.join("settings.json")).ok())
        .map_or_else(DirectorySortMode::default, |text| from_settings_text(&text))
}

fn from_settings_text(text: &str) -> DirectorySortMode {
    serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .and_then(|settings| serde_json::from_value(settings.get(KEY)?.clone()).ok())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stored_choice_decides_and_anything_else_is_the_default() {
        let read = |text: &str| from_settings_text(text);
        assert_eq!(
            read(r#"{"listing.directorySortMode":"mixedWithFiles"}"#),
            DirectorySortMode::MixedWithFiles
        );
        assert_eq!(
            read(r#"{"listing.directorySortMode":"alwaysByName"}"#),
            DirectorySortMode::AlwaysByName
        );
        for other in [r#"{"listing.directorySortMode":"sideways"}"#, "{}", "not json", ""] {
            assert_eq!(read(other), DirectorySortMode::LikeFiles, "{other}");
        }
    }
}
