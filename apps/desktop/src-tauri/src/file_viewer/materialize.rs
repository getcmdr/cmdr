//! Previewing a file the OS can't open: bounded temp-materialization of one file
//! the viewer can only reach through a `Volume`.
//!
//! Two kinds of path have no `std::fs` file behind them:
//!
//! - a path a ROUTE serves: an archive entry or a blob in a repo's virtual `.git`
//!   trees (`/…/foo.zip/inner.txt`, `/…/.git/branches/main/src/lib.rs`);
//! - a path on a volume whose paths aren't OS-visible
//!   (`Volume::paths_are_os_visible`): a phone over ADB or MTP, an SFTP or WebDAV
//!   server, a direct SMB share whose mount went away (`adb://R58M1/sdcard/a.txt`).
//!
//! The viewer core is 100% `std::fs::File`-based (byte-seek, line-index, encoding,
//! media protocol) with no `Volume` seam, so neither can be opened directly. Instead
//! the file is streamed out to a bounded temp and the viewer opens THAT. Threading a
//! `Volume` byte-source through the whole viewer is a later refactor; this is the
//! deliberately simple bridge.
//!
//! Both kinds go through one code path on purpose: every volume answers
//! `get_metadata` and `open_read_stream`, and a second copy of the temp lifecycle
//! would drift. The only thing that reads the kind is the error mapping, where the
//! archive family has its own frontend copy and nothing else does.
//!
//! [`stat_for_pull`] then [`StatedPull::pull`] is the viewer's and Quick Look's pull, taken
//! apart by the kept copies (`copy_cache.rs`) so each can refuse past its own limit or reuse
//! a recent copy between the two; [`materialize_for_inspect`] is the agent's. All of them
//! cover both kinds through one locate step (`locate_pull`). The inspector's route-first
//! pipeline also takes the routed pull alone ([`extract_if_routed_for_inspect`]). The
//! byte-streaming half lives in `materialize_stream.rs`.
//!
//! Discipline this module owns:
//!
//! - **Whoever receives a [`MaterializedFile`] removes `cleanup_dir`.** The viewer and
//!   Quick Look hand theirs to the kept copies, which remove it two minutes after its last
//!   holder lets go; the agent's `inspect_file` (`tools/read/inspect/`) owns its temp for
//!   one read and removes it in a `Drop` guard.
//! - **Bounded, refuse-before-extract.** The volume reports the file's size UP
//!   FRONT (an archive from its central directory, the portal from the blob header,
//!   a phone or server from its stat), so an oversize file is refused with a typed
//!   [`ViewerError::TooLargeToPreview`] before a single byte is written. That's also
//!   the zip-bomb guard for preview: a streaming byte-cap is the belt-and-suspenders
//!   backstop against a reported size that understates the real one.
//! - **A snapshot, not a live view.** The temp is the file as it was at open. No
//!   watcher follows it, so tail mode and reload re-read the temp, never the source.
//! - **Reaper-friendly, per-instance temps.** Each extraction lives in its own
//!   `.cmdr-viewer-<uuid>/` subdir of a per-instance extract dir (under the app data
//!   dir, so side-by-side dev/prod/worktree instances never reap each other's live
//!   temps). The startup reaper removes any `.cmdr-viewer-*` subdir left by a crash.

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, RwLock};

use crate::file_system::volume::Volume;
use cmdr_fs::ignore_poison::RwLockIgnorePoison;

use super::ViewerError;
use super::host::pulls::{PreviewTemp, TempRemoval};
use super::pending_open::PendingOpen;
use super::volume_error::map_volume_error;
use crate::file_system::volume::RoutedKind;
use crate::volume_registry::{app_path_routes_over_its_parent, get_volume_manager};

// Draining a volume's read stream into the temp, under the cap.
#[path = "materialize_stream.rs"]
mod stream;

use stream::stream_to_file;
pub(crate) use stream::{StreamedMember, stream_member_to_temp_in, unless_stopped};

/// Max bytes to materialize for a single preview. Above this the open is refused
/// (typed) before any extraction, which doubles as the zip-bomb guard.
///
/// 256 MiB comfortably covers real preview content (documents, images, PDFs, most
/// media) while bounding the temp write, extraction time, and decompression
/// amplification. Chosen independently of the FE copy-selection ceiling
/// (`COPY_REFUSE_BYTES`, 100 MB) — that caps a *selection*, this caps a whole-entry
/// materialization.
pub(crate) const PREVIEW_CAP_BYTES: u64 = 256 * 1024 * 1024;

