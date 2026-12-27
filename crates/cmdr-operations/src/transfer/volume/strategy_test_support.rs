//! Shared fixtures for the `volume/strategy.rs` test suites (`volume/strategy_*_tests.rs`), and
//! the `Volume` / `VolumeReadStream` doubles that are slow, stale, flaky, or wedged.
//!
//! Items are `pub(super)` so the sibling test modules (all children of the
//! `volume::strategy` module) can reach them through `super::test_support::…`. The doubles
//! that yield are `strategy_yield_test_support.rs`'s, and the ones that misbehave on `delete`
//! are `cleanup_test_support.rs`'s.

use super::super::faulty_volume::forward_volume_methods;
use super::*;
use crate::testing::TestOperations;
use cmdr_fs::app_path;
use std::future::Future;
use std::ops::ControlFlow;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use cmdr_fs::entry::FileEntry;
use cmdr_fs::volume::{
    ListingProgress, StreamLength, StreamWriteProgress, StreamWritten, Volume, VolumeError, VolumeReadStream,
};

pub(super) fn make_state(engine: &TestOperations) -> Arc<WriteOperationState> {
    Arc::new(engine.new_operation_state(Duration::from_millis(200)))
}

/// Byte-offset flavor of the shared [`crate::test_support::park_holds_at`],
/// so the copy suites can hand it an `AtomicU64` directly.
pub(super) async fn park_holds_at(seen: &std::sync::atomic::AtomicU64, what: &str) -> u64 {
    crate::test_support::park_holds_at(|| seen.load(Ordering::SeqCst), what).await
}

pub(super) use crate::test_support::PARK_WINDOW;
use cmdr_fs::volume::WriteMode;

// ========================================================================
// Gated chunked source (mid-file pause): a multi-chunk volume copy whose
// stream emits one chunk per test-granted permit, so the controlling task
// holds it at an exact byte offset instead of racing a wall-clock timer.
// ========================================================================

pub(super) const SLOW_CHUNK_SIZE: usize = 64 * 1024;
pub(super) const SLOW_CHUNK_COUNT: usize = 30;

/// A read stream that yields `SLOW_CHUNK_COUNT` chunks of `SLOW_CHUNK_SIZE`
/// bytes, each one costing a permit from the test-owned chunk budget. The test
/// decides exactly how far the copy gets before it perturbs it, so "the pause
/// landed mid-file" is a fact rather than a timing bet.
pub(super) struct SlowChunkedStream {
    pub(super) chunks_left: usize,
    pub(super) fill: u8,
    pub(super) total: u64,
    pub(super) emitted: u64,
    /// Chunk budget: one permit per chunk. A closed semaphore ends the stream.
    pub(super) gate: Arc<tokio::sync::Semaphore>,
}

impl VolumeReadStream for SlowChunkedStream {
    fn next_chunk(&mut self) -> Pin<Box<dyn Future<Output = Option<Result<Vec<u8>, VolumeError>>> + Send + '_>> {
        Box::pin(async move {
            if self.chunks_left == 0 {
                return None;
            }
            match self.gate.acquire().await {
                Ok(permit) => permit.forget(),
                Err(_) => return None,
            }
            self.chunks_left -= 1;
            self.emitted += SLOW_CHUNK_SIZE as u64;
            Some(Ok(vec![self.fill; SLOW_CHUNK_SIZE]))
        })
    }

    fn total_size(&self) -> StreamLength {
        StreamLength::Known(self.total)
    }

    fn bytes_read(&self) -> u64 {
        self.emitted
    }

    fn modified_at(&self) -> Option<std::time::SystemTime> {
        None
    }
}

/// Minimal source volume whose `open_read_stream` returns a `SlowChunkedStream`
/// on the shared chunk budget. Non-local + streaming so `copy_single_path`
/// routes through the streaming pipe (and thus the `CheckpointStream` wrapper).
pub(super) struct SlowSource {
    pub(super) gate: Arc<tokio::sync::Semaphore>,
}

