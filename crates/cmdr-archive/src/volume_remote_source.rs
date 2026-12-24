//! The byte source a REMOTE archive (direct SMB, MTP, a phone over ADB, a
//! restic repo) reads through: ONE held parent handle per source and a forward
//! read-ahead window over it, bridged from the core's blocking `read_at` to the
//! parent's async reads.
//!
//! Why: a decoder refills its buffer 256 KiB at a time, and on SMB each
//! `read_range` is a CREATE + READ + CLOSE, so a 20 MB entry paid ~80 serial
//! three-round-trip calls. A held handle and growing windows bring it to a
//! handful of reads at about raw download speed
//! (`docs/notes/performance/zip-on-smb-extraction-bench.md`).

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::error_detail::ErrorDetail;
use cmdr_fs::log_error::LogError;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::rt::{self, Runtime};
use cmdr_fs::volume::{Volume, VolumeError, VolumeRandomReader};

use super::paths::sibling_path;
use crate::ArchiveByteSource;

/// The largest read-ahead window: what one backend read asks for at most, and
/// what a source holds in memory at most. 4 MiB reached raw `smb2 get` speed on
/// a 3.5 ms link; 1 MiB left ~25% on the table (the bench note above).
pub(super) const MAX_READ_AHEAD: usize = 4 * 1024 * 1024;

/// The longest a read-ahead may take: half the listing's 8 s stall watch. A read says
/// nothing until it's whole, so on a slow link a 4 MiB one would outlast the watch and
/// blame a drive that's answering (getcmdr/cmdr#2227).
const LONGEST_READ: Duration = Duration::from_secs(4);

/// How much a read carrying on where the window ends asks for, after one of
/// `last` bytes that took `took`.
///
/// Twice the bytes take at most twice as long, whatever share of that was the round
/// trip. So the window doubles as long as that fits, ❌ never by a guess that a read
/// this long must be a slow link: with a long round trip, small reads are what's slow.
fn next_read_ahead(last: usize, took: Duration) -> usize {
    if took * 2 <= LONGEST_READ {
        last.saturating_mul(2).min(MAX_READ_AHEAD)
    } else if took <= LONGEST_READ {
        last
    } else {
        last / 2
    }
}

/// An [`ArchiveByteSource`] over a parent [`Volume`], for an archive with no
/// local file to `pread`.
///
/// The core's `read_at` is **blocking** (the parse and decompress run on the
/// host runtime's blocking pool), the parent's reads are async: this holds the
/// host's runtime (from the `VolumeHost`, ❌ never an ambient lookup) and
/// `block_on`s them. Sound because `read_at` only ever runs on a blocking-pool
/// thread, never a runtime worker, so `block_on` doesn't reenter the executor.
pub(super) struct VolumeByteSource {
    reads: Arc<RemoteReads>,
    /// The archive's mtime from the parent's metadata, in nanoseconds, for the
    /// index cache's check on a multi-volume set's later parts.
    modified_nanos: Option<i128>,
}

impl VolumeByteSource {
    /// A source over `path` on `parent`, `size` bytes long as of the caller's
    /// `get_metadata` (a read at or past it is EOF, as a local `pread`). Opens
    /// nothing until the first read.
    pub(super) fn new(
        parent: Arc<dyn Volume>,
        path: AppPathBuf,
        size: u64,
        modified_nanos: Option<i128>,
        runtime: Runtime,
    ) -> Self {
        Self {
            reads: Arc::new(RemoteReads {
                parent,
                path,
                size,
                runtime,
                state: tokio::sync::Mutex::new(ReadState::default()),
            }),
            modified_nanos,
        }
    }

    /// The owner's grip on this source's handle, to close it the moment its
    /// work ends ([`SourceLease::close`]).
    pub(super) fn lease(&self) -> SourceLease {
        SourceLease(Some(Arc::clone(&self.reads)))
    }
}

impl ArchiveByteSource for VolumeByteSource {
    fn size(&self) -> u64 {
        self.reads.size
    }

    /// A later part, through the same parent: one `get_metadata` for its size,
    /// then reads through a handle of its own, closed when the part's source
    /// drops. A part the parent says isn't there is `None`; any other failure
    /// (a dropped session) stays an error, ❌ never "missing".
    fn sibling(&self, name: &str) -> std::io::Result<Option<Arc<dyn ArchiveByteSource>>> {
        let reads = &self.reads;
        let path = sibling_path(&reads.path, name)?;
        let parent = Arc::clone(&reads.parent);
        let at = path.clone();
        let meta = match block_on(&reads.runtime, async move { parent.get_metadata(&at).await }) {
            // A folder under the part's name is no part.
            Ok(meta) if meta.is_directory => return Ok(None),
            Ok(meta) => meta,
            Err(VolumeError::NotFound(_)) => return Ok(None),
            Err(err) => return Err(std::io::Error::other(ErrorDetail::of(err))),
        };
        Ok(Some(Arc::new(VolumeByteSource::new(
            Arc::clone(&reads.parent),
            path,
            meta.size.unwrap_or(0),
            meta.modified_at.map(|secs| i128::from(secs) * 1_000_000_000),
            reads.runtime.clone(),
        ))))
    }