/// Prefix on each extraction's subdir. The startup reaper matches on it, and it's the
/// `.cmdr-` family the project uses for recoverable temps.
const TEMP_SUBDIR_PREFIX: &str = ".cmdr-viewer-";

/// Fallback extract-dir name under the OS temp dir when [`init_materialize_dir`]
/// hasn't run (unit tests, a not-yet-initialized process). Prod always initializes a
/// per-instance dir under the app data dir.
const DEFAULT_EXTRACT_DIRNAME: &str = "cmdr-viewer-extract";

/// The per-instance extract dir, stashed at startup by [`init_materialize_dir`].
static MATERIALIZE_DIR: LazyLock<RwLock<Option<PathBuf>>> = LazyLock::new(|| RwLock::new(None));

/// A successful extraction: the temp file to open, and the subdir to remove when done.
#[derive(Debug)]
pub(crate) struct MaterializedFile {
    /// The extracted file on local disk, named with the source's basename so the
    /// viewer shows the right title and classifies media by the right extension.
    pub(crate) temp_file: PathBuf,
    /// The `.cmdr-viewer-<uuid>/` subdir wrapping `temp_file`. Whoever receives this
    /// removes it: the viewer and Quick Look by handing it to the kept copies
    /// (`copy_cache.rs`), the agent's `inspect_file` in its own `Drop` guard.
    pub(crate) cleanup_dir: PathBuf,
}

/// A temp that owns `materialized`'s subdir and removes it on drop, matched by no view
/// switch (`PreviewTemp::unkeyed`): what the kept copies hold, a document's picture, and
/// downloaded bytes.
pub(crate) fn unkeyed_preview_temp(materialized: MaterializedFile) -> PreviewTemp {
    PreviewTemp::unkeyed(
        materialized.temp_file,
        Box::new(RemoveSubdir {
            cleanup_dir: materialized.cleanup_dir,
        }),
    )
}

/// Removes a pull's `.cmdr-viewer-<uuid>/` subdir when the copy's last holder drops it.
#[derive(Debug)]
struct RemoveSubdir {
    cleanup_dir: PathBuf,
}

impl TempRemoval for RemoveSubdir {}

impl Drop for RemoveSubdir {
    fn drop(&mut self) {
        if let Err(e) = cmdr_fs::dir_read::remove_dir_all(&self.cleanup_dir) {
            log::debug!(
                target: "cmdr_lib::file_viewer",
                "preview temp cleanup failed for {}: {e}",
                cmdr_fs::log_private::LogPrivate::dir_path(&self.cleanup_dir)
            );
        }
    }
}

/// Records the per-instance extract dir and reaps any orphans left in it by a crash.
/// Called once at startup from `lib.rs` with `<app_data_dir>/viewer-extract`.
pub fn init_materialize_dir(dir: PathBuf) {
    reap_orphan_temps(&dir);
    *MATERIALIZE_DIR.write_ignore_poison() = Some(dir);
}

/// The extract dir: the initialized per-instance dir, or an OS-temp fallback.
pub(crate) fn materialize_dir() -> PathBuf {
    MATERIALIZE_DIR
        .read_ignore_poison()
        .clone()
        .unwrap_or_else(|| crate::config::temp_root().join(DEFAULT_EXTRACT_DIRNAME))
}

/// Removes every `.cmdr-viewer-*` subdir in `dir` (orphaned extractions from a crash).
/// Best-effort: an unreadable dir or a failed remove is logged-then-ignored, never
/// fatal. The prefix guard means it can only ever touch our own extraction subdirs.
///
/// Unconditional, unlike open-with's reaper (`open_with_copies.rs`): nothing outside
/// Cmdr ever gets a viewer temp's path, so nothing else can have saved into one.
pub(super) fn reap_orphan_temps(dir: &Path) {
    let Ok(entries) = cmdr_fs::dir_read::read_dir(dir) else {
        return; // dir doesn't exist yet (first run) — nothing to reap.
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name.to_string_lossy().starts_with(TEMP_SUBDIR_PREFIX)
            && let Err(e) = cmdr_fs::dir_read::remove_dir_all(entry.path())
        {
            log::debug!(
                target: "cmdr_lib::file_viewer",
                "reap_orphan_temps: could not remove {}: {e}",
                cmdr_fs::log_private::LogPrivate::path(&entry.path())
            );
        }
    }
}