impl Volume for SlowSource {
    cmdr_fs::plain_volume_answers!(plain =>
        delete_directory, resolved_path, backend_kind, links_land_last, listings_end_early, node_identity,
        reached_node, supports_local_fs_access, tells_links_apart, undecided_folder, unlisted_files,
        create_directory_errors_on_existing_dir, flush_writes, unknown_length_files,
    );
    fn name(&self) -> &str {
        "slow-source"
    }
    fn root(&self) -> &AppPath {
        AppPath::from_normalized("/").expect("a canonical literal")
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn list_directory<'a>(
        &'a self,
        _path: &'a AppPath,
        _on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        Box::pin(async { Ok(Vec::new()) })
    }
    fn get_metadata<'a>(
        &'a self,
        _path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<FileEntry, VolumeError>> + Send + 'a>> {
        Box::pin(async { Err(VolumeError::NotSupported) })
    }
    fn exists<'a>(&'a self, _path: &'a AppPath) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(async { true })
    }
    fn is_directory<'a>(
        &'a self,
        _path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<bool, VolumeError>> + Send + 'a>> {
        Box::pin(async { Ok(false) })
    }
    fn supports_streaming(&self) -> bool {
        true
    }
    fn open_read_stream<'a>(
        &'a self,
        _path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn VolumeReadStream>, VolumeError>> + Send + 'a>> {
        let gate = Arc::clone(&self.gate);
        Box::pin(async move {
            Ok(Box::new(SlowChunkedStream {
                chunks_left: SLOW_CHUNK_COUNT,
                fill: 0xCD,
                total: (SLOW_CHUNK_COUNT * SLOW_CHUNK_SIZE) as u64,
                emitted: 0,
                gate,
            }) as Box<dyn VolumeReadStream>)
        })
    }
}

// ========================================================================
// Stale-destination-handle double.
// ========================================================================

/// Destination volume that rejects the first `write_from_stream` with
/// `StaleDestinationHandle` (a re-keyed MTP folder handle) and accepts the
/// second. Proves the transfer engine re-opens the source and retries once
/// rather than surfacing the stale-handle error to the user.
pub(super) struct FailOnceStaleDest {
    pub(super) calls: AtomicUsize,
}

impl Volume for FailOnceStaleDest {
    cmdr_fs::plain_volume_answers!(plain =>
        delete_directory, resolved_path, backend_kind, links_land_last, listings_end_early, node_identity,
        reached_node, supports_local_fs_access, tells_links_apart, undecided_folder, unlisted_files,
        create_directory_errors_on_existing_dir, flush_writes, unknown_length_files,
    );
    fn name(&self) -> &str {
        "fail-once-stale-dest"
    }
    fn root(&self) -> &AppPath {
        AppPath::from_normalized("/").expect("a canonical literal")
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn list_directory<'a>(
        &'a self,
        _path: &'a AppPath,
        _on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        Box::pin(async { Ok(Vec::new()) })
    }
    fn get_metadata<'a>(
        &'a self,
        _path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<FileEntry, VolumeError>> + Send + 'a>> {
        Box::pin(async { Err(VolumeError::NotSupported) })
    }
    fn exists<'a>(&'a self, _path: &'a AppPath) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(async { false })
    }
    fn is_directory<'a>(
        &'a self,
        _path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<bool, VolumeError>> + Send + 'a>> {
        Box::pin(async { Ok(false) })
    }
    fn supports_streaming(&self) -> bool {
        true
    }
    /// Landing a staged write. This double keeps no path-keyed storage, so the
    /// rename is a no-op — but it must report SUCCESS: a `NotSupported` here
    /// would send `stream_pipe_file` down its can't-stage fallback and write the
    /// file twice, which is not what any of these suites are measuring.
    fn rename<'a>(
        &'a self,
        _from: &'a AppPath,
        _to: &'a AppPath,
        _force: bool,
    ) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        Box::pin(async { Ok(()) })
    }
    fn write_from_stream<'a>(
        &'a self,
        _dest: &'a AppPath,
        _mode: WriteMode,
        length: StreamLength,
        _stream: Box<dyn VolumeReadStream>,
        _on_progress: &'a (dyn Fn(StreamWriteProgress) -> ControlFlow<()> + Sync),
    ) -> Pin<Box<dyn Future<Output = Result<StreamWritten, VolumeError>> + Send + 'a>> {
        let Some(size) = length.known() else {
            return Box::pin(async { Err(VolumeError::NotSupported) });
        };
        let attempt = self.calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            if attempt == 0 {
                Err(VolumeError::StaleDestinationHandle("/Documents".to_string()))
            } else {
                Ok(StreamWritten::nothing_refused(size))
            }
        })
    }
}

