//! Telling the person which files a tag write left alone.

use tauri::{AppHandle, Runtime};
use tauri_specta::Event as _;

use crate::file_system::tags::TagSkip;

/// Tells the person a toggle left some files alone (`tags-skipped`, a warning toast in
/// the main window) and logs each one with its reason. The keyboard command and the
/// context-menu circles both call this; the MCP `tag` tool reports skips in its result.
pub(crate) fn report_skips<R: Runtime>(app: &AppHandle<R>, skipped: &[TagSkip]) {
    if skipped.is_empty() {
        return;
    }
    for skip in skipped {
        log::warn!(
            target: "tags",
            "left the tags on {path:?} unchanged: {}",
            // allowed-log-private: a `TagReadError`, whose `Display` writes its volume error through `LogError`
            skip.reason,
            path = cmdr_fs::log_private::LogPrivate::path(&skip.path)
        );
    }
    let count = u32::try_from(skipped.len()).unwrap_or(u32::MAX);
    if let Err(e) = (crate::window_events::TagsSkipped { count }).emit_to(app, "main") {
        log::warn!(target: "tags", "couldn't tell the main window about {count} skipped files: {e}");
    }
}
