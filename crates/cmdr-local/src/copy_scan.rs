//! The copy scan of a local tree, for both local volumes: one subtree's file count, folder
//! count, and bytes (`Volume::scan_for_copy`), and the batch over a selection that asks its
//! boundary between sources and inside each walk (`Volume::scan_for_copy_batch_with_boundary`).
//!
//! One walk for `LocalPosixVolume` and `LocalWindowsVolume`: each sibling hands in the OS
//! path it crossed to, the caller's app path the recorder names entries under, and its
//! AppleDouble rule (a FAT folder on a Mac; Windows keeps no sidecars, so its rule never
//! matches). Counting a tree while staying cancelable is its own subject, as `mtp/scan.rs`
//! and `crates/cmdr-smb/src/volume/scan.rs` are.

use cmdr_fs::app_path::{AppNameBuf, AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::apple_double::SidecarRule;
use cmdr_fs::file_identity::{SeenNodes, device_of};
use cmdr_fs::os_error::OsErrorClass;
use cmdr_fs::os_junk_files::OsJunkFiles;
use cmdr_fs::volume::{
    BatchScanResult, CopyScanResult, ScanBoundary, ScanRecorder, ScanStop, UnreadableFolders, VolumeError,
};
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use tokio::task::spawn_blocking;

/// A boxed future a scan body hands back, as the `Volume` trait's methods return it.
type Boxed<'a, T> = Pin<Box<dyn Future<Output = Result<T, VolumeError>> + Send + 'a>>;

/// One subtree's walk, as a sibling hands it in.
pub(crate) struct Subtree {
    /// The path the OS opens.
    pub(crate) os: PathBuf,
    /// The scanned path as the caller spelled it, which the recorder names entries under
    /// (`EntryNames`).
    pub(crate) as_called: AppPathBuf,
    /// Which `._name` files the walk leaves out as a FAT folder's sidecars.
    pub(crate) sidecars: SidecarRule,
}

/// One subtree's file count, directory count, and bytes, stopping when `stop`
/// says to.
///
/// ❗ The walk runs inside `spawn_blocking`, so it asks
/// [`ScanStop::should_stop_blocking`](cmdr_fs::volume::ScanStop::should_stop_blocking)
/// — the twin that parks this pool THREAD. The async one has nothing to await
/// on in here. `ScanStop` is `Arc`-held precisely so it can cross into the
/// closure.
///
/// ❗ Per entry, ❌ not per directory. On a mounted network share (`smbfs`,
/// NFS, a mapped drive) a single `readdir` can take seconds and a subtree
/// minutes, and `stop` costs two atomic loads when nobody has pressed anything.
///
/// `recorder` gets every entry the walk counts, named under the caller's app path.
/// Handed in directly because the walk can't await the boundary from in here (see
/// `ScanBoundary::counted`).
///
/// `os_junk` leaves out the OS junk files a transfer won't write (#314, #1305),
/// below the selection only, like the sidecars.
///
/// `unreadable` hears of each folder the account may not open, which the walk then goes on past. `None`:
/// the first of them fails it.
pub(crate) fn scan_subtree<'a>(
    subtree: Subtree,
    stop: ScanStop,
    recorder: Option<Arc<dyn ScanRecorder>>,
    os_junk: OsJunkFiles,
    unreadable: Option<Arc<UnreadableFolders>>,
) -> Boxed<'a, CopyScanResult> {
    let Subtree {
        os: abs_path,
        as_called,
        sidecars,
    } = subtree;
    Box::pin(async move {
        spawn_blocking(move || {
            // The top-level stat, following a link: what a selected file or folder is, and its dates.
            let top_meta = std::fs::metadata(&abs_path);
            if top_meta.as_ref().is_err_and(|e| leads_nowhere(e, &abs_path)) {
                return Ok(one_broken_link(&as_called, recorder.as_deref()));
            }
            let top_meta = top_meta.ok();

            // Each entry as the caller spells it, for the recorder.
            let mut names = EntryNames::under(as_called);

            let mut file_count = 0;
            let mut dir_count = 0;
            let mut total_bytes = 0u64;
            // `dedup_bytes` is the source's on-disk (`du`) footprint:
            // each inode counted once. `total_bytes` keeps counting every
            // hardlink (the cross-volume write footprint). The set is
            // scoped to this one top-level source; cross-source hardlinks
            // aren't deduped (rare; see `CopyScanResult::dedup_bytes`).
            // Each file's size and node come from `WalkEntry::sized`, following
            // where the walk follows: its own `lstat` on macOS and Linux, its
            // folder's bulk listing on Windows, where a read per file opens it.
            let mut dedup_bytes = 0u64;
            let mut seen_nodes = SeenNodes::default();

            // The same walk a transfer makes, so the count leaves out what
            // `list_directory_as_source` leaves out. The top level is the
            // person's selection, never filtered.
            let mut walk = cmdr_fs::dir_read::walk_sizes(&abs_path).filter_entry(|entry| {
                entry.depth() == 0
                    || !(is_walked_sidecar(&sidecars, entry)
                        || os_junk.leaves_out(entry.file_name(), entry.file_type().is_dir()))
            });
            // The folder the walk goes into next, as the OS and as the caller spell it.
            let mut entering: Option<(PathBuf, AppPathBuf)> = None;
            for entry in walk.by_ref() {
                if stop.should_stop_blocking() {
                    return Err(cmdr_fs::volume::scan_stopped());
                }
                let entered = entering.take();
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(e) => {
                        let is_left_out = entered.is_some_and(|(os, at)| {
                            unreadable.as_ref().is_some_and(|unreadable| {
                                os == e.path() && unreadable.goes_on_without(&at, &wont_open(&at, e.io_error()))
                            })
                        });
                        if is_left_out {
                            continue;
                        }
                        return Err(VolumeError::IoError {
                            message: e.to_string().into(),
                            raw_os_error: None,
                        });
                    }
                };
                let ft = entry.file_type();
                if ft.is_file() {
                    file_count += 1;
                    let sized = entry.sized();
                    if let Some(recorder) = &recorder
                        && let Some(at) = names.of(&entry)
                    {
                        let len = sized.as_ref().map(|sized| sized.len()).unwrap_or(0);
                        recorder.file(&at, len);
                    }
                    if let Ok(sized) = sized {
                        total_bytes += sized.len();
                        if entry.is_first_sighting(&sized, &mut seen_nodes) {
                            dedup_bytes += sized.len();
                        }
                    }
                } else if ft.is_dir() {
                    if (recorder.is_some() || unreadable.is_some())
                        && let Some(at) = names.of(&entry)
                    {
                        if let Some(recorder) = &recorder {
                            recorder.dir(&at);
                        }
                        entering = unreadable.is_some().then(|| (entry.path().to_path_buf(), at));
                    }
                    // The top-level stat below counts the scanned folder itself,
                    // a selected link to one included.
                    if entry.depth() > 0 {
                        dir_count += 1;
                    }
                } else if ft.is_symlink() && entry.depth() > 0 {
                    // One entry worth no bytes, as `scan_walk` and the preview
                    // count it (a junction too, on Windows). Not a SELECTED link
                    // (depth 0): the walk goes through it, and the top-level
                    // stat below answers for it.
                    file_count += 1;
                    if let Some(recorder) = &recorder
                        && let Some(at) = names.of(&entry)
                    {
                        recorder.file(&at, 0);
                    }
                }
            }

            // A link back up its own path, on a mount that lists it as a folder: one entry worth
            // no bytes, which the copy then skips (`transfer/volume/link_cycle.rs`).
            file_count += walk.loops_left_out();

            // One entry worth no bytes each, which the copy then skips
            // (`transfer/volume/unreached_rows.rs`).
            file_count += walk.unreached().len();

            // The top-level stat also counts a selected file the walk met as a link and the
            // scanned folder itself, and says what was selected without a re-stat downstream.
            let top_level_is_directory = top_meta.as_ref().map(|m| m.is_dir()).unwrap_or(false);

            // If the path is a single file, count it
            if let Some(ref meta) = top_meta {
                if meta.is_file() && file_count == 0 {
                    file_count = 1;
                    total_bytes = meta.len();
                    dedup_bytes = meta.len();
                } else if meta.is_dir() {
                    dir_count += 1;
                }
            }

            let (top_level_modified_at, top_level_created_at) =
                CopyScanResult::local_top_level_dates(top_meta.as_ref());
            Ok(CopyScanResult {
                file_count,
                dir_count,
                total_bytes,
                dedup_bytes,
                top_level_is_directory,
                top_level_modified_at,
                top_level_created_at,
            })
        })
        .await
        .expect("spawn_blocking scan_for_copy closure doesn't panic and the task is uncancelable")
    })
}

