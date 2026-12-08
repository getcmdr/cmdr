//! Asking Windows what a single file's cloud state is: its Cloud Files placeholder
//! state (OneDrive and every other sync engine on the Cloud Files API), off the
//! folder's record of the item (`cmdr_fs::cloud_files`). One `FindFirstFileExW`, no
//! provider process, and ❌ never an open of the file, which could hydrate it.
//!
//! No uploading or downloading answer: those live in the sync engine's own
//! process (Explorer asks it through the Shell's property store), and a badge isn't
//! worth a COM round trip per row. A file mid-download reads online-only until its
//! recall bit clears.

use super::super::SyncKnowledge;
use crate::file_system::framework_pool::note_activity;
use cmdr_fs::cloud_files::{PlaceholderState, placeholder_state_at};
use std::path::Path;

pub(crate) fn sync_status_for(path: &Path) -> SyncKnowledge {
    // Names its step first, so a pool thread that never comes back (a drive that
    // stopped answering) says which call it's stuck in.
    note_activity("FindFirstFileExW (Cloud Files state)", &path.to_string_lossy());
    knowledge_of(placeholder_state_at(path))
}

/// A Windows sync root can sit anywhere, so no path shape names its provider.
pub(crate) fn provider_name(_home: &Path, _path: &Path) -> Option<String> {
    None
}

/// The badge knowledge a placeholder state maps to; `None` (the record couldn't be
/// read) is a failure, retried soon.
fn knowledge_of(state: Option<PlaceholderState>) -> SyncKnowledge {
    match state {
        Some(PlaceholderState::NotCloud) => SyncKnowledge::NotCloudManaged,
        Some(PlaceholderState::OnlineOnly) => SyncKnowledge::OnlineOnly,
        Some(PlaceholderState::LocallyAvailable) => SyncKnowledge::Synced,
        Some(PlaceholderState::AlwaysKept) => SyncKnowledge::AlwaysKept,
        None => SyncKnowledge::Indeterminate,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_placeholder_state_maps_to_its_badge() {
        assert_eq!(
            knowledge_of(Some(PlaceholderState::NotCloud)),
            SyncKnowledge::NotCloudManaged
        );
        assert_eq!(
            knowledge_of(Some(PlaceholderState::OnlineOnly)),
            SyncKnowledge::OnlineOnly
        );
        assert_eq!(
            knowledge_of(Some(PlaceholderState::LocallyAvailable)),
            SyncKnowledge::Synced
        );
        assert_eq!(
            knowledge_of(Some(PlaceholderState::AlwaysKept)),
            SyncKnowledge::AlwaysKept
        );
        assert_eq!(knowledge_of(None), SyncKnowledge::Indeterminate);
    }

    #[test]
    fn an_ordinary_file_is_not_cloud_managed() {
        let dir = crate::test_support::TestDir::new("sync-status-windows-plain");
        let file = dir.join("plain.txt");
        std::fs::write(&file, b"x").expect("a plain file");
        assert_eq!(sync_status_for(&file), SyncKnowledge::NotCloudManaged);
    }
}
