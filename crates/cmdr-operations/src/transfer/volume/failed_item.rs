//! The volume engines' half of `../../carry_on.rs`: what a copy or a move looks at before it goes on
//! without an item that failed, and what it records for it.
//!
//! Who asks is whoever knows the ONE item the failure is about: the merge walk for a leaf and for a
//! folder it couldn't open, the one-pass extract for a member, and the driver's closure for a picked
//! source. ❌ Never a frame further up, which only knows that something in it failed.

use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, PathArithmetic};
use cmdr_fs::os_error::OsErrorClass;
use cmdr_fs::volume::{BackendKind, EntryKind, MountClass, Volume, VolumeError};

use super::super::super::carry_on::{AtItsPlace, FailedItem, SourceLook};
use super::super::super::endings::NotLanded;
use super::super::super::not_sure::UntilSure;
use super::super::super::state::WriteOperationState;
use super::super::super::types::Headed;
use super::super::super::types::{NotSureItem, WriteOperationError};
use super::super::transfer_driver::SourceLeaves;
use super::transfer_error::{PathRole, PathedVolumeError, failed_path_text};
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
    /// Nobody could: the folder itself, or one in it, wouldn't open.
    pub(super) is_uncounted: bool,
    /// Whether it was to replace what has that place.
    pub(super) replaces: bool,
}

/// A leaf's, for the route that writes it [`UntilSure`].
pub(super) fn until_sure<'a>(state: &'a WriteOperationState, source: &AppPath, dest: &AppPath) -> UntilSure<'a> {
    UntilSure::of(&state.carry_on.not_sure, || NotSureItem {
        path: failed_path_text(source),
        is_folder: false,
        place: failed_path_text(dest),
    })
}