// ========================================================================
// Flaky destination (the retry suite): fails the first N writes, then works.
// ========================================================================

/// A destination that fails its first `fail_writes` `write_from_stream` calls
/// with `error` and delegates every call after that to a real `InMemoryVolume`.
///
/// Two details make it worth more than a counter:
///
/// - **It leaves litter.** A failing attempt writes the bytes it "received" to
///   the target path and does NOT remove them, so the suite can prove that
///   `StagedWrite::abandon` clears the previous attempt's partial rather than
///   relying on a well-behaved backend to have done it. Real backends do clean up
///   after themselves; a wedged one may not.
/// - **It is a real volume underneath**, so staging, the landing rename, and the
///   final content are all observable end to end.
pub(crate) struct FlakyDest {
    pub(crate) inner: Arc<cmdr_fs::volume::InMemoryVolume>,
    pub(crate) fail_writes: usize,
    pub(crate) error: VolumeError,
    pub(crate) calls: AtomicUsize,
    /// When set, only writes whose target filename STARTS WITH this string are
    /// eligible to fail (a staged write targets `<name>.cmdr-tmp-<uuid>`, so the
    /// prefix is how a test names one child of a merge). `None` ⇒ every write.
    pub(crate) fail_only_named: Option<String>,
}

impl FlakyDest {
    /// A destination that fails `fail_writes` times with `error`, then works.
    pub(crate) fn new(fail_writes: usize, error: VolumeError) -> Arc<Self> {
        Arc::new(Self {
            inner: Arc::new(cmdr_fs::volume::InMemoryVolume::new("flaky-dest").with_space_info(10_000_000, 10_000_000)),
            fail_writes,
            error,
            calls: AtomicUsize::new(0),
            fail_only_named: None,
        })
    }

    /// Narrows the failures to one file, named by the prefix of its final name.
    pub(crate) fn only_for(mut self: Arc<Self>, name: &str) -> Arc<Self> {
        Arc::get_mut(&mut self)
            .expect("the fixture is not shared yet")
            .fail_only_named = Some(name.to_owned());
        self
    }

    pub(crate) fn write_calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    /// Everything sitting in the destination root, by name.
    pub(crate) async fn names(&self) -> Vec<String> {
        self.inner
            .list_directory(app_path!("/"), None)
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|e| e.name.wire().into_owned())
            .collect()
    }

    /// The bytes at `path`, or `None` when nothing is there.
    pub(crate) async fn read(&self, path: &str) -> Option<Vec<u8>> {
        let mut stream = self
            .inner
            .open_read_stream(AppPath::from_normalized(path).expect("a canonical path"))
            .await
            .ok()?;
        let mut buf = Vec::new();
        while let Some(Ok(chunk)) = stream.next_chunk().await {
            buf.extend_from_slice(&chunk);
        }
        Some(buf)
    }
}