/// Whether `name` is one of our extraction subdirs (the reaper's match predicate).
#[cfg(test)]
pub(super) fn is_orphan_temp_name(name: &str) -> bool {
    name.starts_with(TEMP_SUBDIR_PREFIX)
}

/// Where a pull writes its temp: the dir, and the prefix its per-pull subdir takes,
/// which is what that family's reaper matches on.
#[derive(Clone, Copy)]
pub(super) struct TempSpot<'a> {
    pub(super) dir: &'a Path,
    pub(super) prefix: &'a str,
    /// Whether to refuse a pull the disk hasn't room for ([`room_refusal`]). Open-with's
    /// copies run to 2 GiB and are worth the NSURL query (about 0.6 s); a viewer preview
    /// stays under 256 MiB and opens without it.
    pub(super) check_room: bool,
}

impl<'a> TempSpot<'a> {
    /// The viewer's own family in `dir`.
    fn viewer(dir: &'a Path) -> Self {
        Self {
            dir,
            prefix: TEMP_SUBDIR_PREFIX,
            check_room: false,
        }
    }
}

/// A routed pull that couldn't be made, and which route served the path, so open-with's
/// toast can say where the file came from.
#[cfg(any(target_os = "macos", target_os = "windows", test))]
#[derive(Debug)]
pub(super) struct RoutedPullFailure {
    pub(super) routed: RoutedKind,
    pub(super) error: ViewerError,
}

/// [`extract_routed`] into another temp family's spot, unwatched: open-with's pull
/// (`open_with_extract.rs`), which has no window to close and no deadline to honor.
#[cfg(any(target_os = "macos", target_os = "windows", test))]
pub(super) fn extract_routed_into(
    requested: &AppPath,
    volume_id: &str,
    spot: TempSpot<'_>,
    cap: u64,
) -> Result<Option<MaterializedFile>, RoutedPullFailure> {
    let Some(route) = resolve_route(requested, volume_id) else {
        return Ok(None);
    };
    let routed = route.kind;
    tauri::async_runtime::block_on(pull_to_temp(
        route.volume,
        route.entry_path,
        spot,
        cap,
        Some(routed),
        &PendingOpen::new(),
        None,
    ))
    .map(Some)
    .map_err(|error| RoutedPullFailure { routed, error })
}

/// Whether opening `requested` may pull it into a temp first, so `viewer_open` can
/// grant the materialization budget. No I/O and no route confirm: it's a heuristic,
/// so over-granting to a mislabeled `.zip` is harmless.
///
/// Reads the registry with `get`, not `resolve`: a path that doesn't route is served
/// by `volume_id`'s own volume, and `resolve` may confirm a route with I/O.
///
/// `requested` is the path the frontend sent, read at the command edge.
pub(crate) fn open_may_materialize(requested: &AppPath, volume_id: &str) -> bool {
    app_path_routes_over_its_parent(requested)
        || get_volume_manager()
            .get(volume_id)
            .is_some_and(|volume| !volume.paths_are_os_visible())
}

/// A local copy of an image a Markdown document names, when the OS can't open it (on a
/// phone, inside a zip), else `Ok(None)` and the caller reads `requested` directly. Its
/// own `cap`, since one picture in a document has no business weighing what a whole
/// preview may; `open` watches the pull for a stall and `cancel` stops it when the
/// document's session closes.
pub(super) fn materialize_markdown_image(
    requested: &AppPath,
    volume_id: &str,
    cap: u64,
    open: &PendingOpen,
    cancel: &AtomicBool,
) -> Result<Option<PreviewTemp>, ViewerError> {
    let pulled = materialize_with(requested, volume_id, &materialize_dir(), cap, open, Some(cancel))?;
    Ok(pulled.map(unkeyed_preview_temp))
}