    fn modified_nanos(&self) -> Option<i128> {
        self.modified_nanos
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> std::io::Result<usize> {
        if buf.is_empty() || offset >= self.reads.size {
            return Ok(0);
        }
        let reads = &self.reads;
        block_on(&reads.runtime, reads.read_into(offset, buf))
            // Typed, so the archive error it becomes still marks the parent's path.
            .map_err(|err| std::io::Error::other(ErrorDetail::of(err)))
    }
}

/// Closes a remote source's held handle when the work it served ends: an entry
/// stream at its end or first error, a parse once it parsed. Clones share one
/// handle. A local source's lease is empty and closing it does nothing.
///
/// A source dropped without it (a cancelled stream, whose producer lets go of
/// the source when its next send fails; a multi-volume set's later part) still
/// closes its handle, from `Drop`, on the host runtime.
#[derive(Clone, Default)]
pub(super) struct SourceLease(Option<Arc<RemoteReads>>);

impl SourceLease {
    /// Closes the handle and frees the window. Waits for a read in flight to
    /// finish first, ❌ never drops it (an MTP read dropped mid-transfer wedges
    /// the phone). A read after this opens a fresh handle.
    pub(super) async fn close(&self) {
        if let Some(reads) = &self.0 {
            reads.close().await;
        }
    }
}

/// The handle, the window, and what they read from. One per source; the lock
/// serializes the source's reads, which come from one decoder at a time.
pub(super) struct RemoteReads {
    parent: Arc<dyn Volume>,
    /// Absolute path of the archive on the parent volume.
    path: AppPathBuf,
    size: u64,
    runtime: Runtime,
    /// A tokio lock: a read holds it across the backend call, and `close`
    /// awaits it, so a close never cuts a read short.
    state: tokio::sync::Mutex<ReadState>,
}

#[derive(Default)]
struct ReadState {
    handle: Handle,
    /// The bytes of the last backend read, at `window_start`.
    window: Vec<u8>,
    window_start: u64,
    /// How much the last backend read asked for: a read that carries on where
    /// the window ends asks up to twice that ([`next_read_ahead`]).
    last_fetch: usize,
    /// How long that read took.
    last_took: Duration,
}

/// How the source reaches the parent's bytes.
#[derive(Default)]
enum Handle {
    /// Nothing opened yet (or closed since): the next read opens one.
    #[default]
    Unopened,
    /// One parent handle, for every read until the source closes.
    Held(Box<dyn VolumeRandomReader>),
    /// The parent opens no handle (`open_random_reader` answered
    /// `NotSupported`): each read is a `read_range`, windowed the same.
    RangeReads,
}

impl RemoteReads {
    /// Fills `buf` from `offset` (a short read at the window's end, which the
    /// core's callers loop over). A read inside the window costs nothing; one
    /// that carries on where the window ends fetches a window twice as large
    /// as the last, up to [`MAX_READ_AHEAD`] and while the link keeps up
    /// ([`next_read_ahead`]); any other read (a seek: the
    /// central directory, a 7z header, a sidecar) fetches only what it asks,
    /// so random access never pays for bytes nobody reads. The ramp also
    /// bounds the bytes fetched past a small entry's end.
    async fn read_into(&self, offset: u64, buf: &mut [u8]) -> Result<usize, VolumeError> {
        let mut state = self.state.lock().await;
        let window_end = state.window_start + state.window.len() as u64;
        if offset < state.window_start || offset >= window_end {
            let want = buf.len().min(self.remaining(offset));
            let ask = if offset == window_end && !state.window.is_empty() {
                want.max(next_read_ahead(state.last_fetch, state.last_took))
            } else {
                want
            }
            .min(self.remaining(offset));
            // Drop the old window first, so a source never holds two.
            state.window = Vec::new();
            let started = rt::now();
            let fetched = self.fetch(&mut state.handle, offset, ask).await?;
            state.last_took = rt::since(started);
            state.window = fetched;
            state.window_start = offset;
            state.last_fetch = ask;
        }
        let from = (offset - state.window_start) as usize;
        let n = buf.len().min(state.window.len().saturating_sub(from));
        buf[..n].copy_from_slice(&state.window[from..from + n]);
        Ok(n)
    }

    /// Bytes left in the file from `offset`, as a `usize` (saturating).
    fn remaining(&self, offset: u64) -> usize {
        usize::try_from(self.size.saturating_sub(offset)).unwrap_or(usize::MAX)
    }

