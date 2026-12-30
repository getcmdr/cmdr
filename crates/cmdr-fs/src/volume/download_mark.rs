//! A downloaded archive's mark, to go on whatever comes out of it: Gatekeeper's quarantine on
//! macOS, the Mark of the Web on Windows. The per-OS name, read, and folder rule live in
//! `platform/`.
//!
//! **Why this exists.** A browser marks what it downloads with `com.apple.quarantine`, and
//! Gatekeeper checks a quarantined app before its first launch. `ditto -x`, bsdtar, and Archive
//! Utility copy an archive's quarantine onto every file AND folder they extract (verified for
//! the first two, `docs/notes/transfer-metadata-experiments-2026-10-11.md` § "The quirks"), so
//! an app that came out of a downloaded zip or disk image is still checked. A way out that
//! drops it hands the person an app Gatekeeper never looks at.
//!
//! ❗ So EVERY way a file leaves an archive asks [`DownloadMark::of`] and puts the answer on:
//! the copy engine (`crates/cmdr-operations/src/transfer/volume/extract_quarantine.rs`), its
//! Compress, a drag to another app, and the temp copies behind the viewer, Quick Look, and
//! "Open with".
//!
//! Only an archive on a LOCAL disk has a mark to read, an archive inside one included
//! (`Volume::local_backing_file`). A remote one has no xattr, and Finder doesn't pass one on
//! either. Linux has no mark.

use std::path::Path;
use std::pin::Pin;

use super::{ScanStop, StoredProgress, StreamLength, Volume, VolumeError, VolumeReadStream};
use crate::app_path::AppPath;
use crate::log_private::LogPrivate;
use crate::metadata::{CarriedMetadata, ClassOutcome, MetadataClasses, StagedItem, StagedTimes, Xattr, apply_staged};

mod platform;

/// The mark on one archive, byte for byte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadMark(Vec<u8>);

impl DownloadMark {
    /// Whether the OS's own extractor marks the folders it creates as well as the files.
    pub const GOES_ON_FOLDERS: bool = platform::MARKS_FOLDERS;

    /// The mark on the archive `source` reads from, or `None` when it isn't an archive on a
    /// local disk, or carries none. Costs one blocking xattr read, and nothing for a source
    /// that's no archive.
    pub fn of(source: &dyn Volume) -> Option<Self> {
        platform::read_archive_mark(source.local_backing_file()?).map(Self)
    }

    /// `stream`, whose xattrs gain the mark, in place of any the archive's AUTHOR gave the item:
    /// a forged one could claim the person already approved it.
    pub fn on_stream(self, stream: Box<dyn VolumeReadStream>) -> Box<dyn VolumeReadStream> {
        Box::new(MarkedStream {
            inner: stream,
            mark: self.into_xattr(),
        })
    }

    /// Puts the mark in place of any `xattrs` carry, as [`on_stream`](Self::on_stream) does. A
    /// set without one stays without.
    pub fn replaces_any_in(&self, xattrs: &mut [Xattr]) {
        for xattr in xattrs.iter_mut().filter(|xattr| xattr.name == platform::MARK_XATTR) {
            xattr.value.clone_from(&self.0);
        }
    }

    /// Puts the mark on `item`, which is on `volume` already. One that stores no xattrs, or
    /// refuses this one, leaves the item as it is.
    pub async fn put_on(self, volume: &dyn Volume, item: &AppPath) {
        let report = volume.apply_metadata(item, &self.into_carried(), None).await;
        if report.any_refused() {
            log::debug!(target: "copy", "couldn't put the download mark on {}", LogPrivate::path(&*item.wire()));
        }
    }

    /// [`put_on`](Self::put_on) for a file or folder of this computer. Blocking.
    pub fn put_on_local(self, item: &Path) {
        let report = apply_staged(StagedItem::Path(item), &self.into_carried(), StagedTimes::default());
        if report.xattrs != ClassOutcome::Kept {
            log::warn!(target: "copy", "couldn't put the download mark on {}", LogPrivate::path(item));
        }
    }

    fn into_xattr(self) -> Xattr {
        Xattr {
            name: platform::MARK_XATTR.into(),
            value: self.0,
        }
    }

    fn into_carried(self) -> CarriedMetadata {
        CarriedMetadata {
            xattrs: vec![self.into_xattr()],
            ..CarriedMetadata::default()
        }
    }
}

/// A source stream whose xattrs gain the archive's mark. Forwards everything else,
/// `modified_at` and `stop_signal` included.
struct MarkedStream {
    inner: Box<dyn VolumeReadStream>,
    mark: Xattr,
}

impl MarkedStream {
    /// `carried` with the mark in place of any the source had, when the caller asked for xattrs.
    fn with_mark(&self, mut carried: CarriedMetadata, wanted: MetadataClasses) -> CarriedMetadata {
        if wanted.contains(MetadataClasses::XATTRS) {
            carried.xattrs.retain(|xattr| xattr.name != self.mark.name);
            carried.xattrs.push(self.mark.clone());
        }
        carried
    }
}

impl VolumeReadStream for MarkedStream {
    fn reads_through(&self) -> Option<super::LaneKey> {
        self.inner.reads_through()
    }

    fn next_chunk(&mut self) -> Pin<Box<dyn Future<Output = Option<Result<Vec<u8>, VolumeError>>> + Send + '_>> {
        self.inner.next_chunk()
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

    fn metadata(&self, wanted: MetadataClasses) -> CarriedMetadata {
        self.with_mark(self.inner.metadata(wanted), wanted)
    }

    fn metadata_outline(&self, wanted: MetadataClasses) -> CarriedMetadata {
        self.with_mark(self.inner.metadata_outline(wanted), wanted)
    }

    fn stop_signal(&self) -> ScanStop {
        self.inner.stop_signal()
    }

    fn stored_progress(&self) -> Option<StoredProgress> {
        self.inner.stored_progress()
    }

    fn cancel_and_release(&mut self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        self.inner.cancel_and_release()
    }
}
