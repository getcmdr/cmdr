//! An archive inside another archive, read through a local copy.
//!
//! The outer archive serves its entries as streams only
//! ([`Volume::reads_need_a_local_copy`]), and a zip or 7z parse reads the tail
//! first and then seeks back, so replaying the outer entry for every seek would
//! cost a decode per read. The inner archive is unpacked ONCE into the host's
//! scratch space (`VolumeHost::scratch`), and from then on parses and reads as a
//! local file: the same `LocalFileSource` path a `.zip` on a disk takes.
//!
//! - **The copy lives as long as this volume** (the host's archive LRU bounds
//!   both), and is remade when the outer entry's size or date changes.
//! - **The budget is the host's**, shared by every level of every stack, so a
//!   zip bomb one level down is refused typed
//!   ([`VolumeError::NestedArchiveTooLarge`]): up front when the outer archive
//!   declares the size, at the budget when it lies. ❌ Never write past the cap.
//! - **The outer read's own errors pass through typed**: an encrypted outer
//!   entry answers `NeedsPassword` for the outer archive, which takes the usual
//!   unlock prompt.
//! - **Progress is a listing phase** ([`ListingPhase::UnpackingArchive`]), so
//!   the pane shows the unpack moving rather than a stall.

use std::io::Write;
use std::path::PathBuf;

use cmdr_fs::rt;
use cmdr_fs::volume::host::scratch::{ScratchDir, ScratchRefusal};
use cmdr_fs::volume::{ListingPhase, ListingProgress, Volume, VolumeError};

use super::paths::root_row_text;
use super::read_progress::REPORT_EVERY;
use super::{ArchiveVolume, parse_blocking};

/// The copy's file name inside its private folder: fixed, so no archive-side
/// name ever crosses to the OS. The format comes from the routing layer, not
/// from this name.
const COPY_NAME: &str = "archive";

/// A listing's progress callback, as `Volume::list_directory` hands it down.
pub(super) type OnProgress<'a> = Option<&'a (dyn Fn(ListingProgress) + Sync)>;

/// The local copy an [`ArchiveVolume`] over another archive reads through.
pub(super) struct LocalCopy {
    /// The copy itself, inside `dir`.
    file: PathBuf,
    /// The outer entry's size and date when it was copied, so an edit to the
    /// outer archive misses and copies again.
    stamp: Stamp,
    /// Held so the folder (and its share of the budget) outlives every read;
    /// dropping it removes both.
    _dir: ScratchDir,
}

/// What an outer entry's freshness is judged by: its size and its date.
type Stamp = (Option<u64>, Option<u64>);

impl ArchiveVolume {
    /// Whether this archive is read through a local copy: its parent serves
    /// entries as streams only (an archive inside an archive).
    pub(super) fn reads_through_local_copy(&self) -> bool {
        self.parent.reads_need_a_local_copy()
    }

    /// The local copy's path, unpacking it first when there's none yet or the
    /// outer entry changed. Concurrent callers wait for the one unpack.
    pub(super) async fn local_copy(&self, on_progress: OnProgress<'_>) -> Result<PathBuf, VolumeError> {
        let mut held = self.local_copy.lock().await;
        let meta = self.parent.get_metadata(&self.archive_path).await?;
        let stamp = (meta.size, meta.modified_at);
        if let Some(copy) = held.as_ref().filter(|copy| copy.stamp == stamp) {
            return Ok(copy.file.clone());
        }
        // The stale copy goes first, so its bytes are back in the budget before
        // the fresh one asks.
        *held = None;
        let copy = self.unpack(stamp, on_progress).await?;
        let file = copy.file.clone();
        *held = Some(copy);
        Ok(file)
    }

    /// Streams the outer entry into a fresh scratch folder, at most its cap.
    async fn unpack(&self, stamp: Stamp, on_progress: OnProgress<'_>) -> Result<LocalCopy, VolumeError> {
        let declared = stamp.0;
        let dir = self
            .host
            .scratch()
            .reserve(declared)
            .map_err(|refusal| self.refused(refusal))?;
        let cap = dir.cap();
        let file = dir.path().join(COPY_NAME);
        let runtime = self.host.runtime();
        let path = file.clone();
        let mut out = parse_blocking(&runtime, move || {
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
                .map_err(|e| VolumeError::from_io_at(&e, &path))
        })
        .await?;
        let report = |done_bytes: u64| {
            if let Some(callback) = on_progress {
                callback(ListingProgress::in_phase(ListingPhase::UnpackingArchive {
                    done_bytes,
                    total_bytes: declared,
                }));
            }
        };
        report(0);
        let mut stream = self.parent.open_read_stream(&self.archive_path).await?;
        let mut written: u64 = 0;
        // By time, ❌ never by bytes: a slow link could take longer than the
        // stall window to move one byte step (`volume_read_progress.rs`).
        let mut reported: u64 = 0;
        let mut reported_at = rt::now();
        while let Some(chunk) = stream.next_chunk().await {
            let chunk = chunk?;
            let after = written.saturating_add(chunk.len() as u64);
            if after > cap {
                return Err(self.too_large(declared.unwrap_or(0).max(after), cap));
            }
            let path = file.clone();
            out = parse_blocking(&runtime, move || {
                out.write_all(&chunk).map_err(|e| VolumeError::from_io_at(&e, &path))?;
                Ok(out)
            })
            .await?;
            written = after;
            if rt::since(reported_at) >= REPORT_EVERY {
                reported = written;
                reported_at = rt::now();
                report(written);
            }
        }
        if written > reported {
            report(written);
        }
        Ok(LocalCopy { file, stamp, _dir: dir })
    }

    /// The typed answer for a scratch refusal: too large names the size, and a
    /// host with no room reads as an archive Cmdr doesn't browse here.
    fn refused(&self, refusal: ScratchRefusal) -> VolumeError {
        match refusal {
            ScratchRefusal::TooLarge { size, cap } => self.too_large(size, cap),
            ScratchRefusal::Unavailable => VolumeError::NestedArchive(root_row_text(&self.archive_path)),
        }
    }

    fn too_large(&self, size: u64, cap: u64) -> VolumeError {
        VolumeError::NestedArchiveTooLarge {
            path: root_row_text(&self.archive_path),
            size,
            cap,
        }
    }
}
