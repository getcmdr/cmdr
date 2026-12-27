//! What the yield and pause suites read from: an MTP-shaped source that logs every open and
//! release, the sources that answer for foreground work, and the auto-yield tuning override, which
//! `stream_pipe.rs::auto_yield_tuning()` reads in test builds.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use cmdr_fs::app_path::AppPath;
use cmdr_fs::entry::FileEntry;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::{ListingProgress, StreamLength, Volume, VolumeError, VolumeReadStream};

// ========================================================================
// MTP-shaped "releasing" source (bounded-window park-in-place) doubles.
// ========================================================================

pub(super) const REL_TOTAL: usize = 200 * 1024; // 200 KiB, well over one chunk
pub(super) const REL_CHUNK: usize = 16 * 1024;
pub(super) const REL_CHUNK_DELAY: Duration = Duration::from_millis(4);

/// Records what a `ReleasingSource` did, so a test can assert the stream is
/// opened exactly once (no reopen) and `cancel_and_release` is never called (no
/// release) under the bounded-window park-in-place model.
#[derive(Default)]
pub(super) struct RelLog {
    /// Offsets at which a stream was opened. The bounded-window model opens once
    /// at offset 0 and never reopens, so this should always be `[0]`.
    pub(super) opens: Vec<u64>,
    /// Number of times `cancel_and_release` ran. Should always be 0 now — the
    /// copy wrapper parks in place between windows, never releasing the source.
    pub(super) releases: usize,
}

/// A stream over the synthetic `[offset, REL_TOTAL)` byte range. The byte at
/// absolute position `p` is `(p % 256) as u8`, so the assembled destination can
/// be checked against that pattern regardless of where reopens happened.
pub(super) struct ReleasingStream {
    // `log` and `released` ARE read — in `cancel_and_release` below, reachable via the
    // `dyn VolumeReadStream` vtable (stable compiles them as used). The nightly
    // `cargo-udeps` build mis-flags fields read only inside a boxed async trait-method
    // body as dead, so allow it here rather than fail CI on a toolchain quirk.
    #[allow(dead_code, reason = "read in cancel_and_release; nightly cargo-udeps false positive")]
    pub(super) log: Arc<StdMutex<RelLog>>,
    pub(super) pos: u64, // absolute position of the next byte to emit
    pub(super) emitted_here: u64,
    #[allow(dead_code, reason = "read in cancel_and_release; nightly cargo-udeps false positive")]
    pub(super) released: bool,
    /// Optional test-controlled chunk budget. When `Some`, `next_chunk` consumes
    /// one permit before emitting each chunk, so a test can hold the stream at an
    /// exact byte offset (deterministic pause-point control) instead of racing a
    /// wall-clock timer against the stream. `None` = ungated (the default).
    pub(super) gate: Option<Arc<tokio::sync::Semaphore>>,
}

impl VolumeReadStream for ReleasingStream {
    fn next_chunk(&mut self) -> Pin<Box<dyn Future<Output = Option<Result<Vec<u8>, VolumeError>>> + Send + '_>> {
        Box::pin(async move {
            if self.pos >= REL_TOTAL as u64 {
                return None;
            }
            if let Some(gate) = &self.gate {
                // Wait for the test to release this window; a closed semaphore ends the stream.
                match gate.acquire().await {
                    Ok(permit) => permit.forget(),
                    Err(_) => return None,
                }
            }
            // The modeled cost of an MTP/SMB read window: without it a 200 KiB copy finishes before
            // the controlling task can raise foreground or pause it, so the yield and pause arms
            // would never be exercised.
            // allowed-test-sleep: simulated per-window device latency; the modeled cost, not a wait.
            tokio::time::sleep(REL_CHUNK_DELAY).await;
            let start = self.pos;
            let end = (start + REL_CHUNK as u64).min(REL_TOTAL as u64);
            let chunk: Vec<u8> = (start..end).map(|p| (p % 256) as u8).collect();
            self.pos = end;
            self.emitted_here += chunk.len() as u64;
            Some(Ok(chunk))
        })
    }

    fn total_size(&self) -> StreamLength {
        StreamLength::Known(REL_TOTAL as u64)
    }

    fn bytes_read(&self) -> u64 {
        self.emitted_here
    }

    fn cancel_and_release(&mut self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(async move {
            if !self.released {
                self.released = true;
                self.log.lock_ignore_poison().releases += 1;
            }
        })
    }

    fn modified_at(&self) -> Option<std::time::SystemTime> {
        None
    }
}