/// What the folder at `at` that didn't open with `error` answers, typed by the OS's own code.
fn wont_open(at: &AppPath, error: &std::io::Error) -> VolumeError {
    match OsErrorClass::of_io(error) {
        Some(OsErrorClass::AccessDenied | OsErrorClass::NotPermitted) => VolumeError::PermissionDenied {
            path: at.wire().into_owned(),
            raw_os_error: error.raw_os_error(),
        },
        _ => VolumeError::from_io_without_path(error),
    }
}

/// Whether `stat_error`, a following `stat` of the selected `path`, is a link whose target is
/// gone, rather than nothing at `path` at all, or a target on a server that's out.
fn leads_nowhere(stat_error: &std::io::Error, path: &std::path::Path) -> bool {
    stat_error.kind() == std::io::ErrorKind::NotFound
        && !crate::streams::server_is_out(stat_error)
        && std::fs::symlink_metadata(path).is_ok_and(|link| link.file_type().is_symlink())
}

/// A SELECTED link whose target is gone: one entry worth no bytes, as the walk counts a nested
/// one. ❌ Never a failed scan: the transfer leaves that one link out and carries on (#2287).
fn one_broken_link(as_called: &AppPath, recorder: Option<&dyn ScanRecorder>) -> CopyScanResult {
    if let Some(recorder) = recorder {
        recorder.file(as_called, 0);
    }
    CopyScanResult {
        file_count: 1,
        dir_count: 0,
        total_bytes: 0,
        dedup_bytes: 0,
        top_level_is_directory: false,
        top_level_modified_at: None,
        top_level_created_at: None,
    }
}

