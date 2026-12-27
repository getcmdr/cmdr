//! [`OutageVolume`]'s `impl Volume` and `impl ScanSource`: where the knobs
//! `outage_volume_test_support.rs` arms fire. Every call checks the session
//! first ([`OutageVolume::gate`]), and a drop armed at a call goes off as that
//! call starts, or around it for a rename or a delete.

use super::{Fut, OutageVolume, RenameDrop};
use cmdr_fs::app_path::AppPath;
use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::entry::FileEntry;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::metadata::{
    AttributeRefusal, AttributeState, AttributeWriteError, CarriedMetadata, ClassOutcome, MetadataReport, OwnerIds,
};
use cmdr_fs::volume::{
    BackendKind, BatchScanResult, ConnectionState, CopyScanResult, DirectoryCreation, GivenAccess, LaneKey,
    ListingProgress, NotPublished, PublishOnto, PublishedFile, Retirement, ScanBoundary, ScanConflict, ScanSource,
    SourceItemInfo, SourceVersion, SpaceInfo, StreamLength, StreamWriteProgress, StreamWritten, Volume, VolumeError,
    VolumeReadStream, WriteMode, scan_walk,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// Counts itself into its counter when dropped: held across an await that never
/// resolves, it counts the futures that were abandoned there.
struct CountOnDrop<'a>(&'a AtomicUsize);

impl Drop for CountOnDrop<'_> {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

/// A read stream off the share: counts what it hands out, and drops the
/// session mid-file when armed to (`OutageVolume::drop_mid_read`).
struct WatchedRead {
    inner: Box<dyn VolumeReadStream>,
    drop_after: Option<u64>,
    delivered: u64,
    up: Arc<AtomicBool>,
    reachable: Arc<AtomicBool>,
    switched_off: Arc<AtomicBool>,
    /// Its armed drop is a person's switch.
    drops_by_switch: bool,
    bytes_read: Arc<AtomicU64>,
}

impl VolumeReadStream for WatchedRead {
    fn next_chunk(&mut self) -> Fut<'_, Option<Result<Vec<u8>, VolumeError>>> {
        Box::pin(async move {
            if !self.up.load(Ordering::SeqCst) {
                return Some(Err(session_error(&self.switched_off)));
            }
            if self.drop_after.is_some_and(|after| self.delivered >= after) {
                if self.drops_by_switch {
                    self.switched_off.store(true, Ordering::SeqCst);
                }
                self.reachable.store(false, Ordering::SeqCst);
                self.up.store(false, Ordering::SeqCst);
                return Some(Err(session_error(&self.switched_off)));
            }
            let chunk = self.inner.next_chunk().await;
            if let Some(Ok(bytes)) = &chunk {
                self.delivered += bytes.len() as u64;
                self.bytes_read.fetch_add(bytes.len() as u64, Ordering::SeqCst);
            }
            chunk
        })
    }
    fn total_size(&self) -> StreamLength {
        self.inner.total_size()
    }
    fn bytes_read(&self) -> u64 {
        self.inner.bytes_read()
    }
    fn modified_at(&self) -> Option<std::time::SystemTime> {
        self.inner.modified_at()
    }
    fn metadata(&self, wanted: cmdr_fs::metadata::MetadataClasses) -> CarriedMetadata {
        self.inner.metadata(wanted)
    }
    fn source_version(&self) -> Option<SourceVersion> {
        self.inner.source_version()
    }
}

impl OutageVolume {
    /// `stream`, counted, and armed with the next mid-read drop.
    fn watched(&self, stream: Box<dyn VolumeReadStream>) -> Box<dyn VolumeReadStream> {
        Box::new(WatchedRead {
            inner: stream,
            drop_after: self.drop_mid_read.lock_ignore_poison().take(),
            delivered: 0,
            up: Arc::clone(&self.up),
            reachable: Arc::clone(&self.reachable),
            switched_off: Arc::clone(&self.switched_off),
            drops_by_switch: self.drops_by_switch.load(Ordering::SeqCst),
            bytes_read: Arc::clone(&self.bytes_read),
        })
    }

    /// Whether the session is up: every call checks it first.
    pub(super) fn gate(&self) -> Result<(), VolumeError> {
        if self.up.load(Ordering::SeqCst) {
            Ok(())
        } else {
            Err(self.session_error())
        }
    }

    /// What a call on a session that's gone answers.
    fn session_error(&self) -> VolumeError {
        session_error(&self.switched_off)
    }