/// An MTP-shaped source that serves the offset-pattern stream and counts any
/// `cancel_and_release` — the test-double of `MtpVolume` for the pause tests. It
/// does NOT opt into foreground yield (the default), so it also doubles as the
/// "non-yield-capable source" in `non_mtp_source_never_auto_yields_for_foreground`.
pub(super) struct ReleasingSource {
    pub(super) log: Arc<StdMutex<RelLog>>,
    /// Optional chunk-budget gate handed to every stream this source opens; see
    /// [`ReleasingStream::gate`]. `None` = ungated (the default for most tests).
    pub(super) gate: Option<Arc<tokio::sync::Semaphore>>,
}

impl Volume for ReleasingSource {
    cmdr_fs::plain_volume_answers!(plain =>
        delete_directory, resolved_path, backend_kind, links_land_last, listings_end_early, node_identity,
        reached_node, supports_local_fs_access, tells_links_apart, undecided_folder, unlisted_files,
        create_directory_errors_on_existing_dir, flush_writes, unknown_length_files,
    );
    fn name(&self) -> &str {
        "releasing-source"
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
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn VolumeReadStream>, VolumeError>> + Send + 'a>> {
        self.open_read_stream_at_offset(path, 0)
    }
    fn open_read_stream_at_offset<'a>(
        &'a self,
        _path: &'a AppPath,
        offset: u64,
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn VolumeReadStream>, VolumeError>> + Send + 'a>> {
        let log = Arc::clone(&self.log);
        let gate = self.gate.clone();
        Box::pin(async move {
            log.lock_ignore_poison().opens.push(offset);
            Ok(Box::new(ReleasingStream {
                log: Arc::clone(&log),
                pos: offset,
                emitted_here: 0,
                released: false,
                gate,
            }) as Box<dyn VolumeReadStream>)
        })
    }
}

/// The reference bytes the destination must end up holding.
pub(super) fn rel_expected_bytes() -> Vec<u8> {
    (0..REL_TOTAL as u64).map(|p| (p % 256) as u8).collect()
}

// ========================================================================
// Foreground auto-yield doubles and tuning override.
// ========================================================================

thread_local! {
    /// Per-test override of `(debounce, min_progress_floor, dest_yield_hard_cap)`.
    /// `None` ⇒ production constants. Set via [`AutoYieldTuningGuard`] and cleared
    /// on drop.
    static AUTO_YIELD_TUNING: std::cell::Cell<Option<(Duration, u64, Duration)>> = const { std::cell::Cell::new(None) };
}

/// Read by `stream_pipe.rs::auto_yield_tuning()` in test builds; production returns `None`.
pub(in super::super) fn auto_yield_tuning_override() -> Option<(Duration, u64, Duration)> {
    AUTO_YIELD_TUNING.with(|c| c.get())
}

/// RAII guard that installs an auto-yield tuning override for the current thread
/// and restores the previous value on drop. The copy runs on a tokio task; these
/// tests use a CURRENT-THREAD runtime so the spawned copy shares this thread's
/// thread-local (a multi-thread runtime would not see it).
///
/// The source-arm suites ([`AutoYieldTuningGuard::new`]) don't exercise the
/// destination cap, so they get a generous default cap; the destination-arm suite
/// sets a short cap via [`AutoYieldTuningGuard::with_dest_cap`].
pub(super) struct AutoYieldTuningGuard {
    prev: Option<(Duration, u64, Duration)>,
}

impl AutoYieldTuningGuard {
    pub(super) fn new(debounce: Duration, floor: u64) -> Self {
        // A long default cap: the source-arm tests never park on the destination,
        // so the cap is inert for them.
        Self::with_dest_cap(debounce, floor, Duration::from_secs(3600))
    }

    /// Install a tuning override that also sets the destination-side hard cap, for
    /// the destination-yield suite.
    pub(super) fn with_dest_cap(debounce: Duration, floor: u64, dest_hard_cap: Duration) -> Self {
        let prev = AUTO_YIELD_TUNING.with(|c| c.replace(Some((debounce, floor, dest_hard_cap))));
        Self { prev }
    }
}

impl Drop for AutoYieldTuningGuard {
    fn drop(&mut self) {
        AUTO_YIELD_TUNING.with(|c| c.set(self.prev));
    }
}