/// Walks each source in turn, asking `boundary` between paths and handing each walk the
/// stop so it also asks inside one. `subtree` is the sibling's crossing of one source.
pub(crate) fn scan_batch<'a>(
    paths: &'a [AppPathBuf],
    boundary: &'a ScanBoundary<'a>,
    subtree: impl Fn(&AppPath) -> Result<Subtree, VolumeError> + Send + Sync + 'a,
) -> Boxed<'a, BatchScanResult> {
    Box::pin(async move {
        let mut per_path = Vec::with_capacity(paths.len());
        for path in paths {
            boundary.check().await?;
            let scan = scan_subtree(
                subtree(path)?,
                boundary.stop(),
                boundary.recorder().cloned(),
                boundary.os_junk(),
                boundary.unreadable(),
            )
            .await?;
            boundary.counted(&scan).await?;
            per_path.push((path.clone(), scan));
        }
        Ok(cmdr_fs::volume::scan_walk::fold_batch(per_path))
    })
}

/// Names each entry the walk yields under the caller's app path of the scanned root: its
/// folder's app path joined with its own name (`AppNameBuf::from_native_os`), one name per
/// entry, ❌ never the whole native path read back per entry (a cost per depth, and a `..`
/// refusal). An entry whose name no app path holds goes unnamed with everything below it:
/// the recorder never hears of it, a hole in the tree, ❌ never a row that names another
/// file.
///
/// ❗ Ask it for every DIRECTORY the walk yields (the recorder asks for each entry it
/// records, and records every folder), so its stack follows the walk's depth.
struct EntryNames {
    /// The folders the walk is inside, by depth, the scanned root first: `None` below an
    /// unnamed one.
    inside: Vec<Option<AppPathBuf>>,
}

impl EntryNames {
    fn under(root: AppPathBuf) -> Self {
        Self {
            inside: vec![Some(root)],
        }
    }

    /// `entry`'s app path, or `None` under a name no app path holds.
    fn of(&mut self, entry: &cmdr_fs::dir_read::WalkEntry) -> Option<AppPathBuf> {
        let depth = entry.depth();
        self.inside.truncate(depth.max(1));
        if depth == 0 {
            return self.inside[0].clone();
        }
        let path = self.inside.get(depth - 1).and_then(Option::as_ref).and_then(|folder| {
            let name = AppNameBuf::from_native_os(entry.file_name()).ok()?;
            folder.join(&name).ok()
        });
        if entry.file_type().is_dir() {
            self.inside.push(path.clone());
        }
        path
    }
}

/// Whether the scan walk leaves `entry` out as an AppleDouble sidecar. Only a
/// `._` name pays for the `lstat`; a sidecar is a plain file, so its device is
/// its folder's.
fn is_walked_sidecar(sidecars: &SidecarRule, entry: &cmdr_fs::dir_read::WalkEntry) -> bool {
    if !entry.file_name().as_encoded_bytes().starts_with(b"._") {
        return false;
    }
    let (Some(dir), Ok(meta)) = (entry.path().parent(), entry.metadata()) else {
        return false;
    };
    sidecars.is_sidecar(dir, device_of(&meta), entry.file_name())
}