impl Volume for FlakyDest {
    forward_volume_methods!(
        inner => name, root, max_concurrent_ops, list_directory, get_metadata, exists, is_directory, create_directory,
        create_directory_all, create_file, delete, rename, get_space_info, open_read_stream,
        create_directory_errors_on_existing_dir, delete_directory, resolved_path, backend_kind, links_land_last,
        listings_end_early, node_identity, reached_node, supports_local_fs_access, tells_links_apart, undecided_folder,
        unlisted_files, flush_writes, unknown_length_files,
    );

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn supports_streaming(&self) -> bool {
        true
    }
    fn write_from_stream<'a>(
        &'a self,
        dest: &'a AppPath,
        mode: WriteMode,
        length: StreamLength,
        mut stream: Box<dyn VolumeReadStream>,
        on_progress: &'a (dyn Fn(StreamWriteProgress) -> ControlFlow<()> + Sync),
    ) -> Pin<Box<dyn Future<Output = Result<StreamWritten, VolumeError>> + Send + 'a>> {
        let dest_app = dest;
        let dest_std = crate::testing::std_view(dest);
        let dest: &Path = &dest_std;
        let Some(size) = length.known() else {
            return Box::pin(async { Err(VolumeError::NotSupported) });
        };
        let eligible = self.fail_only_named.as_ref().is_none_or(|name| {
            dest.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with(name.as_str()))
        });
        let attempt = if eligible {
            self.calls.fetch_add(1, Ordering::SeqCst)
        } else {
            usize::MAX
        };
        Box::pin(async move {
            if attempt >= self.fail_writes {
                return self
                    .inner
                    .write_from_stream(dest_app, mode, StreamLength::Known(size), stream, on_progress)
                    .await;
            }
            // Drain one chunk and leave it on disk, unremoved: a wedged backend
            // that never got to its own cleanup. The suite asserts our staging
            // clears it before the next attempt.
            let mut partial = Vec::new();
            if let Some(Ok(chunk)) = stream.next_chunk().await {
                partial.extend_from_slice(&chunk);
            }
            let _ = self.inner.delete(dest_app).await;
            let _ = self.inner.create_file(dest_app, &partial).await;
            Err(self.error.clone())
        })
    }
}

/// A destination whose FIRST write never returns — the wedge shape that has no
/// deadline anywhere and cost a user a force-quit on 2026-07-31 — and whose
/// second write works normally.
///
/// It is the fixture for the watchdog → retry handoff: nothing about this write
/// will ever produce an error on its own, so the only thing that can end it is
/// the watchdog, and the only thing that can then save the file is the retry.
pub(super) struct WedgedThenWorkingDest {
    pub(super) inner: Arc<cmdr_fs::volume::InMemoryVolume>,
    pub(super) calls: AtomicUsize,
    /// Set once the wedged write has actually been entered, so a test waits on
    /// the state it needs instead of guessing at a duration.
    pub(super) wedged: Arc<AtomicBool>,
}

