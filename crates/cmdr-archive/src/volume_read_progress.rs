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
use crate::{ArchiveByteSource, ArchiveFormat, TarCodec};

/// How often the count is looked at, and so the most a pane hears: a few times a second.
/// By time, ❌ never by bytes: a slow link could take longer than the stall window to move
/// one byte step.
pub(super) const REPORT_EVERY: Duration = Duration::from_millis(100);

/// Runs on the parse's thread before each read, so a test can slow or hold one.
#[cfg(any(test, feature = "testing"))]
pub type ReadHook = Arc<dyn Fn() + Send + Sync>;

/// What one parse has read so far, shared by its source and the listing waiting on it.
pub(super) struct ReadMeter {
    /// Bytes the file gave up. A parse that reads a stretch twice counts it twice, so this
    /// can pass `whole`.
    read: AtomicU64,
    /// The archive's size when a parse of it reads the whole file, else `None`
    /// ([`reads_whole_file`]).
    whole: Option<AtomicU64>,
    #[cfg(any(test, feature = "testing"))]
    before_read: Option<ReadHook>,
}

impl ReadMeter {
    /// A fresh count for a parse of an archive of `format`.
    pub(super) fn of(format: ArchiveFormat) -> Self {
        Self {
            read: AtomicU64::new(0),
            whole: reads_whole_file(format).then(AtomicU64::default),
            #[cfg(any(test, feature = "testing"))]
            before_read: None,
        }
    }

    /// This count, with `hook` run before each read.
    #[cfg(any(test, feature = "testing"))]
    pub(super) fn with_hook(self, hook: Option<ReadHook>) -> Self {
        Self {
            before_read: hook,
            ..self
        }
    }

    fn done_bytes(&self) -> u64 {
        self.read.load(Ordering::Relaxed)
    }

    /// `done_bytes` of the count as the pane shows it. The total follows a re-read past the
    /// file's size, so it stays movement and never reads as "12 of 10".
    fn phase(&self, done_bytes: u64) -> ListingPhase {
        ListingPhase::ReadingArchive {
            done_bytes,
            total_bytes: self
                .whole
                .as_ref()
                .map(|size| size.load(Ordering::Relaxed).max(done_bytes)),
        }
    }
}

/// Whether finding out what an archive of `format` holds means reading all of it: only a
/// compressed tar's and an installer package's does. Every other format's contents list sits in one place (a zip's, a
/// 7z's), or in headers the parse hops between (a plain tar's, a RAR's).
pub(super) fn reads_whole_file(format: ArchiveFormat) -> bool {
    match format {
        ArchiveFormat::Tar(codec) => codec != TarCodec::Plain,
        ArchiveFormat::Zip
        | ArchiveFormat::Ooxml
        | ArchiveFormat::SevenZ
        | ArchiveFormat::Lha
        | ArchiveFormat::Cab
        | ArchiveFormat::Compressed(_)
        | ArchiveFormat::Rar
        | ArchiveFormat::DiskImage(_) => false,
        // Its payloads are packed streams.
        ArchiveFormat::Pkg => true,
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
        if let Some(size) = &meter.whole {
            size.fetch_add(inner.size(), Ordering::Relaxed);
        }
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

    crate::read::forward_file_facts!(inner);

    fn is_wanted(&self) -> bool {
        self.inner.is_wanted()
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
                // Looked at once: the parse goes on meanwhile, so a second look could report
                // bytes this tick didn't note, and the next one would report them again.
                let read = meter.done_bytes();
                if read != reported {
                    reported = read;
                    report(ListingProgress::in_phase(meter.phase(read)));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BytesSource;

    /// A 40 GB zip opens after reading some megabytes of contents list. "12 MB of 40 GB" would
    /// promise a wait of hours, so only a parse that reads the whole file says how big it is.
    #[test]
    fn only_a_parse_of_the_whole_file_gives_a_total() {
        let after_reading_two_of_four_bytes = |format| {
            let meter = Arc::new(ReadMeter::of(format));
            let source = MeteredSource::new(Arc::new(BytesSource::new(vec![0; 4])), Arc::clone(&meter));
            source.read_at(0, &mut [0; 2]).expect("reads");
            meter.phase(meter.done_bytes())
        };
        let read = |total_bytes| ListingPhase::ReadingArchive {
            done_bytes: 2,
            total_bytes,
        };
        assert_eq!(
            after_reading_two_of_four_bytes(ArchiveFormat::Tar(TarCodec::Gzip)),
            read(Some(4))
        );
        for format in [
            ArchiveFormat::Tar(TarCodec::Plain),
            ArchiveFormat::Zip,
            ArchiveFormat::SevenZ,
            ArchiveFormat::Rar,
        ] {
            assert_eq!(after_reading_two_of_four_bytes(format), read(None), "{format:?}");
        }
    }
}
