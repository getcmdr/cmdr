//! Measuring one folder: its file count, folder count, bytes, and on-disk bytes,
//! with running totals a ticker can read while it walks.
//!
//! On a volume backed by a local path (the Mac's disks, and mounted shares under
//! `/Volumes`) the walk is ours: `dir_read::walk_sizes` on a blocking thread, a stop check per
//! entry, the totals bumped per entry, and an unreadable subfolder SKIPPED and
//! counted rather than ending the walk, so `~/Library` gets a lower bound instead
//! of nothing. ❌ Not the copy scan there: it reports only when the folder is done,
//! and a copy rightly refuses to start on a folder it can't read, while a size
//! wants everything it can see. Elsewhere (SFTP, WebDAV, S3, archives) the copy
//! scan the transfer dialog uses, through `ScanBoundary`, which bumps the totals
//! as it goes.

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathFlavor, RelativeAppPath};
use std::path::{Path, PathBuf};

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use cmdr_fs::file_identity::SeenNodes;
use cmdr_fs::volume::{ListingProgress, ScanBoundary, ScanStop, VolumeError};

use super::jobs::Job;
use crate::file_system::volume::Volume;

/// Running totals: the walk adds, the ticker reads.
#[derive(Default)]
pub(super) struct Live {
    files: AtomicUsize,
    dirs: AtomicUsize,
    bytes: AtomicU64,
}

impl Live {
    pub(super) fn snapshot(&self) -> ListingProgress {
        ListingProgress {
            files: self.files.load(Ordering::Relaxed),
            dirs: self.dirs.load(Ordering::Relaxed),
            bytes: self.bytes.load(Ordering::Relaxed),
            ..ListingProgress::default()
        }
    }

    fn set(&self, progress: ListingProgress) {
        self.files.store(progress.files, Ordering::Relaxed);
        self.dirs.store(progress.dirs, Ordering::Relaxed);
        self.bytes.store(progress.bytes, Ordering::Relaxed);
    }
}

/// What walking a folder found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Measured {
    pub progress: ListingProgress,
    /// On-disk bytes, each inode once (`du`).
    pub physical: u64,
    /// Subfolders and files it couldn't read: when nonzero, the size is a lower bound.
    pub skipped: usize,
}

/// Why a walk gave no size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum MeasureError {
    /// The job was stopped.
    Stopped,
    /// The folder itself couldn't be read (permissions, gone, the share dropped).
    Unreadable(String),
}

/// Owns backend I/O independently of the UI wait. Dropping this handle detaches
/// the worker, never cancels an in-flight protocol operation or local syscall.
/// The worker holds no listing or sink and only writes its private live totals.
pub(super) fn start(
    volume: Arc<dyn Volume>,
    folder: String,
    job: Arc<Job>,
    live: Arc<Live>,
) -> tokio::task::JoinHandle<Result<Measured, MeasureError>> {
    match volume.local_path() {
        Some(root) => {
            let path = match local_folder(&root, &folder) {
                Ok(path) => path,
                Err(why) => return tokio::spawn(async move { Err(why) }),
            };
            // No async task retained waiting for an uninterruptible syscall.
            tokio::task::spawn_blocking(move || walk_local(&path, &job, &live))
        }
        None => tokio::spawn(async move { measure_through_volume(&volume, &folder, &job, &live).await }),
    }
}

/// `folder`, a row of the local volume rooted at `root`, as the native folder the `std::fs`
/// walk opens: read as the app path its volume takes ([`folder_on_volume`]), a volume-relative
/// row hung off `root` (as `root_anchored` hung it), and crossed down ONCE at `to_native`, ❌
/// never its text through `Path::new`, which would open a folder literally named with a live
/// escape. The plain form where it names the same folder (`C:\…`), else the verbatim one.
fn local_folder(root: &AppPath, folder: &str) -> Result<PathBuf, MeasureError> {
    let unreadable = |why: String| MeasureError::Unreadable(why);
    let typed = folder_on_volume(folder)?;
    let anchored = if typed.is_on_volume(root) {
        typed
    } else {
        #[expect(
            clippy::disallowed_methods,
            reason = "own-spelling round trip: `RelativeAppPath::new` reads the names in the app's own spelling, so they hang off `root` as `typed` spells them"
        )]
        let rel =
            RelativeAppPath::new(typed.as_str().trim_start_matches('/')).map_err(|why| unreadable(why.to_string()))?;
        root.join_relative(rel).map_err(|why| unreadable(why.to_string()))?
    };
    anchored
        .to_native_plain()
        .or_else(|_| anchored.to_native())
        .map_err(|why| unreadable(why.to_string()))
}