    /// Runs `call` (a delete or a rename) under whichever path-armed drop it
    /// meets, each firing once: the plain drop on its side, or the late error
    /// that arrives after someone else reconnected.
    async fn under_path_drops<'a>(
        &'a self,
        path: &Path,
        drop: &Mutex<Option<(PathBuf, RenameDrop)>>,
        stale: Option<&Mutex<Option<(PathBuf, RenameDrop)>>>,
        call: impl Fn() -> Fut<'a, Result<(), VolumeError>>,
    ) -> Result<(), VolumeError> {
        match armed_for(drop, path) {
            Some(RenameDrop::BeforeTheServerSeesIt) => self.go_away(),
            Some(RenameDrop::AfterTheServerPerformsIt) => {
                self.gate()?;
                call().await?;
                self.go_away();
            }
            None => {}
        }
        if let Some(side) = stale.and_then(|stale| armed_for(stale, path)) {
            self.gate()?;
            if side == RenameDrop::AfterTheServerPerformsIt {
                call().await?;
            }
            self.go_away();
            self.reconnected_elsewhere();
            return Err(self.session_error());
        }
        self.gate()?;
        call().await
    }
}

/// [`OutageVolume::session_error`], for a read stream, which outlives the call that
/// opened it.
fn session_error(switched_off: &AtomicBool) -> VolumeError {
    match switched_off.load(Ordering::SeqCst) {
        true => VolumeError::DirectConnectionOff("Testnas".into()),
        false => VolumeError::DeviceDisconnected("the session is down".to_owned().into()),
    }
}

/// Takes the arm in `slot` when it names `path`.
fn armed_for(slot: &Mutex<Option<(PathBuf, RenameDrop)>>, path: &Path) -> Option<RenameDrop> {
    let mut armed = slot.lock_ignore_poison();
    match &*armed {
        Some((at, _)) if at == path => armed.take().map(|(_, side)| side),
        _ => None,
    }
}

impl ScanSource for OutageVolume {
    fn scan_stat<'a>(&'a self, path: &'a AppPath) -> scan_walk::Walking<'a, FileEntry> {
        self.get_metadata(path)
    }

    fn scan_list<'a>(&'a self, path: &'a AppPath) -> scan_walk::Walking<'a, Vec<FileEntry>> {
        self.list_directory(path, None)
    }
}