impl Ends<'_> {
    /// Whether the operation goes on without `item`, which is then on its list. The caller keeps it
    /// out of every ledger of what was carried.
    pub(super) async fn leaves_out(&self, item: Failed<'_>, error: &PathedVolumeError) -> bool {
        self.leaves_out_as(item, &self.reason_of(&item, error)).await
    }

    /// `error` as the list has it. A read that the drive under the source refused is told apart from
    /// every other failure there ([`WriteOperationError::SourceDamaged`]).
    fn reason_of(&self, item: &Failed<'_>, error: &PathedVolumeError) -> WriteOperationError {
        let reason = error.clone().into_write_error();
        let is_a_read_of_it = error.role == PathRole::Source && *error.path == *item.source && !item.is_folder;
        match reason {
            WriteOperationError::IoError { path, message }
                if is_a_read_of_it && error.error.os_class() == Some(OsErrorClass::Io) && self.is_on_a_drive_here() =>
            {
                WriteOperationError::SourceDamaged { path, message }
            }
            other => other,
        }
    }

    /// Whether the source's own drive answers a read here: a disk of this computer, or an archive on
    /// one. ❗ A server, a phone, and a share the OS mounted pass on what they please, and mean a lost
    /// connection by it too.
    fn is_on_a_drive_here(&self) -> bool {
        match self.source.backend_kind() {
            BackendKind::Local => matches!(self.source.mount_class(), None | Some(MountClass::LocalDisk)),
            BackendKind::Archive => self.source.local_backing_file().is_some(),
            _ => false,
        }
    }

    /// [`Self::leaves_out`] for a route whose failures are the operation's own type.
    pub(super) async fn leaves_out_as(&self, item: Failed<'_>, error: &WriteOperationError) -> bool {
        // ❗ Before the looks: a copy that stops asks its volumes nothing more.
        if !self.state.carry_on.is_on() || self.state.work_stopped() {
            return false;
        }
        let source = match error {
            WriteOperationError::SourceNotFound { .. } => self.look_at_source(item.source).await,
            WriteOperationError::SourceDamaged { .. } => self.look_at_its_drive(item.source).await,
            _ => SourceLook::NotAsked,
        };
        // By what the entry is: a link there is what was there, wherever it leads.
        let stands = self.destination.entry_kind(item.dest).await.is_ok();
        self.state.goes_on_without(FailedItem {
            path: failed_path_text(item.source),
            is_folder: item.is_folder,
            files: item.files,
            is_uncounted: item.is_uncounted,
            place: failed_path_text(item.dest),
            headed: Some(Headed {
                item: item.source.to_owned(),
                place: item.dest.to_owned(),
                // A volume engine makes a folder before it takes up anything in it.
                may_make: 0,
            }),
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
        match self.its_folder_stands(item).await {
            true => SourceLook::OnlyTheItemLeft,
            false => SourceLook::CantTell,
        }
    }

    /// Whether the folder `item` is in answers, on a mount that is still one.
    async fn its_folder_stands(&self, item: &AppPath) -> bool {
        let Some(folder) = item.parent() else {
            return false;
        };
        // A drive that left can leave its mount point behind, an empty folder that stands. Nobody noted
        // which roots were mounts when this began, so any that isn't one now counts as gone.
        let mount = self.source.local_path().and_then(|mount| native_root(&mount));
        if mount.is_some_and(|mount| root_is_listed(&mount) == Some(false)) {
            return false;
        }
        matches!(self.source.entry_kind(folder).await, Ok(EntryKind::Directory))
    }

    /// Whether the drive that couldn't read `item` still answers for it and for its folder. An archive
    /// lists its entries from memory, so there it's the archive's own file that is looked at. ❗ One read
    /// as a single stream has nothing after the spot it broke at, so that's never one entry's failure.
    async fn look_at_its_drive(&self, item: &AppPath) -> SourceLook {
        if let Some(archive) = self.source.local_backing_file() {
            return match self.source.extraction_is_sequential(item) {
                true => SourceLook::CantTell,
                false => self.look_at_a_file(archive).await,
            };
        }
        let is_there = matches!(
            self.source.entry_kind(item).await,
            Ok(EntryKind::File | EntryKind::Symlink)
        );
        match is_there && self.its_folder_stands(item).await {
            true => SourceLook::BothAnswer,
            false => SourceLook::CantTell,
        }
    }

    /// The look at a file of this computer's disk, off the runtime's workers.
    async fn look_at_a_file(&self, file: &std::path::Path) -> SourceLook {
        #[cfg(not(target_family = "wasm"))]
        {
            let file = file.to_path_buf();
            let look = move || match crate::local_disk::is_on_network_mount(&file) {
                true => SourceLook::CantTell,
                false => crate::transfer::failed_local::look_at_its_drive(&file),
            };
            let asked = self.state.scope().host().runtime().spawn_blocking(look).await;
            asked.unwrap_or(SourceLook::CantTell)
        }
        #[cfg(target_family = "wasm")]
        {
            let _ = file;
            SourceLook::CantTell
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
        let reason = self.reason_of(&source, error);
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
        // Without a scan's word on it, a folder's one file stands for whatever it holds.
        let is_uncounted = source.is_folder && !leaves.is_folder;
        let source = Failed {
            files,
            is_uncounted,
            ..source
        };
        if !self.leaves_out_as(source, error).await {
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
                is_uncounted: false,
                replaces: false,
            };
            assert_eq!(ends.leaves_out_as(failed, &missing).await, listed);
        }
    }

    fn unread(source: &AppPath) -> PathedVolumeError {
        let error = VolumeError::io_of_class("unread", OsErrorClass::Io);
        PathedVolumeError::new(PathRole::Source, source, error)
    }

    /// ❗ A file its drive couldn't read, while the drive answers for it, once it has gone, and once the
    /// drive left the mount table.
    #[tokio::test]
    async fn a_file_that_cant_be_read_is_left_out_only_while_its_drive_answers() {
        let dir = TestDir::new("carry-on-volume-silent");
        std::fs::write(dir.join("bad.txt"), "bad").expect("write");
        let host = crate::host::testing::pane_order_host();
        let root = dir.to_str().expect("a UTF-8 path");
        let volume: Arc<dyn Volume> = Arc::new(LocalPosixVolume::local_folder("Stick", root, host));
        let dest = app_path_of(&dir.join("to.txt"));
        for (name, listed, goes_on) in [
            ("bad.txt", true, true),
            ("bad.txt", false, false),
            ("gone.txt", true, false),
        ] {
            let _table = test_hook::answer(move |_| Some(Some(listed)));
            let state = TestOperations::new().new_operation_state(Duration::ZERO).carrying_on();
            let ends = Ends {
                state: &state,
                source: &volume,
                destination: &volume,
            };
            let source = app_path_of(&dir.join(name));
            let failed = Failed {
                source: &source,
                dest: &dest,
                is_folder: false,
                files: 1,
                is_uncounted: false,
                replaces: false,
            };
            assert_eq!(
                ends.leaves_out(failed, &unread(&source)).await,
                goes_on,
                "{name}, {listed}"
            );
        }
    }

    /// An archive lists from memory, so its own file is looked at. ❗ One read as a single stream has
    /// nothing after the spot it broke at.
    #[tokio::test]
    async fn an_entry_that_cant_be_read_is_left_out_of_a_zip_on_a_drive_that_answers() {
        use cmdr_archive::{ArchiveFormat, ArchiveVolume, TarCodec};
        let dir = TestDir::new("carry-on-archive-silent");
        let parent: Arc<dyn Volume> = Arc::new(cmdr_fs::volume::InMemoryVolume::new("disk").with_local_fs_access());
        let remote: Arc<dyn Volume> = Arc::new(cmdr_fs::volume::InMemoryVolume::new("nas"));
        for (name, format, parent, is_there, goes_on) in [
            ("box.zip", ArchiveFormat::Zip, &parent, true, true),
            ("box.zip", ArchiveFormat::Zip, &parent, false, false),
            ("box.zip", ArchiveFormat::Zip, &remote, true, false),
            ("box.tar.gz", ArchiveFormat::Tar(TarCodec::Gzip), &parent, true, false),
        ] {
            let path = dir.join(name);
            match is_there {
                true => std::fs::write(&path, "an archive").expect("write"),
                false => std::fs::remove_file(&path).expect("it goes"),
            }
            let host = cmdr_fs::volume::host::VolumeHost::detached();
            let archive = ArchiveVolume::new_at(Arc::clone(parent), app_path_of(&path), format, host);
            let volume: Arc<dyn Volume> = Arc::new(archive);
            let state = TestOperations::new().new_operation_state(Duration::ZERO).carrying_on();
            let ends = Ends {
                state: &state,
                source: &volume,
                destination: &remote,
            };
            let source = app_path_of(&path.join("bad.txt"));
            let failed = Failed {
                source: &source,
                dest: &source,
                is_folder: false,
                files: 1,
                is_uncounted: false,
                replaces: false,
            };
            assert_eq!(
                ends.leaves_out(failed, &unread(&source)).await,
                goes_on,
                "{name}, there: {is_there}"
            );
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
