//! "Open with" candidate apps and launch wrappers: `NSWorkspace` on macOS, the Shell's
//! `IAssocHandler`s on Windows (`open_with_windows.rs`). The rest of this header is macOS's.
//!
//! Two responsibilities:
//! - **Listing candidates** for one or more selected rows via `URLsForApplicationsToOpenURL:`
//!   (macOS 12+; older macOS gets the single default app from `URLForApplicationToOpenURL:`).
//!   Multi-selection picks the intersection of per-row candidate lists. A folder is asked about
//!   at its own path, so a folder, or files and folders together, get the apps that open every
//!   one of them (#772). Results are cached per `CacheKey` (a file's lowercased extension, or
//!   "a folder") for the session and invalidated when an app launches or terminates. The
//!   remembered "Send to" apps (`send_to/`) ride along in `OpenWithMenu::send_to`, and
//!   `OpenWithMenu::add_send_to` keeps any app out of the candidates that's already there.
//! - **Launching** the chosen app with the full selection via
//!   `openURLs:withApplicationAtURL:configuration:completionHandler:` (one launch, multi-URL).
//!
//! Threading: `URLsForApplicationsToOpenURL:` is a synchronous LaunchServices call. On
//! cloud-stub files it descends into FileProvider XPC, which can blow rayon's 2 MB stack.
//! We use dedicated 8 MB-stack OS threads (same pattern as `sync_status.rs`).

use std::path::{Path, PathBuf};

/// Metadata for one candidate app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppCandidate {
    /// The app's bundle id (macOS) or handler id (Windows).
    pub bundle_id: String,
    /// The name to show.
    pub display_name: String,
    /// Where the app is.
    pub app_path: PathBuf,
    /// Pre-rasterized RGBA icon for the "Open with" item (`menu/context_menu_icons.rs`).
    /// `None` if the app has no `CFBundleIconFile` or its `.icns` couldn't be parsed.
    pub icon: Option<AppIcon>,
    /// Whether this is the app the OS opens the (first) file in by default, which the menu
    /// marks "(default)". macOS always lists its default first; Windows marks it only when it
    /// can tell which handler it is.
    pub is_default: bool,
}

/// Why an "Open with" launch didn't go ahead. Typed so nothing reads a sentence; a caller
/// that tells the user words the variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum OpenWithLaunchError {
    /// No row has a file an app can open (no native path at all).
    #[error("no row has a path an app can open")]
    NoPath,
    /// Windows: a row's path has no plain spelling another app reads as this same file (past
    /// 259 characters, a name ending in a dot or space, a device name like `CON`). Nothing
    /// launched.
    #[cfg_attr(
        not(target_os = "windows"),
        allow(dead_code, reason = "only Windows apps need the plain spelling")
    )]
    #[error("a row's path has no plain spelling")]
    NoPlainPath,
    /// The OS was asked and took nothing (macOS: the app's path isn't a URL).
    #[error("the OS took nothing")]
    NotLaunched,
    /// A row only a route serves (inside an archive) is a folder: no app reads one, and the
    /// read-only copy that stands in for a file can't stand in for it. Nothing launched.
    #[error("a folder only a route serves can't be handed to an app")]
    RoutedFolder,
}

/// The name a toast calls the app at `app_path` (an "Open with" row's launch target) by: the
/// bundle name without `.app` on macOS, the name the Shell listed it under on Windows.
pub fn app_display_name(app_path: &Path) -> String {
    #[cfg(target_os = "windows")]
    if let Some(name) = windows_imp::listed_name(app_path) {
        return name;
    }
    app_path.file_stem().map_or_else(
        || app_path.display().to_string(),
        |stem| stem.to_string_lossy().into_owned(),
    )
}

/// RGBA icon bytes plus dimensions, sized for a macOS context-menu item (32 px, shown at
/// 16 pt).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppIcon {
    /// Four bytes a pixel, row by row.
    pub rgba: Vec<u8>,
    /// In pixels.
    pub width: u32,
    /// In pixels.
    pub height: u32,
}