    /// One backend read of `len` bytes at `offset`, opening the handle first if
    /// none is open. A parent that refuses a held handle reads by range from
    /// then on; any other failure to open stays an error (and the next read
    /// tries again).
    async fn fetch(&self, handle: &mut Handle, offset: u64, len: usize) -> Result<Vec<u8>, VolumeError> {
        if matches!(handle, Handle::Unopened) {
            *handle = match self.parent.open_random_reader(&self.path).await {
                Ok(reader) => Handle::Held(reader),
                Err(VolumeError::NotSupported) => Handle::RangeReads,
                Err(err) => return Err(err),
            };
        }
        match handle {
            Handle::Held(reader) => reader.read_at(offset, len).await,
            Handle::RangeReads | Handle::Unopened => self.parent.read_range(&self.path, offset, len).await,
        }
    }

    async fn close(&self) {
        let mut state = self.state.lock().await;
        state.window = Vec::new();
        state.last_fetch = 0;
        if let Handle::Held(reader) = std::mem::take(&mut state.handle) {
            // On the runtime, so a stream dropped as it waits here (its cancel) ❌ never
            // cuts the backend's close short. A panic in it was reported by its hook.
            let path = self.path.clone();
            let _ = self
                .runtime
                .spawn(async move { close_quietly(reader, &path).await })
                .await;
        }
    }
}

impl Drop for RemoteReads {
    /// The backstop for a source nobody closed: hand the close to the host
    /// runtime, since a drop can't await (and may run on a runtime worker).
    fn drop(&mut self) {
        if let Handle::Held(reader) = std::mem::take(&mut self.state.get_mut().handle) {
            let path = self.path.clone();
            drop(self.runtime.spawn(async move { close_quietly(reader, &path).await }));
        }
    }
}

/// Closes `reader`. A failure only logs: the bytes were all read, and a backend
/// lets go of a dead session's handles itself.
async fn close_quietly(reader: Box<dyn VolumeRandomReader>, path: &AppPathBuf) {
    if let Err(err) = reader.close().await {
        log::debug!(
            target: "archive",
            "Couldn't close the held handle on {}: {}",
            LogPrivate::file_path(path),
            LogError(&err)
        );
    }
}

/// Runs `future` to completion on `runtime`, blocking this (blocking-pool) thread.
#[cfg(not(target_family = "wasm"))]
fn block_on<T>(runtime: &Runtime, future: impl Future<Output = Result<T, VolumeError>>) -> Result<T, VolumeError> {
    runtime.block_on(future)
}

/// A page can't block on a remote read, so a remote-backed archive answers
/// `NotSupported` in the browser build.
#[cfg(target_family = "wasm")]
fn block_on<T>(_runtime: &Runtime, _future: impl Future<Output = Result<T, VolumeError>>) -> Result<T, VolumeError> {
    Err(VolumeError::NotSupported)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: usize = 1024 * 1024;

    /// What one decoder asks for at a time, the least a window can be.
    const DECODER_ASK: usize = 256 * 1024;

    #[test]
    fn the_window_grows_only_while_the_link_keeps_up() {
        let after = |last, millis| next_read_ahead(last, Duration::from_millis(millis));
        assert_eq!(after(MIB, 40), 2 * MIB);
        assert_eq!(after(MAX_READ_AHEAD, 40), MAX_READ_AHEAD);
        assert_eq!(after(MIB, 2_000), 2 * MIB, "twice as long is still short enough");
        assert_eq!(after(MIB, 3_000), MIB, "twice as long wouldn't be");
        assert_eq!(after(2 * MIB, 5_000), MIB, "a link that got slower gets a smaller ask");
    }

    /// At any steady speed down to one decoder's ask in half the stall window, no read gets
    /// near the window.
    #[test]
    fn no_read_ahead_outlasts_the_stall_watch_on_a_slow_link() {
        for bytes_per_second in [64 * 1024, 100 * 1024, 512 * 1024, 3 * MIB] {
            let took = |bytes: usize| Duration::from_secs_f64(bytes as f64 / bytes_per_second as f64);
            let mut ask = DECODER_ASK;
            for _ in 0..20 {
                assert!(took(ask) <= LONGEST_READ, "an ask of {ask} at {bytes_per_second} B/s");
                ask = next_read_ahead(ask, took(ask)).max(DECODER_ASK);
            }
        }
    }

    /// Where the wait is the round trip and not the bytes (a far server, a parent that opens
    /// the file again for each read), small reads are what's slow: at 1.5 s each, a 1 GB
    /// archive takes over an hour and a half in 256 KiB ones, and some seven minutes in 4 MiB ones.
    #[test]
    fn a_fast_link_with_a_long_round_trip_still_gets_the_whole_window() {
        let took = |bytes: usize| Duration::from_secs_f64(1.5 + bytes as f64 / (50 * MIB) as f64);
        let mut ask = DECODER_ASK;
        for _ in 0..6 {
            ask = next_read_ahead(ask, took(ask)).max(DECODER_ASK);
        }
        assert_eq!(ask, MAX_READ_AHEAD);
    }
}