/// An MTP-shaped source that opts into foreground auto-yield, serving the
/// offset-pattern stream — the test-double of `MtpVolume` + its device priority
/// gate. The `foreground` flag is the controllable equivalent of the gate's
/// `foreground_pending`.
pub(super) struct YieldingSource {
    pub(super) log: Arc<StdMutex<RelLog>>,
    /// When `true`, `foreground_pending()` reports a foreground op is waiting.
    pub(super) foreground: Arc<AtomicBool>,
}

impl Volume for YieldingSource {
    cmdr_fs::plain_volume_answers!(plain =>
        delete_directory, resolved_path, backend_kind, links_land_last, listings_end_early, node_identity,
        reached_node, supports_local_fs_access, tells_links_apart, undecided_folder, unlisted_files,
        create_directory_errors_on_existing_dir, flush_writes, unknown_length_files,
    );
    fn name(&self) -> &str {
        "yielding-source"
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
    fn supports_foreground_yield(&self) -> bool {
        true
    }
    fn foreground_pending<'a>(&'a self) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        let flag = Arc::clone(&self.foreground);
        Box::pin(async move { flag.load(Ordering::SeqCst) })
    }
    fn wait_until_foreground_idle<'a>(&'a self) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        // The double's foreground signal is owned by the test, which clears it to
        // simulate the foreground op draining. Poll it the way the real per-device
        // gate parks until `foreground_pending == 0`.
        let flag = Arc::clone(&self.foreground);
        Box::pin(async move {
            while flag.load(Ordering::SeqCst) {
                // The DOUBLE's own park, standing in for the real per-device gate's poll: production
                // behavior being simulated, not a test waiting for background work.
                // allowed-test-sleep: the fake device gate's poll interval; simulated production behavior.
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        })
    }
    fn open_read_stream<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn VolumeReadStream>, VolumeError>> + Send + 'a>> {
        self.open_read_stream_at_offset(path, 0)
    }
    fn open_read_stream_at_offset<'a>(
        &'a self,
        _path: &'a AppPath,
        offset: u64,
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn VolumeReadStream>, VolumeError>> + Send + 'a>> {
        let log = Arc::clone(&self.log);
        Box::pin(async move {
            log.lock_ignore_poison().opens.push(offset);
            Ok(Box::new(ReleasingStream {
                log: Arc::clone(&log),
                pos: offset,
                emitted_here: 0,
                released: false,
                gate: None,
            }) as Box<dyn VolumeReadStream>)
        })
    }
}

/// A yield-capable MTP-shaped source whose `foreground_pending()` is ALWAYS
/// false and whose `wait_until_foreground_idle()` PANICS if ever called. The
/// auto-yield arm parks (its only caller) only after `foreground_pending()`
/// returns true, so with no foreground pending the arm must short-circuit and
/// never touch this method. A panic here means the copy yielded to ITSELF.
pub(super) struct NeverPendingYieldSource {
    pub(super) opens: Arc<StdMutex<Vec<u64>>>,
}

impl Volume for NeverPendingYieldSource {
    cmdr_fs::plain_volume_answers!(plain =>
        delete_directory, resolved_path, backend_kind, links_land_last, listings_end_early, node_identity,
        reached_node, supports_local_fs_access, tells_links_apart, undecided_folder, unlisted_files,
        create_directory_errors_on_existing_dir, flush_writes, unknown_length_files,
    );
    fn name(&self) -> &str {
        "never-pending-yield-source"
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
    fn supports_foreground_yield(&self) -> bool {
        true
    }
    fn foreground_pending<'a>(&'a self) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(async { false })
    }
    fn wait_until_foreground_idle<'a>(&'a self) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async {
            panic!("auto-yield parked despite no foreground pending — self-yield livelock regression");
        })
    }
    fn open_read_stream<'a>(
        &'a self,
        _path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn VolumeReadStream>, VolumeError>> + Send + 'a>> {
        let opens = Arc::clone(&self.opens);
        Box::pin(async move {
            opens.lock_ignore_poison().push(0);
            Ok(Box::new(ReleasingStream {
                log: Arc::new(StdMutex::new(RelLog::default())),
                pos: 0,
                emitted_here: 0,
                released: false,
                gate: None,
            }) as Box<dyn VolumeReadStream>)
        })
    }
}
