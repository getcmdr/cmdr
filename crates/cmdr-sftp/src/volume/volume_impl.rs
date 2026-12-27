//! The whole `impl Volume`: the capability answers, and one-line delegators to
//! the modules that do the work.
//!
//! Every answer here is deliberate. A default this backend accepts silently is a
//! promise it may not be able to keep, and two of them (`listing_watch_coverage`
//! and `max_concurrent_ops`) are the difference between a stale pane and a
//! serialized transfer.

use cmdr_fs::app_path::AppPath;
use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::log_error::LogError;
use cmdr_fs::metadata::{
    AttributeModel, AttributeState, AttributeWriteError, CarriedMetadata, ClassOutcome, MetadataReport,
};
use cmdr_fs::volume::Presence;
use cmdr_fs::volume::RealPath;
use cmdr_fs::volume::{Answering, Flushed, FolderTwins, FoldersGo, NodeIdentity};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use cmdr_fs::entry::FileEntry;
use cmdr_fs::volume::patching;
use cmdr_fs::volume::scan_walk;
use cmdr_fs::volume::{
    BatchScanResult, CopyScanResult, DirectoryCreation, EntryKind, LaneKey, ListingProgress, MutationEvent, Retirement,
    ScanBoundary, ScanConflict, SignInShape, SourceItemInfo, SpaceInfo, StreamLength, StreamWriteProgress,
    StreamWritten, Volume, VolumeError, VolumeId, VolumeReadStream, WatchCoverage, WriteMode,
};

use tokio_util::sync::CancellationToken;

use super::streams::{READ_WINDOW_DEPTH, SCAN_WINDOW_DEPTH};
use super::{BACKEND, SftpVolume};

impl SftpVolume {
    /// Runs `work`, noticing on the way out if the answer says the session is
    /// gone.
    ///
    /// ❗ Every delegator below that can reach the wire wraps itself in this, and
    /// that is deliberate rather than incidental: with no watcher on this backend,
    /// a dead session is invisible until an operation asks it for something, so
    /// the operations ARE the detector. A delegator added without it leaves a
    /// volume showing as connected until somebody else's call notices
    /// (`reconnect.rs`).
    ///
    /// ❗ The session generation is read BEFORE `work` runs, so a failure is
    /// pinned to the session the call started on: one that a reconnect replaced
    /// meanwhile is old news and moves nothing. The read can only be older than
    /// the session the call actually took (a reconnect installing between the two
    /// reads), which at worst leaves a real loss for the next call to notice,
    /// never a healthy session marked lost.
    pub(super) async fn noting<T>(
        &self,
        work: impl Future<Output = Result<T, VolumeError>> + Send,
    ) -> Result<T, VolumeError> {
        let ran_on = self.inner.connection.generation();
        let outcome = work.await;
        if let Err(error) = &outcome {
            self.note_lost_session(error, ran_on);
        }
        outcome
    }
}

impl SftpVolume {
    /// A file's mode both ways, riding attrs a copy already exchanges (the
    /// read's `fstat`, the upload's date `SETSTAT`), and a folder's
    /// modification date. SFTP v3 has no creation date; the user flags and
    /// xattrs have no field; a folder's mode doesn't travel across volumes
    /// (`DETAILS.md` § "Mode on copies").
    pub const METADATA_CAPS: cmdr_fs::metadata::MetadataCaps = cmdr_fs::metadata::MetadataCaps {
        stores: cmdr_fs::metadata::MetadataClasses::MODE,
        reports: cmdr_fs::metadata::MetadataClasses::MODE,
        folder_stores: cmdr_fs::metadata::MetadataClasses::NONE,
        folder_dates: true,
        staged_flags: cmdr_fs::metadata::UserFlags::NONE,
    };
}

impl Volume for SftpVolume {
    fn name(&self) -> &str {
        &self.name
    }

    fn root(&self) -> &AppPath {
        self.root.app_root()
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    /// The SERVER, not the directory.
    ///
    /// ❗ The trait's default is the volume root, so two volumes opened at
    /// different directories on one server would each run full concurrency
    /// against the same host and the same single SSH connection.
    fn lane_key(&self) -> LaneKey {
        let params = self.inner.params();
        LaneKey::new(format!("sftp:{}:{}:{}", params.host, params.port, params.username))
    }

    /// Read per batch dispatch, ❗ never captured at construction: the trait
    /// default is 1, and a namespace with no row in the app's table gets a
    /// cautious 2.
    fn max_concurrent_ops(&self) -> usize {
        self.inner.host.settings().max_concurrent_operations(BACKEND)
    }

    fn list_directory<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        Box::pin(async move { self.noting(self.list_directory_impl(path, on_progress, None)).await })
    }

