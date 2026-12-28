//! The volume engines' half of `../../carry_on.rs`: what a copy or a move looks at before it goes on
//! without an item that failed, and what it records for it.
//!
//! Who asks is whoever knows the ONE item the failure is about: the merge walk for a leaf and for a
//! folder it couldn't open, the one-pass extract for a member, and the driver's closure for a picked
//! source. ❌ Never a frame further up, which only knows that something in it failed.

use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, PathArithmetic};
use cmdr_fs::volume::{EntryKind, Volume, VolumeError};

use super::super::super::carry_on::{AtItsPlace, FailedItem, SourceLook};
use super::super::super::endings::NotLanded;
use super::super::super::state::WriteOperationState;
use super::super::super::types::WriteOperationError;
use super::super::transfer_driver::SourceLeaves;
use super::transfer_error::{PathedVolumeError, failed_path_text};
use crate::transfer_sides::root_is_listed;
use crate::wire_paths::native_root;

/// Both ends of a transfer, for the looks a failed item needs.
#[derive(Clone, Copy)]
pub(super) struct Ends<'a> {
    pub(super) state: &'a WriteOperationState,
    pub(super) source: &'a Arc<dyn Volume>,
    pub(super) destination: &'a Arc<dyn Volume>,
}

/// An item that failed, as its route knows it.
#[derive(Clone, Copy)]
pub(super) struct Failed<'a> {
    pub(super) source: &'a AppPath,
    /// The place it was to take.
    pub(super) dest: &'a AppPath,
    pub(super) is_folder: bool,
    /// The files a scan counted in a folder. 0 where nobody could.
    pub(super) files: usize,
    /// Whether it was to replace what has that place.
    pub(super) replaces: bool,
}

impl Ends<'_> {
    /// Whether the operation goes on without `item`, which is then on its list. The caller keeps it
    /// out of every ledger of what was carried.
    pub(super) async fn leaves_out(&self, item: Failed<'_>, error: &PathedVolumeError) -> bool {
        self.leaves_out_as(item, &error.clone().into_write_error()).await
    }

    /// [`Self::leaves_out`] for a route whose failures are the operation's own type.
    pub(super) async fn leaves_out_as(&self, item: Failed<'_>, error: &WriteOperationError) -> bool {
        // ❗ Before the looks: a copy that stops asks its volumes nothing more.
        if !self.state.carry_on.is_on() || self.state.work_stopped() {
            return false;
        }
        let source = match error {
            WriteOperationError::SourceNotFound { .. } => self.look_at_source(item.source).await,
            _ => SourceLook::NotAsked,
        };
        // By what the entry is: a link there is what was there, wherever it leads.
        let stands = self.destination.entry_kind(item.dest).await.is_ok();
        self.state.leaves_out(FailedItem {
            path: failed_path_text(item.source),
            is_folder: item.is_folder,
            files: item.files,
            place: failed_path_text(item.dest),
            error,
            source,
            at_its_place: AtItsPlace::of(item.replaces, stands, self.state.placed.named_app(item.dest)),
        })
    }

    /// Whether the picked `source` is a folder, as its route `knows` it or, where nobody told, by a
    /// look, and a file where that fails too. For what the list says of it. ❗ Only once it failed, so an
    /// operation that stops asks nothing more.
    pub(super) async fn is_a_folder(&self, source: &AppPath, knows: Option<bool>) -> bool {
        match knows {
            Some(is_folder) => is_folder,
            None if !self.state.carry_on.is_on() => false,
            None => matches!(self.source.entry_kind(source).await, Ok(EntryKind::Directory)),
        }
    }

    async fn look_at_source(&self, item: &AppPath) -> SourceLook {
        if !matches!(self.source.entry_kind(item).await, Err(VolumeError::NotFound(_))) {
            return SourceLook::CantTell;
        }
        let Some(folder) = item.parent() else {
            return SourceLook::CantTell;
        };
        // A drive that left can leave its mount point behind, an empty folder that stands. Nobody noted
        // which roots were mounts when this began, so any that isn't one now counts as gone.
        let mount = self.source.local_path().and_then(|mount| native_root(&mount));
        if mount.is_some_and(|mount| root_is_listed(&mount) == Some(false)) {
            return SourceLook::CantTell;
        }
        match self.source.entry_kind(folder).await {
            Ok(EntryKind::Directory) => SourceLook::OnlyTheItemLeft,
            _ => SourceLook::CantTell,
        }
    }

    /// [`Self::leaves_out`] for a picked source, as the scan counted it (`leaves`). `landed_any`:
    /// something of it is at the destination, which no failure of the source as a whole leaves, so the
    /// operation stops on it.
    pub(super) async fn leaves_out_source(
        &self,
        source: Failed<'_>,
        leaves: SourceLeaves,
        landed_any: bool,
        error: &PathedVolumeError,
    ) -> bool {
        if landed_any || !self.state.carry_on.is_on() {
            return false;
        }
        let reason = error.clone().into_write_error();
        if !self.leaves_out_source_as(source, leaves, &reason).await {
            return false;
        }
        // A picked file whose bytes don't decode, in an archive read as one stream: that's where the
        // stream broke. ❌ Not a hard link that leads nowhere, which has no bytes and so no size.
        if matches!(error.error, VolumeError::ArchiveDamaged(_))
            && !source.is_folder
            && leaves.bytes > 0
            && self.source.extraction_is_sequential(source.source)
        {
            self.state.carry_on.note_broken_archive(reason);
        }
        true
    }

    /// [`Self::leaves_out_source`] for one nothing was written of yet.
    pub(super) async fn leaves_out_source_as(
        &self,
        source: Failed<'_>,
        leaves: SourceLeaves,
        error: &WriteOperationError,
    ) -> bool {
        let files = if source.is_folder { leaves.files } else { 1 };
        if !self.leaves_out_as(Failed { files, ..source }, error).await {
            return false;
        }
        // The caller counts a source left out whole as one item, and here its files are known.
        let more = files.saturating_sub(1);
        self.state.endings.record(NotLanded::FAILED.ending(0), more);
        true
    }
}