/// A listed row's folder text (its app spelling, escapes live) as the app path its volume
/// takes: this host's flavor, or a POSIX `/x` (a share's or a phone's path on Windows), so a
/// row's path reaches the volume as the row spelled it. Text that names no folder is
/// unreadable, as a folder the volume can't open is.
pub(super) fn folder_on_volume(folder: &str) -> Result<AppPathBuf, MeasureError> {
    AppPathBuf::from_text(folder)
        .or_else(|_| AppPathBuf::parse(folder, PathFlavor::Posix))
        .map_err(|why| MeasureError::Unreadable(why.to_string()))
}

async fn measure_through_volume(
    volume: &Arc<dyn Volume>,
    folder: &str,
    job: &Arc<Job>,
    live: &Arc<Live>,
) -> Result<Measured, MeasureError> {
    if job.is_cancelled() {
        return Err(MeasureError::Stopped);
    }
    let on_progress = |progress: ListingProgress| live.set(inside_only(progress));
    let boundary = ScanBoundary::new(Some(&on_progress)).stopping_at(ScanStop::new(Arc::clone(job) as _));
    let folder = folder_on_volume(folder)?;
    match volume.scan_for_copy_batch_with_boundary(&[folder], &boundary).await {
        Ok(_) if job.is_cancelled() => Err(MeasureError::Stopped),
        Ok(scan) => Ok(Measured {
            progress: inside_only(ListingProgress {
                files: scan.aggregate.file_count,
                dirs: scan.aggregate.dir_count,
                bytes: scan.aggregate.total_bytes,
                ..ListingProgress::default()
            }),
            physical: scan.aggregate.dedup_bytes,
            skipped: 0,
        }),
        Err(VolumeError::Cancelled(_)) => Err(MeasureError::Stopped),
        Err(err) => Err(MeasureError::Unreadable(err.to_string())),
    }
}

/// A copy scan's tally of one folder, without the folder itself: the scan counts it
/// (`CopyScanResult::dir_count`), while a row's folder count is what it holds.
fn inside_only(progress: ListingProgress) -> ListingProgress {
    ListingProgress {
        dirs: progress.dirs.saturating_sub(1),
        ..progress
    }
}

/// The local walk. Runs on a blocking thread.
pub(super) fn walk_local(root: &Path, job: &Job, live: &Live) -> Result<Measured, MeasureError> {
    if job.is_cancelled() {
        return Err(MeasureError::Stopped);
    }
    let mut physical = 0u64;
    let mut skipped = 0usize;
    // Hard links count once on disk. Each file's size and node come from `WalkEntry::sized`,
    // which follows where the walk does: its own `lstat` on macOS and Linux, its folder's bulk
    // listing on Windows, where a read per file opens it.
    let mut seen_nodes = SeenNodes::default();
    let mut walk = cmdr_fs::dir_read::walk_sizes(root);
    for entry in walk.by_ref() {
        if job.is_cancelled() {
            return Err(MeasureError::Stopped);
        }
        let entry = match entry {
            Ok(entry) => entry,
            Err(err) if err.depth() == 0 => return Err(MeasureError::Unreadable(err.to_string())),
            Err(_) => {
                skipped += 1;
                continue;
            }
        };
        if entry.depth() == 0 {
            continue;
        }
        let file_type = entry.file_type();
        if file_type.is_dir() {
            live.dirs.fetch_add(1, Ordering::Relaxed);
        } else if file_type.is_file() {
            match entry.sized() {
                Ok(sized) => {
                    live.files.fetch_add(1, Ordering::Relaxed);
                    live.bytes.fetch_add(sized.len(), Ordering::Relaxed);
                    if entry.is_first_sighting(&sized, &mut seen_nodes) {
                        physical += sized.len();
                    }
                }
                Err(_) => skipped += 1,
            }
        }
    }
    Ok(Measured {
        progress: live.snapshot(),
        physical,
        skipped: skipped + walk.unreached().len(),
    })
}