impl WedgedThenWorkingDest {
    pub(super) fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Arc::new(
                cmdr_fs::volume::InMemoryVolume::new("wedged-dest").with_space_info(10_000_000, 10_000_000),
            ),
            calls: AtomicUsize::new(0),
            wedged: Arc::new(AtomicBool::new(false)),
        })
    }

    pub(super) fn write_calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl Volume for WedgedThenWorkingDest {
    cmdr_fs::plain_volume_answers!(plain =>
        delete_directory, resolved_path, backend_kind, links_land_last, listings_end_early, node_identity,
        reached_node, supports_local_fs_access, tells_links_apart, undecided_folder, unlisted_files,
        create_directory_errors_on_existing_dir, flush_writes, unknown_length_files,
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
    fn supports_streaming(&self) -> bool {
        true
    }
    fn list_directory<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        self.inner.list_directory(path, on_progress)
    }
    fn get_metadata<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<FileEntry, VolumeError>> + Send + 'a>> {
        self.inner.get_metadata(path)
    }
    fn exists<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        self.inner.exists(path)
    }
    fn is_directory<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<bool, VolumeError>> + Send + 'a>> {
        self.inner.is_directory(path)
    }
    fn delete<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        self.inner.delete(path)
    }
    fn rename<'a>(
        &'a self,
        from: &'a AppPath,
        to: &'a AppPath,
        force: bool,
    ) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        self.inner.rename(from, to, force)
    }
    fn open_read_stream<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn VolumeReadStream>, VolumeError>> + Send + 'a>> {
        self.inner.open_read_stream(path)
    }
    fn write_from_stream<'a>(
        &'a self,
        dest: &'a AppPath,
        mode: WriteMode,
        length: StreamLength,
        stream: Box<dyn VolumeReadStream>,
        on_progress: &'a (dyn Fn(StreamWriteProgress) -> ControlFlow<()> + Sync),
    ) -> Pin<Box<dyn Future<Output = Result<StreamWritten, VolumeError>> + Send + 'a>> {
        let Some(size) = length.known() else {
            return Box::pin(async { Err(VolumeError::NotSupported) });
        };
        let attempt = self.calls.fetch_add(1, Ordering::SeqCst);
        let wedged = Arc::clone(&self.wedged);
        Box::pin(async move {
            if attempt > 0 {
                return self
                    .inner
                    .write_from_stream(dest, mode, StreamLength::Known(size), stream, on_progress)
                    .await;
            }
            wedged.store(true, Ordering::SeqCst);
            // Never returns, never errors, never reports a byte. Only the
            // watchdog can end this.
            std::future::pending::<()>().await;
            unreachable!("a pending future never resolves")
        })
    }
}

/// A source whose `open_read_stream` never returns — the `OpeningSource` half of
/// the wedge shape, where a device round trip to open the file hangs before a
/// single byte has moved.
///
/// The serial driver awaits each file directly, so nothing above this can end the
/// wait; only the hard-abort tier can (`volume/strategy_abort_tests.rs`).
pub(super) struct WedgedOpenSource {
    /// Set once the open has actually been entered, so a test waits on the state
    /// it needs instead of guessing at a duration.
    pub(super) opening: Arc<AtomicBool>,
}

impl Volume for WedgedOpenSource {
    cmdr_fs::plain_volume_answers!(plain =>
        delete_directory, resolved_path, backend_kind, links_land_last, listings_end_early, node_identity,
        reached_node, supports_local_fs_access, tells_links_apart, undecided_folder, unlisted_files,
        create_directory_errors_on_existing_dir, flush_writes, unknown_length_files,
    );
    fn name(&self) -> &str {
        "wedged-open-source"
    }
    fn root(&self) -> &AppPath {
        AppPath::from_normalized("/").expect("a canonical literal")
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn list_directory<'a>(
        &'a self,
        _path: &'a AppPath,
        _on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        Box::pin(async { Ok(Vec::new()) })
    }
    fn get_metadata<'a>(
        &'a self,
        _path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<FileEntry, VolumeError>> + Send + 'a>> {
        Box::pin(async { Err(VolumeError::NotSupported) })
    }
    fn exists<'a>(&'a self, _path: &'a AppPath) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(async { true })
    }
    fn is_directory<'a>(
        &'a self,
        _path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<bool, VolumeError>> + Send + 'a>> {
        Box::pin(async { Ok(false) })
    }
    fn supports_streaming(&self) -> bool {
        true
    }
    fn open_read_stream<'a>(
        &'a self,
        _path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn VolumeReadStream>, VolumeError>> + Send + 'a>> {
        let opening = Arc::clone(&self.opening);
        Box::pin(async move {
            opening.store(true, Ordering::SeqCst);
            // Never returns, never errors. Only the hard abort can end this.
            std::future::pending::<()>().await;
            unreachable!("a pending future never resolves")
        })
    }
}