/// "Open with" data for a (possibly multi-) selection.
// DEFAULT-OK: an empty candidate list says "no app can open every file in this
// selection", which is exactly what an empty intersection means.
#[derive(Clone, Debug, Default)]
pub struct OpenWithChoices {
    /// Apps that can open every file in the selection. First entry is the OS default
    /// (the default of the first selected file).
    pub candidates: Vec<AppCandidate>,
}

/// Picks the apps that appear in *every* per-file candidate list, preserving the order
/// from the first list. Pure function for testing.
pub(crate) fn intersect_candidate_lists(lists: &[Vec<PathBuf>]) -> Vec<PathBuf> {
    let Some(first) = lists.first() else {
        return Vec::new();
    };
    if lists.len() == 1 {
        return first.clone();
    }
    first
        .iter()
        .filter(|p| lists[1..].iter().all(|list| list.contains(p)))
        .cloned()
        .collect()
}

/// Lowercased extension (without the dot), or `None` if the file has none: a file's key in
/// macOS's candidate cache, and the open rules' key.
pub(crate) fn extension_cache_key(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
}

#[cfg(target_os = "macos")]
#[path = "open_with_macos.rs"]
mod imp;

#[cfg(target_os = "macos")]
pub use imp::{
    OpenWithMenu, apps_changed_generation, compute_open_with_menu, counts_as_on_this_disk, default_app_name,
    installed_app_path, open_paths_with, read_app_display_name, read_bundle_identifier, start_invalidation_observer,
};
#[cfg(target_os = "macos")]
pub(crate) use imp::{
    alias_target, app_icon_data_url, default_app_for_file, find_rule_app, installed_app_on_this_disk,
};

#[cfg(target_os = "windows")]
#[path = "open_with_windows.rs"]
mod windows_imp;

#[cfg(target_os = "windows")]
pub(crate) use windows_imp::shell_handlers_windows;
#[cfg(target_os = "windows")]
pub use windows_imp::{choose_another_app, compute_open_with_choices, open_paths_with};

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn intersect_single_list_passes_through() {
        let lists = vec![vec![PathBuf::from("/A.app"), PathBuf::from("/B.app")]];
        assert_eq!(
            intersect_candidate_lists(&lists),
            vec![PathBuf::from("/A.app"), PathBuf::from("/B.app")]
        );
    }

    #[test]
    fn intersect_preserves_first_list_order() {
        let lists = vec![
            vec![
                PathBuf::from("/A.app"),
                PathBuf::from("/B.app"),
                PathBuf::from("/C.app"),
            ],
            vec![
                PathBuf::from("/B.app"),
                PathBuf::from("/A.app"),
                PathBuf::from("/D.app"),
            ],
        ];
        // A and B are in both; A comes first in the first list, so A first.
        assert_eq!(
            intersect_candidate_lists(&lists),
            vec![PathBuf::from("/A.app"), PathBuf::from("/B.app")]
        );
    }

    #[test]
    fn intersect_empty_when_no_overlap() {
        let lists = vec![vec![PathBuf::from("/A.app")], vec![PathBuf::from("/B.app")]];
        assert!(intersect_candidate_lists(&lists).is_empty());
    }

    #[test]
    fn intersect_empty_input() {
        assert!(intersect_candidate_lists(&[]).is_empty());
    }

    #[test]
    fn intersect_with_one_empty_list_yields_empty() {
        let lists = vec![vec![PathBuf::from("/A.app")], vec![]];
        assert!(intersect_candidate_lists(&lists).is_empty());
    }

    #[test]
    fn ext_key_lowercases() {
        assert_eq!(extension_cache_key(Path::new("foo.PNG")).as_deref(), Some("png"));
        assert_eq!(extension_cache_key(Path::new("foo.tar.gz")).as_deref(), Some("gz"));
    }

    #[test]
    fn ext_key_none_for_extensionless() {
        assert!(extension_cache_key(Path::new("Makefile")).is_none());
        assert!(extension_cache_key(Path::new("/path/to/dir")).is_none());
    }
}