/// A temp holding `bytes` as `name`, for bytes no volume serves (a downloaded image):
/// the same family, dir, reaper, and cleanup as a pull's temp.
pub(super) fn write_preview_temp(name: &str, bytes: &[u8]) -> Result<PreviewTemp, ViewerError> {
    let cleanup_dir = materialize_dir().join(format!("{TEMP_SUBDIR_PREFIX}{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&cleanup_dir)?;
    let temp_file = cleanup_dir.join(temp_basename(name));
    if let Err(e) = std::fs::write(&temp_file, bytes) {
        let _ = cmdr_fs::dir_read::remove_dir_all(&cleanup_dir);
        return Err(e.into());
    }
    Ok(unkeyed_preview_temp(MaterializedFile { temp_file, cleanup_dir }))
}

/// A temp copy of the open `file` as `name`, at most [`PREVIEW_CAP_BYTES`]: the same family, dir, and reaper as a
/// pull's temp. Whoever receives it removes `cleanup_dir`.
pub(crate) fn temp_copy_of(file: std::fs::File, name: &str) -> Result<MaterializedFile, ViewerError> {
    use std::io::Read;
    let size = file.metadata()?.len();
    let too_large = |size| ViewerError::TooLargeToPreview {
        size,
        cap: PREVIEW_CAP_BYTES,
    };
    if size > PREVIEW_CAP_BYTES {
        return Err(too_large(size));
    }
    let cleanup_dir = materialize_dir().join(format!("{TEMP_SUBDIR_PREFIX}{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&cleanup_dir)?;
    let temp_file = cleanup_dir.join(temp_basename(name));
    // One byte past the cap tells a file that grew from one that fits.
    let copied = std::fs::File::create(&temp_file)
        .and_then(|mut temp| std::io::copy(&mut file.take(PREVIEW_CAP_BYTES + 1), &mut temp));
    let refused = match copied {
        Ok(copied) if copied <= PREVIEW_CAP_BYTES => return Ok(MaterializedFile { temp_file, cleanup_dir }),
        Ok(copied) => too_large(copied),
        Err(e) => e.into(),
    };
    let _ = cmdr_fs::dir_read::remove_dir_all(&cleanup_dir);
    Err(refused)
}

/// An uncached viewer pull into `dir` under `cap`, for tests.
#[cfg(test)]
pub(crate) fn materialize_for_viewer_with(
    requested: &AppPath,
    volume_id: &str,
    dir: &Path,
    cap: u64,
    open: &PendingOpen,
) -> Result<Option<MaterializedFile>, ViewerError> {
    materialize_with(requested, volume_id, dir, cap, open, None)
}

/// What `inspect_file` reads for `requested`: the same bounded temp the viewer uses,
/// with the inspector's per-path deadline stopping a pull at its next chunk boundary.
pub(crate) fn materialize_for_inspect(
    requested: &AppPath,
    volume_id: &str,
    cancel: &AtomicBool,
) -> Result<Option<MaterializedFile>, ViewerError> {
    materialize_cancellable(requested, volume_id, PREVIEW_CAP_BYTES, &PendingOpen::new(), cancel)
}

/// A bounded temp copy of `requested` when the OS can't open it (a route serves it, or
/// its volume's paths aren't OS-visible), at most `cap` bytes, stopped at its next chunk
/// when `cancel` flips or `open` is abandoned; `Ok(None)` when the OS opens it where it
/// is. `open` records the pull's progress for a stall watch (`pull_watch.rs`).
/// `inspect_file`'s read (at the preview cap, under its per-path deadline).
pub(crate) fn materialize_cancellable(
    requested: &AppPath,
    volume_id: &str,
    cap: u64,
    open: &PendingOpen,
    cancel: &AtomicBool,
) -> Result<Option<MaterializedFile>, ViewerError> {
    materialize_cancellable_in(requested, volume_id, &materialize_dir(), cap, open, cancel)
}

/// [`materialize_cancellable`] into `dir`, for tests.
pub(crate) fn materialize_cancellable_in(
    requested: &AppPath,
    volume_id: &str,
    dir: &Path,
    cap: u64,
    open: &PendingOpen,
    cancel: &AtomicBool,
) -> Result<Option<MaterializedFile>, ViewerError> {
    materialize_with(requested, volume_id, dir, cap, open, Some(cancel))
}

fn materialize_with(
    requested: &AppPath,
    volume_id: &str,
    dir: &Path,
    cap: u64,
    open: &PendingOpen,
    cancel: Option<&AtomicBool>,
) -> Result<Option<MaterializedFile>, ViewerError> {
    let Some(stated) = stat_for_pull(requested, volume_id, open, cancel)? else {
        return Ok(None);
    };
    stated.pull(dir, cap, open, cancel).map(Some)
}

/// Where a pull of `requested` reads from: the route serving it, or its own volume when that
/// volume's paths aren't OS-visible. `None` when the OS opens it where it is, or when its
/// volume isn't registered (an eject or unmount race: the caller's existence check answers).
fn locate_pull(requested: &AppPath, volume_id: &str) -> Option<PullSource> {
    if let Some(route) = resolve_route(requested, volume_id) {
        return Some(PullSource {
            volume: route.volume,
            entry_path: route.entry_path,
            routed: Some(route.kind),
        });
    }
    // Locality is `paths_are_os_visible`, ❌ never `supports_local_fs_access`: a
    // direct SMB share answers `false` there, yet its mounted path opens with
    // `std::fs` and keeps tail mode, so it stays a direct open until its mount goes.
    let resolved = tauri::async_runtime::block_on(get_volume_manager().resolve(volume_id, requested));
    let volume = resolved.volume?;
    if resolved.routed.is_some() || volume.paths_are_os_visible() {
        return None;
    }
    Some(PullSource {
        volume,
        entry_path: resolved.path,
        routed: None,
    })
}

/// A file the OS can't open, located and stat'ed before a byte of it is pulled. Every pull
/// here takes these two steps; the kept copies take them apart, so a caller can refuse past its
/// own limit and reuse a recent copy (`copy_cache.rs`) before pulling.
pub(crate) struct StatedPull {
    /// Where the bytes come from, and which route (if any) serves them.
    pub(crate) source: PullSource,
    /// The source's metadata, as its volume declared it.
    pub(crate) entry: cmdr_fs::entry::FileEntry,
}

/// [`StatedPull`] for `requested` on `volume_id`, or `Ok(None)` when the OS opens it where it
/// is. Refuses a folder; stops early when `cancel` flips or `open` is abandoned. Blocking.
pub(crate) fn stat_for_pull(
    requested: &AppPath,
    volume_id: &str,
    open: &PendingOpen,
    cancel: Option<&AtomicBool>,
) -> Result<Option<StatedPull>, ViewerError> {
    let Some(source) = locate_pull(requested, volume_id) else {
        return Ok(None);
    };
    let entry = tauri::async_runtime::block_on(stat_source(&source, open, cancel))?;
    Ok(Some(StatedPull { source, entry }))
}

impl StatedPull {
    /// Pulls the file into a fresh temp in `dir`, at most `cap` bytes, stopped at its next
    /// chunk when `cancel` flips or `open` is abandoned. Blocking.
    pub(crate) fn pull(
        &self,
        dir: &Path,
        cap: u64,
        open: &PendingOpen,
        cancel: Option<&AtomicBool>,
    ) -> Result<MaterializedFile, ViewerError> {
        tauri::async_runtime::block_on(pull_stated(
            &self.source,
            &self.entry,
            TempSpot::viewer(dir),
            cap,
            open,
            cancel,
        ))
    }
}

/// The route-only materializer for `inspect_file`, with its per-path cancellation.
/// Uses the shared volume-manager routing, including archives on remote parents.
pub(crate) fn extract_if_routed_for_inspect(
    requested: &AppPath,
    volume_id: &str,
    cancel: &AtomicBool,
) -> Result<Option<MaterializedFile>, ViewerError> {
    extract_routed_cancellable(requested, volume_id, PREVIEW_CAP_BYTES, cancel)
}

/// `entry` of the archive `volume` serves, for `inspect_file` reading an archive through a volume of its own
/// (`tools/read/inspect/held.rs`): the same bounded temp, with no look at what the manager routes the path to.
pub(crate) fn extract_from_archive_for_inspect(
    volume: std::sync::Arc<dyn Volume>,
    entry: AppPathBuf,
    cancel: &AtomicBool,
) -> Result<MaterializedFile, ViewerError> {
    tauri::async_runtime::block_on(pull_to_temp(
        volume,
        entry,
        TempSpot::viewer(&materialize_dir()),
        PREVIEW_CAP_BYTES,
        Some(RoutedKind::Archive),
        &PendingOpen::new(),
        Some(cancel),
    ))
}

/// A routed pull (a file inside an archive, a blob in a repo's `.git` trees) into the
/// viewer's own bounded temp, at most `cap` bytes, stopped at its next chunk when `cancel`
/// flips: `inspect_file`'s look inside. `Ok(None)` for a path with a file of its own.
fn extract_routed_cancellable(
    requested: &AppPath,
    volume_id: &str,
    cap: u64,
    cancel: &AtomicBool,
) -> Result<Option<MaterializedFile>, ViewerError> {
    extract_routed(
        requested,
        volume_id,
        TempSpot::viewer(&materialize_dir()),
        cap,
        &PendingOpen::new(),
        Some(cancel),
    )
}

/// Route extraction with an explicit dir + cap, for tests.
#[cfg(test)]
pub(crate) fn extract_if_routed_with(
    requested: &AppPath,
    volume_id: &str,
    dir: &Path,
    cap: u64,
) -> Result<Option<MaterializedFile>, ViewerError> {
    extract_routed(
        requested,
        volume_id,
        TempSpot::viewer(dir),
        cap,
        &PendingOpen::new(),
        None,
    )
}

/// The route half of a pull, watched by `open`.
fn extract_routed(
    requested: &AppPath,
    volume_id: &str,
    spot: TempSpot<'_>,
    cap: u64,
    open: &PendingOpen,
    cancel: Option<&AtomicBool>,
) -> Result<Option<MaterializedFile>, ViewerError> {
    let Some(route) = resolve_route(requested, volume_id) else {
        return Ok(None);
    };
    tauri::async_runtime::block_on(pull_to_temp(
        route.volume,
        route.entry_path,
        spot,
        cap,
        Some(route.kind),
        open,
        cancel,
    ))
    .map(Some)
}

/// A path a route serves: the volume the route minted, the path to read on it, and
/// which route it was.
struct Route {
    volume: std::sync::Arc<dyn Volume>,
    entry_path: AppPathBuf,
    kind: RoutedKind,
}

/// The route serving `requested`, or `None` when it has a file of its own.
fn resolve_route(requested: &AppPath, volume_id: &str) -> Option<Route> {
    // Only a path with no file of its own is materialized. The `.zip` file ITSELF
    // is a regular file: viewing it shows its raw bytes like any binary file
    // (extracting inner "" would address the archive ROOT — a directory — and
    // error). Pure string pre-filter (no I/O); `resolve` below does the
    // parent-aware confirm, so a mislabeled `.zip`, a remote-only archive, and a
    // `.git` that isn't a repository are all handled there.
    if !app_path_routes_over_its_parent(requested) {
        return None;
    }
    let resolved = tauri::async_runtime::block_on(get_volume_manager().resolve(volume_id, requested));
    let kind = resolved.routed?;
    // `None`: the route confirmed but the volume vanished (unmount / evict race). Treat
    // as unrouted; the caller's existence check surfaces NotFound.
    let volume = resolved.volume?;
    Some(Route {
        volume,
        entry_path: resolved.path,
        kind,
    })
}

/// What a pull reads: the volume, the path on it, and the route that minted the volume
/// (`None` for a volume the OS can't open).
pub(crate) struct PullSource {
    volume: std::sync::Arc<dyn Volume>,
    entry_path: AppPathBuf,
    /// The route serving the path, `None` for a volume whose paths aren't OS-visible.
    pub(crate) routed: Option<RoutedKind>,
}

/// Streams one file to a fresh temp subdir in `spot`, refusing an oversize file
/// before writing anything. `routed` is the route that minted `volume`, or `None`
/// for a volume the OS can't open.
async fn pull_to_temp(
    volume: std::sync::Arc<dyn Volume>,
    entry_path: AppPathBuf,
    spot: TempSpot<'_>,
    cap: u64,
    routed: Option<RoutedKind>,
    open: &PendingOpen,
    cancel: Option<&AtomicBool>,
) -> Result<MaterializedFile, ViewerError> {
    let source = PullSource {
        volume,
        entry_path,
        routed,
    };
    pull_source(&source, spot, cap, open, cancel).await
}

/// [`pull_to_temp`] for a located source: its stat, then its bytes.
async fn pull_source(
    source: &PullSource,
    spot: TempSpot<'_>,
    cap: u64,
    open: &PendingOpen,
    cancel: Option<&AtomicBool>,
) -> Result<MaterializedFile, ViewerError> {
    let meta = stat_source(source, open, cancel).await?;
    pull_stated(source, &meta, spot, cap, open, cancel).await
}

/// The source's metadata, refusing a folder. Size + kind come from the volume's metadata
/// (an archive's central directory, the portal's tree entry, a phone's or server's stat),
/// never a decompression or a content read, so a refusal lands BEFORE we create a temp or
/// stream a byte.
async fn stat_source(
    source: &PullSource,
    open: &PendingOpen,
    cancel: Option<&AtomicBool>,
) -> Result<cmdr_fs::entry::FileEntry, ViewerError> {
    if let Some(stopped) = stopped_error(open, cancel) {
        return Err(stopped);
    }
    let meta = source
        .volume
        .get_metadata(&source.entry_path)
        .await
        .map_err(|e| map_volume_error(e, source.routed, &source.entry_path))?;
    if let Some(stopped) = stopped_error(open, cancel) {
        return Err(stopped);
    }
    if meta.is_directory {
        return Err(ViewerError::IsDirectory);
    }
    Ok(meta)
}

/// Streams a stat'ed source to a fresh temp subdir in `spot`, refusing it first when its
/// declared size is over `cap` (or, where `spot` asks, over the room on the disk).
async fn pull_stated(
    source: &PullSource,
    meta: &cmdr_fs::entry::FileEntry,
    spot: TempSpot<'_>,
    cap: u64,
    open: &PendingOpen,
    cancel: Option<&AtomicBool>,
) -> Result<MaterializedFile, ViewerError> {
    let declared = meta.size.unwrap_or(0);
    if declared > cap {
        return Err(ViewerError::TooLargeToPreview { size: declared, cap });
    }
    if spot.check_room
        && let Some(refused) = room_refusal(declared, available_bytes_at(spot.dir))
    {
        return Err(refused);
    }

    let cleanup_dir = spot.dir.join(format!("{}{}", spot.prefix, uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&cleanup_dir)?;
    let temp_file = cleanup_dir.join(temp_basename(&meta.name.wire()));

    // Any failure past this point must not leave the subdir behind.
    match stream_to_file(
        source.volume.as_ref(),
        &source.entry_path,
        &temp_file,
        cap,
        meta.size,
        source.routed,
        open,
        cancel,
    )
    .await
    {
        Ok(()) => Ok(MaterializedFile { temp_file, cleanup_dir }),
        Err(e) => {
            let _ = cmdr_fs::dir_read::remove_dir_all(&cleanup_dir);
            Err(e)
        }
    }
}

/// The refusal for a pull of `needed` bytes onto a disk with `available` free, if it
/// can't fit. No answer goes ahead: a full disk then stops the write mid-pull.
pub(super) fn room_refusal(needed: u64, available: Option<u64>) -> Option<ViewerError> {
    available
        .filter(|&available| available < needed)
        .map(|available| ViewerError::NotEnoughSpace { needed, available })
}

/// Free bytes on the volume holding `dir`, purgeable space counted (what Finder shows),
/// asked of the nearest folder that exists: `dir` itself is made on the first pull.
fn available_bytes_at(dir: &Path) -> Option<u64> {
    let existing = dir.ancestors().find(|ancestor| ancestor.exists())?;
    cmdr_local::space::get_space_info_for_path(existing)
        .ok()?
        .available_bytes()
}

fn stopped_error(open: &PendingOpen, cancel: Option<&AtomicBool>) -> Option<ViewerError> {
    if cancel.is_some_and(|cancel| cancel.load(Ordering::Relaxed)) {
        Some(ViewerError::Cancelled)
    } else {
        open.abandoned_error()
    }
}

/// A safe single-component filename for the temp, derived from the source's basename.
/// Empty or separator-bearing names fall back to a fixed name (the subdir already
/// guarantees uniqueness; this only affects the viewer's displayed title + extension).
fn temp_basename(entry_name: &str) -> String {
    // A listed name, read as the one name it must be (no `/`, `.`, `..`, or NUL).
    if cmdr_fs::app_path::AppName::from_listed_text(entry_name).is_ok() {
        entry_name.to_string()
    } else {
        "preview".to_string()
    }
}