    fn list_directory_with_cancel<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
        cancel: Option<&'a CancellationToken>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        Box::pin(async move { self.noting(self.list_directory_impl(path, on_progress, cancel)).await })
    }

    /// `READDIR` goes on until the server says it's the end, and one cut short is an error.
    fn listings_end_early<'a>(&'a self) -> Answering<'a, bool> {
        Box::pin(async { false })
    }

    fn get_metadata<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<FileEntry, VolumeError>> + Send + 'a>> {
        Box::pin(async move { self.noting(self.get_metadata_impl(path)).await })
    }

    /// `SSH_FXP_LSTAT` describes the link itself.
    fn tells_links_apart<'a>(&'a self) -> Answering<'a, Result<bool, VolumeError>> {
        Box::pin(async { Ok(true) })
    }

    /// Kept rather than taken from the trait default: the default routes through
    /// `Volume::get_metadata`, which is `noting`-wrapped, so a bare existence
    /// probe on a dropped link would report a connection transition and drive a
    /// reconnect. An existence question stays a question.
    fn presence<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = Presence> + Send + 'a>> {
        Box::pin(async move { self.presence_impl(path).await })
    }

    /// [`entry_kind`](Volume::entry_kind) settles it by itself.
    fn undecided_folder<'a>(
        &'a self,
        _picked: &'a [AppPathBuf],
        _go: FoldersGo,
    ) -> Answering<'a, Result<Option<FolderTwins>, VolumeError>> {
        Box::pin(async { Ok(None) })
    }

    fn entry_kind<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<EntryKind, VolumeError>> + Send + 'a>> {
        Box::pin(async move { self.noting(self.entry_kind_impl(path)).await })
    }

    fn read_link_target<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Option<PathBuf>, VolumeError>> + Send + 'a>> {
        Box::pin(async move { self.noting(self.read_link_target_impl(path)).await })
    }

    fn parent_for_dot_dot<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<AppPathBuf, VolumeError>> + Send + 'a>> {
        Box::pin(async move { self.noting(self.parent_for_dot_dot_impl(path)).await })
    }

    /// SFTP v3 has no number for a file; [`resolved_path`](Volume::resolved_path) says where a link leads.
    fn reached_node<'a>(&'a self, _path: &'a AppPath) -> Answering<'a, Option<cmdr_fs::file_identity::FileId>> {
        Box::pin(async { None })
    }

    /// Not `noting`-wrapped, as `presence` isn't: "can't say" is an answer here.
    fn resolved_path<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = RealPath> + Send + 'a>> {
        Box::pin(self.resolved_path_impl(path))
    }

    fn can_hold_links(&self) -> bool {
        true
    }

    fn create_symlink<'a>(
        &'a self,
        path: &'a AppPath,
        target: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        Box::pin(async move { self.noting(self.create_symlink_impl(path, target)).await })
    }

    // ── The byte path ────────────────────────────────────────────────

    fn supports_streaming(&self) -> bool {
        true
    }

    /// Bytes stream out over the SFTP channel (`open_read_stream`, `read_range`),
    /// so a server can be the SOURCE of a cross-volume copy.
    ///
    /// ❗ **Implementing the read path does not declare it.** The trait default is
    /// `false`, and `copy_between_volumes` refuses a source that answers `false`
    /// before it opens anything — synchronously, with no log line — while the same
    /// answer reaches the frontend as `VolumeCapabilities.can_export` and greys
    /// out copy-from in the pane. Every method involved works either way, so
    /// nothing but `assert_export_matches_the_bytes_offered` notices.
    fn metadata_caps(&self) -> cmdr_fs::metadata::MetadataCaps {
        Self::METADATA_CAPS
    }

    fn supports_export(&self) -> bool {
        true
    }

    /// The primitive the copy path reads through.
    ///
    /// Behind it is a window of positioned reads, ❗ never the engine's own file
    /// offset: `streams.rs` says what that would cost.
    #[allow(
        clippy::type_complexity,
        reason = "async trait method returns a pinned boxed future by design"
    )]
    fn open_read_stream<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn VolumeReadStream>, VolumeError>> + Send + 'a>> {
        Box::pin(self.noting(async move {
            let stream = self.open_read_stream_impl(path, READ_WINDOW_DEPTH).await?;
            Ok(Box::new(stream) as Box<dyn VolumeReadStream>)
        }))
    }

    /// The person's own links, each copied as the walk meets it.
    fn links_land_last(&self) -> bool {
        false
    }

    /// The stream again from `offset`, once the file's `fstat` still names the
    /// size and date the first one saw (`streams.rs`, best-effort).
    #[allow(
        clippy::type_complexity,
        reason = "async trait method returns a pinned boxed future by design"
    )]
    fn resume_read_stream<'a>(
        &'a self,
        path: &'a AppPath,
        version: &'a cmdr_fs::volume::SourceVersion,
        offset: u64,
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn VolumeReadStream>, VolumeError>> + Send + 'a>> {
        Box::pin(self.noting(async move {
            let stream = self.resume_read_stream_impl(path, version, offset).await?;
            Ok(Box::new(stream) as Box<dyn VolumeReadStream>)
        }))
    }

    /// The background scan's reads, ❗ deliberately narrower than the foreground
    /// window: both share one SSH channel, and a prefetch that fills the channel
    /// window is a pane that waits for it.
    #[allow(
        clippy::type_complexity,
        reason = "async trait method returns a pinned boxed future by design"
    )]
    fn open_read_stream_for_scan<'a>(
        &'a self,
        path: &'a AppPath,
        _size_hint: Option<u64>,
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn VolumeReadStream>, VolumeError>> + Send + 'a>> {
        Box::pin(self.noting(async move {
            let stream = self.open_read_stream_impl(path, SCAN_WINDOW_DEPTH).await?;
            Ok(Box::new(stream) as Box<dyn VolumeReadStream>)
        }))
    }

    /// The positioned read remote-archive browsing runs on.
    #[allow(
        clippy::type_complexity,
        reason = "async trait method returns a pinned boxed future by design"
    )]
    fn read_range<'a>(
        &'a self,
        path: &'a AppPath,
        offset: u64,
        len: usize,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<u8>, VolumeError>> + Send + 'a>> {
        Box::pin(async move { self.noting(self.read_range_impl(path, offset, len)).await })
    }

    // ── The write path ───────────────────────────────────────────────

    /// Every mutation below is implemented, so the panes' New folder, New file,
    /// Rename, and Paste are honestly enabled.
    fn is_writable(&self) -> bool {
        true
    }

    /// ❗ The refusal is `SSH_FXF_EXCL`'s, not a check of ours: `mutation.rs`
    /// says what a stat-then-write would cost.
    fn create_file<'a>(
        &'a self,
        path: &'a AppPath,
        content: &'a [u8],
    ) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        Box::pin(async move { self.noting(self.create_file_impl(path, content)).await })
    }

    fn create_directory<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        Box::pin(async move { self.noting(self.create_directory_impl(path)).await })
    }

    /// ❗ Overridden. The trait default spends one `exists()` round trip per
    /// ancestor before creating anything, which over a 50 ms link is the whole
    /// cost of a deep destination.
    fn create_directory_all<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<DirectoryCreation, VolumeError>> + Send + 'a>> {
        Box::pin(async move { self.noting(self.create_directory_all_impl(path)).await })
    }

    /// `SSH_FXP_MKDIR` refuses an occupied name on every server, so the
    /// folder-merge walker can read `AlreadyExists` as "merge into this one" —
    /// and a remote archive edit takes its ATOMIC swap instead of the
    /// delete-then-rename window, because this answer plus
    /// `posix-rename@openssh.com` on a forced rename is what that fast path is
    /// gated on.
    fn create_directory_errors_on_existing_dir(&self) -> bool {
        true
    }

    /// New names go out composed (NFC); every path still goes out byte for byte,
    /// and only a name Cmdr is creating gets respelled, by the caller that knows
    /// it's creating it. `DETAILS.md` § "New names go out composed".
    fn composes_new_names(&self) -> bool {
        true
    }

    /// The modification date alone: SFTP v3 has no creation date, and the
    /// mode isn't carried yet (`DETAILS.md`). The rest is `NotApplicable`.
    fn apply_metadata<'a>(
        &'a self,
        path: &'a AppPath,
        carried: &'a CarriedMetadata,
        modified: Option<std::time::SystemTime>,
    ) -> Pin<Box<dyn Future<Output = MetadataReport> + Send + 'a>> {
        Box::pin(async move {
            let mut report = MetadataReport::none_applicable(carried, modified);
            if let Some(modified) = modified {
                report.modified = match self.noting(self.set_modified_impl(path, modified)).await {
                    Ok(()) => ClassOutcome::Kept,
                    Err(e) => {
                        log::warn!(
                            "SftpVolume::apply_metadata: {} keeps the server's date, not the source's: {e}",
                            cmdr_fs::log_private::LogPrivate::path(path),
                            e = LogError(&e)
                        );
                        ClassOutcome::Refused
                    }
                };
            }
            report
        })
    }

    /// The mode alone: a POSIX server keeps no flags or DOS attributes a person sets
    /// (`attributes.rs`, `DETAILS.md` § "Changing attributes").
    fn uniform_attribute_model(&self) -> Option<AttributeModel> {
        Some(AttributeModel::POSIX)
    }

    fn read_attributes<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<AttributeState, VolumeError>> + Send + 'a>> {
        Box::pin(async move { self.noting(self.read_attributes_impl(path)).await })
    }

    /// `noting`'s rule, over the write's typed refusal.
    fn write_attributes<'a>(
        &'a self,
        path: &'a AppPath,
        target: &'a AttributeState,
    ) -> Pin<Box<dyn Future<Output = Result<AttributeState, AttributeWriteError>> + Send + 'a>> {
        Box::pin(async move {
            let ran_on = self.inner.connection.generation();
            let outcome = self.write_attributes_impl(path, target).await;
            if let Some(error) = outcome.as_ref().err().and_then(AttributeWriteError::volume_error) {
                self.note_lost_session(error, ran_on);
            }
            outcome
        })
    }

    fn delete<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        Box::pin(async move { self.noting(self.delete_impl(path)).await })
    }

    /// One request, which can't be cut short, so there's nothing to cancel.
    fn delete_directory<'a>(
        &'a self,
        path: &'a AppPath,
        _cancel: Option<&'a CancellationToken>,
    ) -> Answering<'a, Result<(), VolumeError>> {
        Box::pin(async move { self.noting(self.delete_directory_impl(path)).await })
    }

    /// ❗ `force = false` never reaches for `posix-rename@openssh.com`, which is
    /// DEFINED to replace the destination. `mutation.rs` § the two renames.
    fn rename<'a>(
        &'a self,
        from: &'a AppPath,
        to: &'a AppPath,
        force: bool,
    ) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        Box::pin(async move { self.noting(self.rename_impl(from, to, force)).await })
    }

    /// SFTP v3 has no number for a file.
    fn node_identity<'a>(&'a self, _path: &'a AppPath) -> Answering<'a, Result<Option<NodeIdentity>, VolumeError>> {
        Box::pin(async { Ok(None) })
    }

    /// The window an upload runs through. ❗ `write_is_single_shot` keeps its
    /// `false` default, so every write here is staged on a `.cmdr-tmp-*` sibling
    /// and a partial never wears the user's filename.
    fn write_from_stream<'a>(
        &'a self,
        dest: &'a AppPath,
        mode: WriteMode,
        length: StreamLength,
        stream: Box<dyn VolumeReadStream>,
        on_progress: &'a (dyn Fn(StreamWriteProgress) -> ControlFlow<()> + Sync),
    ) -> Pin<Box<dyn Future<Output = Result<StreamWritten, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            self.noting(self.write_from_stream_impl(dest, mode, length, stream, on_progress))
                .await
        })
    }

    /// SFTP v3 has no flush, and `fsync@openssh.com` isn't spent (`DETAILS.md`).
    fn flush_writes(&self) -> Answering<'_, Result<Flushed, VolumeError>> {
        Box::pin(async { Ok(Flushed::ItsWord) })
    }

    fn supports_unknown_length_writes(&self) -> bool {
        true
    }

    /// ❗ There is no watcher here, so this patch is the ONLY thing that keeps a
    /// destination pane honest after a copy.
    fn notify_mutation<'a>(
        &'a self,
        _volume_id: &'a VolumeId,
        parent_path: &'a AppPath,
        mutation: MutationEvent,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move { patching::patch_mutation(self, parent_path, mutation).await })
    }

    // ── Scanning, before a copy runs ─────────────────────────────────

    /// ❗ One listing per DIRECTORY, never a stat per child: over a 50 ms link
    /// that difference is the whole cost of a scan. `scan.rs` says why the
    /// listing cache is off limits here.
    fn scan_for_copy<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<CopyScanResult, VolumeError>> + Send + 'a>> {
        Box::pin(async move { self.noting(scan_walk::scan_one(self, path)).await })
    }

    /// ❗ Overridden for the progress alone. The trait default reports only
    /// between paths, so a single deep source leaves the scan dialog frozen and
    /// the scan watchdog unable to tell a slow walk from a stopped server.
    fn scan_for_copy_batch_with_boundary<'a>(
        &'a self,
        paths: &'a [AppPathBuf],
        boundary: &'a ScanBoundary<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<BatchScanResult, VolumeError>> + Send + 'a>> {
        Box::pin(async move { self.noting(scan_walk::scan_trees(self, paths, boundary)).await })
    }

    /// One listing of the destination, ❗ never one `exists()` per source item.
    fn scan_for_conflicts<'a>(
        &'a self,
        source_items: &'a [SourceItemInfo],
        dest_path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<ScanConflict>, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            self.noting(scan_walk::scan_conflicts(self, source_items, dest_path))
                .await
        })
    }

    /// The server copies for itself where it can, so duplicating a file inside
    /// one server sends no bytes over the link.
    ///
    /// ❗ Answers `NotSupported` on a server without `copy-data@openssh.com`,
    /// which is the caller's signal to stream it the ordinary way.
    fn copy_within<'a>(
        &'a self,
        from: &'a AppPath,
        to: &'a AppPath,
        on_progress: &'a (dyn Fn(u64, u64) -> ControlFlow<()> + Sync),
    ) -> Pin<Box<dyn Future<Output = Result<u64, VolumeError>> + Send + 'a>> {
        Box::pin(async move { self.noting(self.copy_within_impl(from, to, on_progress)).await })
    }

    /// Whether the server has `copy-data` is only known per session, so this
    /// says "ask" and `copy_within` answers for the server.
    fn supports_copy_within(&self) -> bool {
        true
    }

    // ── Lifecycle ────────────────────────────────────────────────────

    /// ❗ Published because the reconnect loop outlives the call that started it,
    /// and the registry needs somewhere to write "you left".
    fn retirement(&self) -> Option<&Retirement> {
        Some(self.inner.connection.retirement())
    }

    /// Retires this instance ❗ without touching the live session.
    ///
    /// A newer instance has taken this volume's id. The server is still there and
    /// everything holding an `Arc` to this one — a running transfer, an open
    /// viewer stream, the indexer — is still using it; tearing the session down
    /// would kill all of them on a connection that is perfectly healthy. What
    /// retires is what belongs to the ID: the connection events and the reconnect
    /// loop, which the successor now owns. The session goes when the last `Arc`
    /// does.
    fn on_superseded(&self) {
        self.inner.connection.retirement().retire();
    }

    /// The volume is leaving the registry: stop reconnecting and let the session
    /// go.
    ///
    /// ❌ No connection event. The frontend learns through `volumes-changed`, and
    /// a `disconnected` alongside it would race that into a banner for a volume
    /// that is no longer in the sidebar.
    fn on_unmount(&self) {
        self.inner.unmounted.store(true, Ordering::Relaxed);
        // ❗ Silently, and that closes the edge as well as skipping the event: an
        // in-flight operation failing a moment from now finds the state already
        // moved, so it can't report a disconnect for a volume that is leaving.
        self.inner.connection.mark_gone_silently();
        // Dropping the transport IS the shutdown, and it needs an async context to
        // take the session out of its lock. Not `Sftp::close()`: it awaits a
        // read task that a `russh` channel never ends, so it hangs forever.
        let inner = Arc::clone(&self.inner);
        inner.host.runtime().clone().spawn(async move {
            inner.session.write().await.take();
        });
    }

    /// Where this session stands, for the switcher dot and the pane's connect
    /// views. The two resting states (`NeedsSignIn`, `NeedsHostKeyApproval`) are
    /// the ones only a person moves forward.
    fn connection_state(&self) -> Option<cmdr_fs::volume::ConnectionState> {
        use crate::volume::ConnectionState;
        use cmdr_fs::volume::ConnectionState as Published;
        Some(match self.inner.connection.state() {
            ConnectionState::Connected => Published::Direct,
            ConnectionState::Disconnected => Published::Disconnected,
            ConnectionState::NeedsCredentials => Published::NeedsSignIn,
            ConnectionState::NeedsHostKeyApproval => Published::NeedsHostKeyApproval,
        })
    }

    /// The installed session's generation, bumped only when a reconnect installs
    /// a rebuilt session (`reconnect.rs`).
    fn connection_generation(&self) -> Option<u64> {
        Some(self.inner.connection.generation())
    }

    fn backend_kind(&self) -> cmdr_fs::volume::BackendKind {
        cmdr_fs::volume::BackendKind::Sftp
    }

    /// Every row carries its size.
    fn unknown_length_files<'a>(&'a self, _path: &'a AppPath) -> Answering<'a, usize> {
        Box::pin(async { 0 })
    }

    /// What an attended sign-in may ask for, ❗ derived from the rung the LAST
    /// dial landed on rather than the first.
    ///
    /// The rung moves under a volume: an ssh-agent identity appearing lifts a
    /// password volume to the agent rung, and one going away drops it back. So
    /// this reads [`SftpVolume::auth_rung`] every time it is asked, and the app
    /// asks it when the banner renders. `DETAILS.md` § "What the banner shows,
    /// per rung".
    fn sign_in_prompt(&self) -> SignInShape {
        self.inner.sign_in_shape()
    }

    /// Rebuilds the session in place, on the terms the auth rung allows
    /// (`reconnect.rs`).
    fn attempt_reconnect<'a>(&'a self) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        Box::pin(self.inner.do_attempt_reconnect())
    }

    /// The attended sign-in, ❗ answered only for the rungs a typed secret can
    /// actually mend: a password, keyboard-interactive, and a passphrase-protected
    /// key file. An agent or an unencrypted key answers `NotSupported`, and the
    /// frontend must not offer the button there. `DETAILS.md` § "Coming back".
    fn reconnect_with_credentials<'a>(
        &'a self,
        sign_in: cmdr_fs::volume::secret_store::SignIn,
    ) -> Pin<Box<dyn Future<Output = Result<cmdr_fs::volume::secret_store::SignedIn, VolumeError>> + Send + 'a>> {
        Box::pin(self.inner.do_reconnect_with_credentials(sign_in))
    }

    /// Files a sign-in that already connected, ❌ without dialing (#603), refused
    /// where the sign-in itself is.
    fn remember_sign_in<'a>(
        &'a self,
        sign_in: cmdr_fs::volume::secret_store::SignIn,
    ) -> Pin<Box<dyn Future<Output = Result<cmdr_fs::volume::secret_store::SignedIn, VolumeError>> + Send + 'a>> {
        Box::pin(self.inner.do_remember_sign_in(sign_in))
    }

    // ── What this backend is, in capability terms ────────────────────

    /// No mount, so no local filesystem path and nothing the OS can open.
    fn supports_local_fs_access(&self) -> bool {
        false
    }

    /// ❗ Answering `true` would let a drag hand Finder a path that resolves to
    /// nothing (or, worse, to a local file of the same name).
    fn paths_are_os_visible(&self) -> bool {
        false
    }

    fn local_path(&self) -> Option<AppPathBuf> {
        None
    }

    /// Every operation is a round trip, so the transfer engine must treat this
    /// as remote work and budget it accordingly.
    fn operations_are_local(&self) -> bool {
        false
    }

    /// ❗ No watcher, so the coverage stays `None` and ❌ nothing here may call
    /// `authoritative_listing`. Claiming a freshness we can't keep is how a
    /// pre-flight scan reuses a stale cache and overwrites a file it thought
    /// wasn't there.
    fn can_watch_listings(&self) -> bool {
        false
    }

    fn listing_watch_coverage(&self, _path: &AppPath) -> WatchCoverage {
        WatchCoverage::None
    }

    /// The volume root's filesystem, or `NotSupported` from a server without
    /// `statvfs@openssh.com` (`DETAILS.md` § "The `Volume` answers").
    fn get_space_info<'a>(&'a self) -> Pin<Box<dyn Future<Output = Result<SpaceInfo, VolumeError>> + Send + 'a>> {
        Box::pin(self.noting(self.space_info_impl(self.root())))
    }

    /// A name the listing leaves out is one no path can hold (`/` in it, or `..`), so no other drive has it.
    fn unlisted_files(&self) -> usize {
        0
    }

    /// The filesystem the destination folder is on, which on a server with
    /// several mounts isn't the root's.
    fn get_space_info_at<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<SpaceInfo, VolumeError>> + Send + 'a>> {
        Box::pin(async move { self.noting(self.space_info_impl(path)).await })
    }

    /// One small round trip per poll, the same cadence as SMB.
    fn space_poll_interval(&self) -> Option<std::time::Duration> {
        Some(std::time::Duration::from_secs(5))
    }
}
