//! How far reading an archive's contents list has come, for the listing that waits on it.
//!
//! A parse reports nothing of its own, and for a compressed tar it reads the whole file, so a
//! big one went quiet for longer than the stall watch allows and the pane blamed the drive
//! (getcmdr/cmdr#2227). A [`MeteredSource`] under the parser counts the bytes the file gives
//! up, local and remote alike, and [`reporting`] hands them to the listing as a phase
//! ([`ListingPhase::ReadingArchive`]).
//!
//! ❗ Only bytes that arrived count, ❌ never the passing of time: a drive that really stops
//! has to reach the stall screen.

use std::io;
use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use cmdr_fs::rt::time;
use cmdr_fs::volume::{ListingPhase, ListingProgress};

use super::local_copy::OnProgress;
use crate::ArchiveByteSource;

/// How often the count is looked at, and so the most a pane hears: a few times a second.
/// By time, ❌ never by bytes: a slow link could take longer than the stall window to move
/// one byte step.
pub(super) const REPORT_EVERY: Duration = Duration::from_millis(100);

/// Runs on the parse's thread before each read, so a test can slow or hold one.
#[cfg(any(test, feature = "testing"))]
pub type ReadHook = Arc<dyn Fn() + Send + Sync>;

/// What one parse has read so far, shared by its source and the listing waiting on it.
#[derive(Default)]
pub(super) struct ReadMeter {
    /// Bytes the file gave up. A parse that reads a stretch twice counts it twice, so this
    /// can pass `size`.
    read: AtomicU64,
    /// The size of every file opened: the archive, and a multi-volume set's later parts.
    size: AtomicU64,
    #[cfg(any(test, feature = "testing"))]
    before_read: Option<ReadHook>,
}

impl ReadMeter {
    /// This count, with `hook` run before each read.
    #[cfg(any(test, feature = "testing"))]
    pub(super) fn with_hook(self, hook: Option<ReadHook>) -> Self {
        Self {
            before_read: hook,
            ..self
        }
    }

    /// The count as the pane shows it. The total follows a re-read past the file's size, so
    /// it stays movement and never reads as "12 of 10".
    fn phase(&self) -> ListingPhase {
        let done_bytes = self.read.load(Ordering::Relaxed);
        ListingPhase::ReadingArchive {
            done_bytes,
            total_bytes: self.size.load(Ordering::Relaxed).max(done_bytes),
        }
    }
}

/// `inner`, with every byte it gives up counted on a [`ReadMeter`]. A later part it opens
/// counts on the same one.
pub(super) struct MeteredSource {
    inner: Arc<dyn ArchiveByteSource>,
    meter: Arc<ReadMeter>,
}

impl MeteredSource {
    pub(super) fn new(inner: Arc<dyn ArchiveByteSource>, meter: Arc<ReadMeter>) -> Self {
        meter.size.fetch_add(inner.size(), Ordering::Relaxed);
        Self { inner, meter }
    }
}

impl ArchiveByteSource for MeteredSource {
    fn size(&self) -> u64 {
        self.inner.size()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        #[cfg(any(test, feature = "testing"))]
        if let Some(hook) = &self.meter.before_read {
            hook();
        }
        let read = self.inner.read_at(offset, buf)?;
        self.meter.read.fetch_add(read as u64, Ordering::Relaxed);
        Ok(read)
    }

    fn sibling(&self, name: &str) -> io::Result<Option<Arc<dyn ArchiveByteSource>>> {
        let part = self.inner.sibling(name)?;
        Ok(part.map(|part| Arc::new(Self::new(part, Arc::clone(&self.meter))) as Arc<dyn ArchiveByteSource>))
    }

    fn modified_nanos(&self) -> Option<i128> {
        self.inner.modified_nanos()
    }
}

/// `parse`, with `meter`'s count handed to `on_progress` each time it moved, at most once per
/// [`REPORT_EVERY`]. A cached index reads nothing, so it reports nothing.
pub(super) async fn reporting<T>(meter: &ReadMeter, on_progress: OnProgress<'_>, parse: impl Future<Output = T>) -> T {
    let Some(report) = on_progress else {
        return parse.await;
    };
    let mut parse = pin!(parse);
    let mut reported = 0;
    loop {
        tokio::select! {
            biased;
            parsed = &mut parse => return parsed,
            () = time::sleep(REPORT_EVERY) => {
                let read = meter.read.load(Ordering::Relaxed);
                if read != reported {
                    reported = read;
                    report(ListingProgress::in_phase(meter.phase()));
                }
            }
        }
    }
}