#[cfg(all(test, unix))] // A volume over a scratch folder on the local disk.
mod tests {
    use super::*;
    use crate::testing::{TestOperations, app_path_of};
    use crate::transfer_sides::test_hook;
    use cmdr_fs::testing::TestDir;
    use cmdr_local::LocalPosixVolume;
    use std::time::Duration;

    /// ❗ A drive that left answers like a missing file, over a mount point that still stands.
    #[tokio::test]
    async fn a_missing_file_on_a_mount_that_left_stops_the_operation() {
        let dir = TestDir::new("carry-on-mount-left");
        let root = dir.to_str().expect("a UTF-8 path");
        let host = crate::host::testing::pane_order_host();
        let volume: Arc<dyn Volume> = Arc::new(LocalPosixVolume::local_folder("Stick", root, host));
        let (source, dest) = (app_path_of(&dir.join("gone.txt")), app_path_of(&dir.join("to.txt")));
        let missing = WriteOperationError::SourceNotFound { path: "x".into() };
        for listed in [true, false] {
            let _table = test_hook::answer(move |_| Some(Some(listed)));
            let state = TestOperations::new().new_operation_state(Duration::ZERO).carrying_on();
            let ends = Ends {
                state: &state,
                source: &volume,
                destination: &volume,
            };
            let failed = Failed {
                source: &source,
                dest: &dest,
                is_folder: false,
                files: 1,
                replaces: false,
            };
            assert_eq!(ends.leaves_out_as(failed, &missing).await, listed);
        }
    }

    /// A preview can hand a move its sources without saying what they are.
    #[tokio::test]
    async fn a_picked_folder_no_scan_told_the_kind_of_is_still_listed_as_one() {
        let dir = TestDir::new("carry-on-no-hint");
        std::fs::create_dir(dir.join("photos")).expect("mkdir");
        std::fs::write(dir.join("one.txt"), "one").expect("write");
        let host = crate::host::testing::pane_order_host();
        let root = dir.to_str().expect("a UTF-8 path");
        let volume: Arc<dyn Volume> = Arc::new(LocalPosixVolume::local_folder("Disk", root, host));
        let state = TestOperations::new().new_operation_state(Duration::ZERO).carrying_on();
        let ends = Ends {
            state: &state,
            source: &volume,
            destination: &volume,
        };
        for (name, is_folder) in [("photos", true), ("one.txt", false)] {
            let source = app_path_of(&dir.join(name));
            assert_eq!(ends.is_a_folder(&source, None).await, is_folder, "{name}");
        }
    }
}