/// A destination that behaves like every real backend does on a COOPERATIVE
/// cancel: it notices through `on_progress`, removes the partial it was writing,
/// and reports `Cancelled` — and it records that it did.
///
/// That self-cleanup is the reason tier 1 exists and the reason writes are NOT
/// raced against `backend_cancel`. `own_cleanup_ran` is what a regression would
/// leave `false`.
pub(super) struct TierOneWitnessDest {
    pub(super) inner: Arc<cmdr_fs::volume::InMemoryVolume>,
    /// Set when the backend removed its own partial after observing the cancel.
    pub(super) own_cleanup_ran: Arc<AtomicBool>,
    /// Bytes handed to the destination so far, so a test can wait on "the write
    /// is really under way" instead of racing it.
    pub(super) written: Arc<std::sync::atomic::AtomicU64>,
}

impl TierOneWitnessDest {
    pub(super) fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Arc::new(
                cmdr_fs::volume::InMemoryVolume::new("tier-one-witness-dest").with_space_info(10_000_000, 10_000_000),
            ),
            own_cleanup_ran: Arc::new(AtomicBool::new(false)),
            written: Arc::new(std::sync::atomic::AtomicU64::new(0)),
        })
    }

    /// Everything sitting in the destination root, by name.
    pub(super) async fn names(&self) -> Vec<String> {
        self.inner
            .list_directory(app_path!("/"), None)
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|e| e.name.wire().into_owned())
            .collect()
    }

    /// Replaces whatever is at `path` with `data`, so a growing write is visible
    /// at the write path chunk by chunk (`InMemoryVolume::create_file` refuses to
    /// overwrite an existing entry).
    async fn publish(&self, path: &Path, data: &[u8]) -> Result<(), VolumeError> {
        let _ = self.inner.delete(&crate::testing::app_path_of(path)).await;
        self.inner.create_file(&crate::testing::app_path_of(path), data).await
    }
}

impl Volume for TierOneWitnessDest {
    forward_volume_methods!(
        inner => name, root, max_concurrent_ops, list_directory, get_metadata, exists, is_directory, create_directory,
        create_directory_all, create_file, delete, rename, get_space_info, open_read_stream,
        create_directory_errors_on_existing_dir, delete_directory, resolved_path, backend_kind, links_land_last,
        listings_end_early, node_identity, reached_node, supports_local_fs_access, tells_links_apart, undecided_folder,
        unlisted_files, flush_writes, unknown_length_files,
    );

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn supports_streaming(&self) -> bool {
        true
    }
    fn write_from_stream<'a>(
        &'a self,
        dest: &'a AppPath,
        _mode: WriteMode,
        length: StreamLength,
        mut stream: Box<dyn VolumeReadStream>,
        on_progress: &'a (dyn Fn(StreamWriteProgress) -> ControlFlow<()> + Sync),
    ) -> Pin<Box<dyn Future<Output = Result<StreamWritten, VolumeError>> + Send + 'a>> {
        let Some(size) = length.known() else {
            return Box::pin(async { Err(VolumeError::NotSupported) });
        };
        Box::pin(async move {
            let dest_app = dest;
            let dest_std = crate::testing::std_view(dest);
            let dest: &Path = &dest_std;
            let mut data: Vec<u8> = Vec::new();
            self.publish(dest, &data).await?;
            while let Some(chunk) = stream.next_chunk().await {
                data.extend_from_slice(&chunk?);
                self.publish(dest, &data).await?;
                self.written.store(data.len() as u64, Ordering::SeqCst);
                if on_progress(StreamWriteProgress::new(data.len() as u64, StreamLength::Known(size))).is_break() {
                    // What every real backend does on a cooperative cancel: drop
                    // the handle and remove the partial it was writing.
                    let _ = self.inner.delete(dest_app).await;
                    self.own_cleanup_ran.store(true, Ordering::SeqCst);
                    return Err(VolumeError::Cancelled("Operation cancelled by user".into()));
                }
            }
            Ok(StreamWritten::nothing_refused(data.len() as u64))
        })
    }
}
