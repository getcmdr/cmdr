//! Telling the person which files a tag write left alone.

use tauri::{AppHandle, Runtime};
use tauri_specta::Event as _;

use crate::file_system::tags::{TagReadError, TagSkip};
use crate::window_events::TagsSkipped;

/// Tells the person a toggle left some files alone (`tags-skipped`, a warning toast in
/// the main window) and logs each one with its reason. The keyboard command and the
/// context-menu circles both call this; the MCP `tag_in_pane` tool reports skips in its result.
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
    let event = skipped_event(skipped);
    if let Err(e) = event.emit_to(app, "main") {
        log::warn!(target: "tags", "couldn't tell the main window about {} skipped files: {e}", skipped.len());
    }
}

/// The files left alone, split by what the person can do about them.
fn skipped_event(skipped: &[TagSkip]) -> TagsSkipped {
    let as_count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    let gone = skipped
        .iter()
        .filter(|skip| matches!(skip.reason, TagReadError::Gone(_)))
        .count();
    TagsSkipped {
        count: as_count(skipped.len() - gone),
        gone: as_count(gone),
    }
}

#[cfg(test)]
mod tests {
    use cmdr_fs::volume::VolumeError;

    use super::*;

    #[test]
    fn a_file_that_is_gone_is_told_apart_from_one_whose_tags_cant_be_read() {
        let skip = |reason| TagSkip {
            path: "/w/a.txt".to_string(),
            reason,
        };
        let event = skipped_event(&[
            skip(TagReadError::from(VolumeError::NotFound("/w/a.txt".into()))),
            skip(TagReadError::Unreadable(VolumeError::NotSupported)),
            skip(TagReadError::Undecodable),
        ]);
        assert_eq!((event.count, event.gone), (2, 1));
    }
}