impl Volume for OutageVolume {
    cmdr_fs::plain_volume_answers!(plain =>
        delete_directory, resolved_path, links_land_last, listings_end_early, node_identity,
        supports_local_fs_access, tells_links_apart, undecided_folder, unlisted_files, flush_writes,
        unknown_length_files,
    );
    fn name(&self) -> &str {
        self.inner.name()
    }
    fn root(&self) -> &AppPath {
        self.inner.root()
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn lane_key(&self) -> LaneKey {
        LaneKey::new(self.lane.clone())
    }
    fn is_writable(&self) -> bool {
        self.inner.is_writable()
    }
    fn supports_streaming(&self) -> bool {
        true
    }
    fn max_concurrent_ops(&self) -> usize {
        self.inner.max_concurrent_ops()
    }
    fn connection_generation(&self) -> Option<u64> {
        Some(self.generation())
    }
    fn backend_kind(&self) -> BackendKind {
        *self.backend.lock_ignore_poison()
    }
    fn connection_state(&self) -> Option<ConnectionState> {
        if self.switched_off.load(Ordering::SeqCst) {
            return Some(ConnectionState::SwitchedOff);
        }
        Some(
            if self.needs_sign_in.load(Ordering::SeqCst) && !self.up.load(Ordering::SeqCst) {
                ConnectionState::NeedsSignIn
            } else if self.up.load(Ordering::SeqCst) {
                ConnectionState::Direct
            } else {
                ConnectionState::Disconnected
            },
        )
    }
    fn retirement(&self) -> Option<&Retirement> {
        Some(&self.retirement)
    }
    /// One it can be told apart by; the tests flip [`OutageVolume::switch_off`] themselves.
    fn hold_same_place(&self) -> Option<cmdr_fs::volume::TransferHold> {
        self.inner.hold_same_place()
    }
    fn off_switch(&self) -> Option<cmdr_fs::volume::OffSwitch> {
        struct NoSession;
        impl cmdr_fs::volume::SwitchesOff for NoSession {
            fn switch_off<'a>(&'a self) -> Fut<'a, ()> {
                Box::pin(async {})
            }
        }
        Some(cmdr_fs::volume::OffSwitch::new(std::sync::Weak::<NoSession>::new()))
    }
    /// Let back in when `successor` serves the same lane, as `cmdr-smb`'s is.
    fn rejoin_as_superseded(&self, successor: &dyn Volume) -> bool {
        if self.switched_off.load(Ordering::SeqCst)
            || !self.retirement.is_retired()
            || successor.lane_key() != self.lane_key()
        {
            return false;
        }
        if self.unmounted.swap(false, Ordering::SeqCst) {
            self.rejoins.fetch_add(1, Ordering::SeqCst);
        }
        true
    }
    fn attempt_reconnect<'a>(&'a self) -> Fut<'a, Result<(), VolumeError>> {
        Box::pin(async move {
            self.reconnect_attempts.fetch_add(1, Ordering::SeqCst);
            if self.switched_off.load(Ordering::SeqCst) {
                return Err(self.session_error());
            }
            if self.unmounted.load(Ordering::SeqCst) {
                return Err(VolumeError::DeviceDisconnected(
                    "the volume was unmounted".to_owned().into(),
                ));
            }
            if self.hang_reconnects.load(Ordering::SeqCst) {
                let _abandoned = CountOnDrop(&self.abandoned_reconnects);
                std::future::pending::<()>().await;
            }
            if self.needs_sign_in.load(Ordering::SeqCst) {
                return Err(VolumeError::PermissionDenied {
                    path: "/".to_owned(),
                    raw_os_error: None,
                });
            }
            if let Some(refusal) = self.session_refusal.lock_ignore_poison().clone() {
                return Err(refusal);
            }
            if self.reachable.load(Ordering::SeqCst) {
                self.bring_the_session_back();
                Ok(())
            } else {
                Err(VolumeError::ConnectionTimeout(
                    "the server didn't answer".to_owned().into(),
                ))
            }
        })
    }
    fn list_directory<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
    ) -> Fut<'a, Result<Vec<FileEntry>, VolumeError>> {
        Box::pin(async move {
            let path_app = path;
            let path_std = crate::testing::std_view(path);
            let path: &Path = &path_std;
            self.listings.lock_ignore_poison().push(path.to_path_buf());
            let armed_here = {
                let mut armed = self.drop_at_listing_of.lock_ignore_poison();
                armed.as_deref() == Some(path) && armed.take().is_some()
            };
            if armed_here {
                self.go_away();
            }
            self.gate()?;
            if self.refuse_listing_of.lock_ignore_poison().as_deref() == Some(path) {
                let path = path.display().to_string();
                return Err(VolumeError::PermissionDenied {
                    path,
                    raw_os_error: None,
                });
            }
            self.inner.list_directory(path_app, on_progress).await
        })
    }
    fn read_attributes<'a>(&'a self, path: &'a AppPath) -> Fut<'a, Result<AttributeState, VolumeError>> {
        Box::pin(async move {
            self.gate()?;
            self.inner.read_attributes(path).await
        })
    }
    fn write_attributes<'a>(
        &'a self,
        path: &'a AppPath,
        target: &'a AttributeState,
    ) -> Fut<'a, Result<AttributeState, AttributeWriteError>> {
        Box::pin(async move {
            self.gate()
                .map_err(|e| AttributeWriteError::untouched(AttributeRefusal::Volume(e)))?;
            self.inner.write_attributes(path, target).await
        })
    }
    fn write_owner<'a>(&'a self, path: &'a AppPath, owner: OwnerIds) -> Fut<'a, Result<AttributeState, VolumeError>> {
        Box::pin(async move {
            self.gate()?;
            self.inner.write_owner(path, owner).await
        })
    }
    fn get_metadata<'a>(&'a self, path: &'a AppPath) -> Fut<'a, Result<FileEntry, VolumeError>> {
        Box::pin(async move {
            let path_app = path;
            let path_std = crate::testing::std_view(path);
            let path: &Path = &path_std;
            let armed_here = {
                let mut armed = self.drop_at_stat_of.lock_ignore_poison();
                match armed.as_mut() {
                    Some((at, skip)) if at.as_path() == path => {
                        if *skip == 0 {
                            armed.take().is_some()
                        } else {
                            *skip -= 1;
                            false
                        }
                    }
                    _ => false,
                }
            };
            if armed_here {
                self.go_away();
            }
            self.gate()?;
            self.inner.get_metadata(path_app).await
        })
    }
    fn exists<'a>(&'a self, path: &'a AppPath) -> Fut<'a, bool> {
        Box::pin(async move { self.gate().is_ok() && self.inner.exists(path).await })
    }
    fn is_directory<'a>(&'a self, path: &'a AppPath) -> Fut<'a, Result<bool, VolumeError>> {
        Box::pin(async move {
            self.gate()?;
            self.inner.is_directory(path).await
        })
    }
    fn create_directory<'a>(&'a self, path: &'a AppPath) -> Fut<'a, Result<(), VolumeError>> {
        Box::pin(async move {
            let path_std = crate::testing::std_view(path);
            self.under_path_drops(&path_std, &self.drop_at_create_of, None, || {
                self.inner.create_directory(path)
            })
            .await
        })
    }
    fn create_directory_all<'a>(&'a self, path: &'a AppPath) -> Fut<'a, Result<DirectoryCreation, VolumeError>> {
        Box::pin(async move {
            if self.drop_at_directory_creation.swap(false, Ordering::SeqCst) {
                self.go_away();
            }
            self.gate()?;
            self.inner.create_directory_all(path).await
        })
    }
    fn create_file<'a>(&'a self, path: &'a AppPath, content: &'a [u8]) -> Fut<'a, Result<(), VolumeError>> {
        Box::pin(async move {
            let path_std = crate::testing::std_view(path);
            self.under_path_drops(&path_std, &self.drop_at_create_of, None, || {
                self.inner.create_file(path, content)
            })
            .await
        })
    }
    fn delete<'a>(&'a self, path: &'a AppPath) -> Fut<'a, Result<(), VolumeError>> {
        Box::pin(async move {
            let path_app = path;
            let path_std = crate::testing::std_view(path);
            let path: &Path = &path_std;
            let refused_here = self.up.load(Ordering::SeqCst) && {
                let mut armed = self.refuse_deletes_of.lock_ignore_poison();
                match armed.as_mut() {
                    Some((held, left)) if held == path && *left > 0 => {
                        *left -= 1;
                        true
                    }
                    _ => false,
                }
            };
            if refused_here {
                return Err(VolumeError::IoError {
                    message: "sharing violation".into(),
                    raw_os_error: None,
                });
            }
            self.under_path_drops(
                path,
                &self.drop_at_delete_of,
                Some(&self.stale_error_at_delete_of),
                || self.inner.delete(path_app),
            )
            .await
        })
    }
    fn rename<'a>(&'a self, from: &'a AppPath, to: &'a AppPath, force: bool) -> Fut<'a, Result<(), VolumeError>> {
        Box::pin(async move {
            let to_app = to;
            let to_std = crate::testing::std_view(to);
            let to: &Path = &to_std;
            let from_app = from;
            let from_std = crate::testing::std_view(from);
            let from: &Path = &from_std;
            let n = self.renames.fetch_add(1, Ordering::SeqCst);
            let armed = *self.drop_at_rename.lock_ignore_poison();
            match armed {
                Some((at, RenameDrop::BeforeTheServerSeesIt)) if at == n => self.go_away(),
                Some((at, RenameDrop::AfterTheServerPerformsIt)) if at == n => {
                    self.gate()?;
                    self.inner.rename(from_app, to_app, force).await?;
                    self.go_away();
                }
                _ => {}
            }
            let stale = *self.stale_error_at_rename.lock_ignore_poison();
            if let Some((at, side)) = stale
                && at == n
            {
                self.gate()?;
                if side == RenameDrop::AfterTheServerPerformsIt {
                    self.inner.rename(from_app, to_app, force).await?;
                }
                self.go_away();
                self.reconnected_elsewhere();
                return Err(self.session_error());
            }
            if let Some(side) = armed_for(&self.drop_at_rename_of, from) {
                if side == RenameDrop::AfterTheServerPerformsIt {
                    self.gate()?;
                    self.inner.rename(from_app, to_app, force).await?;
                }
                self.go_away();
                self.gate()?;
            }
            if let Some(side) = armed_for(&self.stale_error_at_rename_of, from) {
                self.gate()?;
                if side == RenameDrop::AfterTheServerPerformsIt {
                    self.inner.rename(from_app, to_app, force).await?;
                }
                self.go_away();
                self.reconnected_elsewhere();
                return Err(self.session_error());
            }
            self.under_path_drops(to, &self.drop_at_rename_onto, None, || {
                self.inner.rename(from_app, to_app, force)
            })
            .await
        })
    }
    /// `None` while the session is down, as `cmdr-smb` answers it.
    fn reached_node<'a>(&'a self, path: &'a AppPath) -> Fut<'a, Option<cmdr_fs::file_identity::FileId>> {
        Box::pin(async move {
            self.gate().ok()?;
            self.inner.reached_node(path).await
        })
    }
    fn supports_atomic_replace_rename(&self) -> bool {
        self.replaces_atomically.load(Ordering::SeqCst)
    }
    fn supports_copy_within(&self) -> bool {
        self.copies_on_server.load(Ordering::SeqCst)
    }
    fn copy_within<'a>(
        &'a self,
        from: &'a AppPath,
        to: &'a AppPath,
        on_progress: &'a (dyn Fn(u64, u64) -> std::ops::ControlFlow<()> + Sync),
    ) -> Fut<'a, Result<u64, VolumeError>> {
        Box::pin(async move {
            let to_std = crate::testing::std_view(to);
            let to: &Path = &to_std;
            self.gate()?;
            self.server_copies.fetch_add(1, Ordering::SeqCst);
            let stream = self.inner.open_read_stream(from).await?;
            let size = stream.total_size().known().expect("stored files have a known length");
            self.inner
                .write_from_stream(
                    &crate::testing::app_path_of(to),
                    WriteMode::CreateOrReplace,
                    StreamLength::Known(size),
                    stream,
                    &|progress| on_progress(progress.bytes_written, size),
                )
                .await
                .map(|written| written.bytes)
        })
    }
    fn get_space_info<'a>(&'a self) -> Fut<'a, Result<SpaceInfo, VolumeError>> {
        Box::pin(async move {
            if self.drop_at_space_query.swap(false, Ordering::SeqCst) {
                self.go_away();
            }
            self.gate()?;
            self.inner.get_space_info().await
        })
    }
    fn open_read_stream<'a>(&'a self, path: &'a AppPath) -> Fut<'a, Result<Box<dyn VolumeReadStream>, VolumeError>> {
        Box::pin(async move {
            let n = self.opens.fetch_add(1, Ordering::SeqCst);
            if *self.drop_at_open.lock_ignore_poison() == Some(n) {
                self.go_away();
            }
            self.gate()?;
            let stream = self.inner.open_read_stream(path).await?;
            Ok(self.watched(stream))
        })
    }
    fn resume_read_stream<'a>(
        &'a self,
        path: &'a AppPath,
        version: &'a SourceVersion,
        offset: u64,
    ) -> Fut<'a, Result<Box<dyn VolumeReadStream>, VolumeError>> {
        Box::pin(async move {
            self.gate()?;
            self.resumed_at.lock_ignore_poison().push(offset);
            let stream = self.inner.resume_read_stream(path, version, offset).await?;
            Ok(self.watched(stream))
        })
    }
    fn scan_for_copy<'a>(&'a self, path: &'a AppPath) -> Fut<'a, Result<CopyScanResult, VolumeError>> {
        Box::pin(async move {
            self.gate()?;
            self.inner.scan_for_copy(path).await
        })
    }
    fn scan_for_copy_batch_with_boundary<'a>(
        &'a self,
        paths: &'a [AppPathBuf],
        boundary: &'a ScanBoundary<'a>,
    ) -> Fut<'a, Result<BatchScanResult, VolumeError>> {
        Box::pin(async move { scan_walk::scan_trees(self, paths, boundary).await })
    }
    fn create_directory_errors_on_existing_dir(&self) -> bool {
        self.inner.create_directory_errors_on_existing_dir()
    }
    fn scan_for_conflicts<'a>(
        &'a self,
        source_items: &'a [SourceItemInfo],
        dest_path: &'a AppPath,
    ) -> Fut<'a, Result<Vec<ScanConflict>, VolumeError>> {
        Box::pin(async move {
            self.gate()?;
            self.inner.scan_for_conflicts(source_items, dest_path).await
        })
    }
    fn write_from_stream<'a>(
        &'a self,
        dest: &'a AppPath,
        mode: WriteMode,
        length: StreamLength,
        stream: Box<dyn VolumeReadStream>,
        on_progress: &'a (dyn Fn(StreamWriteProgress) -> std::ops::ControlFlow<()> + Sync),
    ) -> Fut<'a, Result<StreamWritten, VolumeError>> {
        Box::pin(async move {
            let dest_app = dest;
            let dest_std = crate::testing::std_view(dest);
            let dest: &Path = &dest_std;
            let n = self.writes.fetch_add(1, Ordering::SeqCst);
            self.written.lock_ignore_poison().push(dest.to_path_buf());
            if *self.drop_at_write.lock_ignore_poison() == Some(n) {
                self.go_away();
            }
            self.gate()?;
            let written = self
                .inner
                .write_from_stream(dest_app, mode, length, stream, on_progress)
                .await?;
            if *self.drop_after_write.lock_ignore_poison() == Some(n) {
                if self.drop_cuts_the_stamp.load(Ordering::SeqCst) {
                    let servers_own = crate::rt::wall_now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(0, |since| since.as_secs());
                    self.inner.set_modified_at(dest, Some(servers_own));
                }
                self.go_away();
                return Err(self.session_error());
            }
            Ok(written)
        })
    }
    fn has_access_lists(&self) -> bool {
        self.inner.has_access_lists()
    }
    /// Counted among the writes, so [`Self::drop_at_write`] and [`Self::drop_after_write`] cut it.
    fn write_giving_access<'a>(
        &'a self,
        temp: &'a AppPath,
        mode: WriteMode,
        access_of: &'a AppPath,
        length: StreamLength,
        stream: Box<dyn VolumeReadStream>,
        on_progress: &'a (dyn Fn(StreamWriteProgress) -> std::ops::ControlFlow<()> + Sync),
    ) -> Fut<'a, Result<GivenAccess, NotPublished>> {
        Box::pin(async move {
            let n = self.writes.fetch_add(1, Ordering::SeqCst);
            self.written.lock_ignore_poison().push(crate::testing::std_view(temp));
            if *self.drop_at_write.lock_ignore_poison() == Some(n) {
                self.go_away();
            }
            self.gate()?;
            let given = self
                .inner
                .write_giving_access(temp, mode, access_of, length, stream, on_progress)
                .await?;
            if *self.drop_after_write.lock_ignore_poison() == Some(n) {
                self.go_away();
                return Err(self.session_error().into());
            }
            Ok(given)
        })
    }
    /// Counted among the writes, so [`Self::drop_at_write`] and [`Self::drop_after_write`] cut it.
    fn publish_whole<'a>(
        &'a self,
        path: &'a AppPath,
        onto: PublishOnto<'a>,
        length: StreamLength,
        stream: Box<dyn VolumeReadStream>,
        on_progress: &'a (dyn Fn(StreamWriteProgress) -> std::ops::ControlFlow<()> + Sync),
    ) -> Fut<'a, Result<PublishedFile, NotPublished>> {
        Box::pin(async move {
            let n = self.writes.fetch_add(1, Ordering::SeqCst);
            self.written.lock_ignore_poison().push(crate::testing::std_view(path));
            if *self.drop_at_write.lock_ignore_poison() == Some(n) {
                self.go_away();
            }
            self.gate()?;
            let landed = self
                .inner
                .publish_whole(path, onto, length, stream, on_progress)
                .await?;
            if *self.drop_after_write.lock_ignore_poison() == Some(n) {
                self.go_away();
                return Err(self.session_error().into());
            }
            Ok(landed)
        })
    }
    fn publishes_writes_whole(&self) -> bool {
        self.whole_publish.load(Ordering::SeqCst)
    }
    fn apply_metadata<'a>(
        &'a self,
        path: &'a AppPath,
        carried: &'a CarriedMetadata,
        modified: Option<std::time::SystemTime>,
    ) -> Fut<'a, MetadataReport> {
        Box::pin(async move {
            let path_app = path;
            let path_std = crate::testing::std_view(path);
            let path: &Path = &path_std;
            let armed_here = {
                let mut armed = self.drop_at_apply_metadata_of.lock_ignore_poison();
                armed.as_deref() == Some(path) && armed.take().is_some()
            };
            if armed_here {
                self.go_away();
            }
            let refused_here = self.refuse_metadata_of.lock_ignore_poison().as_deref() == Some(path);
            if self.gate().is_err() || refused_here {
                return MetadataReport::uniform(carried, modified, ClassOutcome::Refused);
            }
            self.inner.apply_metadata(path_app, carried, modified).await
        })
    }
}
