//! "Open with" for a file only a ROUTE serves: an archive entry
//! (`/…/bundle.zip/docs/report.pdf`) or a blob in a repo's virtual `.git` trees. Neither
//! has a file of its own, so no app can open the path. Instead each launch pulls the
//! file into a FRESH temp and hands the app that copy.
//!
//! The sibling of the viewer's `materialize.rs`, whose pull it reuses, with its own
//! lifecycle:
//!
//! - **A fresh, read-only copy per launch.** A launched app has no close event, so no
//!   session or refcount could ever say when a copy is done with; and a copy shared
//!   across launches would cost archive-edit invalidation for nothing. The copy is
//!   `0o444`: the app opens a preview, and nothing it saves goes back into the archive.
//!   An app can still save into the copy's folder, so a changed copy goes to the Trash,
//!   never away (`open_with_copies.rs`).
//! - **Its own per-instance dir and prefix** (`<app_data_dir>/open-with-extract`,
//!   `.cmdr-open-with-*`). The viewer's reaper runs over a different dir and prefix, so
//!   neither can delete the other's live temps, and side-by-side dev / prod / worktree
//!   instances never share one.
//! - **Swept in the session, reaped at startup.** The process boundary is what marks a
//!   copy abandoned, so the startup reaper takes every untouched one, and a changed one
//!   to the Trash. Before each launch, a sweep also takes untouched copies past the
//!   newest few once they're old or over a size budget (`SESSION_SWEEP`), so a long
//!   session can't fill the disk; a changed copy waits for the next startup.
//! - **Listing apps against a stand-in.** LaunchServices answers no apps for a path
//!   with nothing at it (verified on macOS 27.0 with `URLsForApplicationsToOpenURL:`
//!   via `osascript`, 2026-10-01), and the menu is built before anything is pulled. So
//!   the app list is computed against an empty file with the same extension in this
//!   dir (`listing_path`), which LaunchServices types by extension exactly as it
//!   types the real entry. The UTI-based query that needs no file at all lives in
//!   `UniformTypeIdentifiers.framework`, which dyld refuses on the 10.15 floor. macOS only:
//!   Windows' Shell is asked by the extension alone, so it needs no stand-in.
//!
//! No Full Disk Access guard: the app data dir isn't TCC-protected.
//!
//! Only macOS and Windows have the "Open with" menu, so the pull half compiles there and
//! the stand-in half on macOS; the `_in` variants also compile under `test`, which
//! exercises them on every platform. The startup reaper and the event types build everywhere.

use std::path::{Path, PathBuf};
use std::sync::{LazyLock, RwLock};

use serde::{Deserialize, Serialize};

#[cfg(any(target_os = "macos", target_os = "windows", test))]
use super::materialize::{MaterializedFile, RoutedPullFailure, TempSpot, extract_routed_into};
#[cfg(any(target_os = "macos", target_os = "windows", test))]
use super::open_with_copies::{SweepPolicy, record_pull, sweep_launch_folders};
use super::open_with_copies::{left_by_an_earlier_run, reap_launch_folders};
use super::{ArchiveFailureKind, ViewerError};
#[cfg(any(target_os = "macos", target_os = "windows", test))]
use crate::file_system::volume::RoutedKind;
#[cfg(any(target_os = "macos", target_os = "windows", test))]
use crate::file_system::volume::manager::{app_path_routes_over_its_parent, get_volume_manager};
use cmdr_fs::ignore_poison::RwLockIgnorePoison;
#[cfg(any(target_os = "macos", target_os = "windows", test))]
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::LockedContainer;

/// Prefix on each launch's subdir, and on the stand-in dir: what the startup reaper
/// matches. A different family from the viewer's `.cmdr-viewer-`.
const TEMP_SUBDIR_PREFIX: &str = ".cmdr-open-with-";

/// The stand-ins' dir. Carries [`TEMP_SUBDIR_PREFIX`], so a launch reaps it too and it
/// refills on the next right-click.
const STAND_IN_DIRNAME: &str = ".cmdr-open-with-types";

/// The stand-in's file stem. Only its extension matters to LaunchServices.
#[cfg(any(target_os = "macos", test))]
const STAND_IN_STEM: &str = "stand-in";

/// Fallback dir under the OS temp dir before [`init_open_with_extract_dir`] runs (unit
/// tests, a not-yet-initialized process).
#[cfg(any(target_os = "macos", target_os = "windows"))]
const DEFAULT_DIRNAME: &str = "cmdr-open-with-extract";

/// Max bytes pulled for one launch. Larger than the viewer's 256 MiB preview cap: a
/// whole video or a big PDF is what people open in a real app. The declared size is
/// checked before a byte is written, so this is also the zip-bomb guard. It bounds one
/// copy; [`SESSION_SWEEP`] bounds their sum.
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub(crate) const OPEN_WITH_CAP_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// What the sweep before each launch lets go. Generous on purpose: a copy an app still
/// shows is one the person may come back to, so the newest four always stay, and an
/// older one goes after 12 hours, or sooner once the copies pass 4 GiB together.
#[cfg(any(target_os = "macos", target_os = "windows"))]
const SESSION_SWEEP: SweepPolicy = SweepPolicy {
    keep_newest: 4,
    max_age: std::time::Duration::from_secs(12 * 60 * 60),
    budget_bytes: 4 * 1024 * 1024 * 1024,
};

/// The per-instance dir, set at startup by [`init_open_with_extract_dir`].
static OPEN_WITH_DIR: LazyLock<RwLock<Option<PathBuf>>> = LazyLock::new(|| RwLock::new(None));

/// Records the per-instance dir and reaps what an earlier run left in it. Called once
/// at startup from `lib.rs` with `<app_data_dir>/open-with-extract`.
///
/// The reap runs on its own thread: it lists a folder and asks the Trash (an XPC round
/// trip per item), which the startup path on the main thread must not wait on. It takes
/// only what was there before `started`, so a launch this session can't lose its copy
/// to it.
pub fn init_open_with_extract_dir(dir: PathBuf) {
    let started = std::time::SystemTime::now();
    *OPEN_WITH_DIR.write_ignore_poison() = Some(dir.clone());
    // 8 MiB: the Trash is a framework call, which a small thread stack can overflow.
    let spawned = std::thread::Builder::new()
        .name("open-with-reaper".to_string())
        .stack_size(8 * 1024 * 1024)
        .spawn(move || reap_open_with_temps(&dir, started));
    if let Err(e) = spawned {
        log::warn!(target: "cmdr_lib::file_viewer", "couldn't start the open-with reaper, so last run's copies stay: {e}");
    }
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn open_with_dir() -> PathBuf {
    OPEN_WITH_DIR
        .read_ignore_poison()
        .clone()
        .unwrap_or_else(|| crate::config::temp_root().join(DEFAULT_DIRNAME))
}

/// Clears what an earlier run (one that ended before `started`) left in `dir`: the
/// stand-ins, every untouched copy, and, into the Trash, every copy an app changed.
fn reap_open_with_temps(dir: &Path, started: std::time::SystemTime) {
    reap_open_with_temps_with(dir, started, &|path| {
        cmdr_operations::move_to_trash_sync(path)
            .map(|_in_trash| ())
            .map_err(|e| e.to_string())
    });
}

/// [`reap_open_with_temps`] with the Trash passed in, for tests.
pub(super) fn reap_open_with_temps_with(
    dir: &Path,
    started: std::time::SystemTime,
    trash: &dyn Fn(&Path) -> Result<(), String>,
) {
    // Only last run's: a right-click this session may already have made a stand-in.
    let stand_ins = dir.join(STAND_IN_DIRNAME);
    if left_by_an_earlier_run(&stand_ins, started)
        && let Err(e) = cmdr_fs::dir_read::remove_dir_all(&stand_ins)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        log::debug!(target: "cmdr_lib::file_viewer", "couldn't remove the open-with stand-ins: {e}");
    }
    reap_launch_folders(
        dir,
        |name| name.starts_with(TEMP_SUBDIR_PREFIX) && name != STAND_IN_DIRNAME,
        started,
        trash,
    );
}

/// The in-session sweep of `dir` as of `now` (`open_with_copies::sweep_launch_folders`).
#[cfg(any(target_os = "macos", target_os = "windows", test))]
pub(super) fn sweep_open_with_copies_at(dir: &Path, now: std::time::SystemTime, policy: &SweepPolicy) {
    sweep_launch_folders(
        dir,
        |name| name.starts_with(TEMP_SUBDIR_PREFIX) && name != STAND_IN_DIRNAME,
        now,
        policy,
    );
}

/// Whether `name` is one of this family's subdirs (the reaper's match predicate).
#[cfg(test)]
pub(super) fn is_open_with_temp_name(name: &str) -> bool {
    name.starts_with(TEMP_SUBDIR_PREFIX)
}

/// Whether any of `paths` needs a pull before an app can open it. Pure string work, so
/// the menu handler can keep an ordinary launch on its synchronous path.
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub(crate) fn any_needs_extraction(paths: &[PathBuf]) -> bool {
    paths.iter().any(|path| {
        cmdr_fs::app_path::AppPathBuf::from_native(path).is_ok_and(|path| app_path_routes_over_its_parent(&path))
    })
}

/// `open-with-copy-refused`: an "Open with" click on a file only a route serves
/// couldn't copy it out, so no app was launched. The main window says why in a toast,
/// or, for a locked container, asks for its password (`unlock`); without it, the click
/// would do nothing at all.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
pub struct OpenWithCopyRefused {
    /// The file's own name, as the person sees it in the pane.
    pub file_name: String,
    /// The chosen app's display name (its bundle name without `.app`).
    pub app_name: String,
    pub reason: OpenWithCopyRefusal,
    /// Where the file sits, which the too-big toast names.
    pub source: OpenWithCopySource,
    /// What the password prompt needs to retry the launch. Set only for
    /// [`OpenWithCopyRefusal::NeedsPassword`], and only when the launch could be
    /// parked for a retry (`menu/open_with/retry.rs`).
    pub unlock: Option<OpenWithUnlock>,
}

/// The retry half of a password refusal: which container to unlock, and the parked
/// launch to re-run once it's unlocked. The app and the rows stay in Rust under
/// `retry_id`, so the frontend can retry only a launch the person already clicked,
/// ❌ never name an app or a file of its own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OpenWithUnlock {
    /// The parked launch `retry_open_with` re-runs. Good for one retry.
    pub retry_id: String,
    /// The volume the locked container lives on, as `unlock_container` takes it.
    pub parent_volume_id: String,
    /// The locked row, inside its container, as app text.
    pub path: String,
}

#[cfg(any(target_os = "macos", target_os = "windows", test))]
impl OpenWithCopyRefused {
    /// The notice for `refused`, a launch of the app named `app_name`. `retry_id` names
    /// the launch parked for a retry, which only a password refusal gets; a row with no
    /// app spelling (`app_text::of_native`) gets no prompt, since nothing could name it.
    pub(crate) fn new(refused: &RefusedCopy, app_name: String, retry_id: Option<String>) -> Self {
        let unlock = match (refused.reason, retry_id) {
            (OpenWithCopyRefusal::NeedsPassword { .. }, Some(retry_id)) => crate::app_text::of_native(&refused.path)
                .map(|path| OpenWithUnlock {
                    retry_id,
                    parent_volume_id: refused.parent_volume_id.clone(),
                    path,
                }),
            _ => None,
        };
        Self {
            file_name: display_name(refused.path.file_name(), &refused.path),
            app_name,
            reason: refused.reason,
            source: refused.source,
            unlock,
        }
    }
}

/// `open-with-copy-launched`: an "Open with" launch went ahead on read-only copies of
/// files only a route serves. The main window says so in a toast, since nothing else
/// tells the person that what the app saves there won't reach the original.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
pub struct OpenWithCopyLaunched {
    /// The first copied file's own name, as the person sees it in the pane.
    pub file_name: String,
    /// How many of the launched rows were copies.
    pub copy_count: u32,
    /// The chosen app's display name (its bundle name without `.app`).
    pub app_name: String,
}

#[cfg(any(target_os = "macos", target_os = "windows", test))]
impl OpenWithCopyLaunched {
    /// The notice for a launch of the app bundle at `app_path` on `launched`, what
    /// [`launch_paths`] made of `rows`; `None` when no row needed a copy.
    pub(crate) fn new(rows: &[PathBuf], launched: &[PathBuf], app_name: String) -> Option<Self> {
        let mut copied = rows.iter().zip(launched).filter(|(row, launched)| row != launched);
        let (first, _) = copied.next()?;
        Some(Self {
            file_name: display_name(first.file_name(), first),
            copy_count: u32::try_from(copied.count() + 1).unwrap_or(u32::MAX),
            app_name,
        })
    }
}

/// `name` as the person reads it, else the whole `fallback` path.
#[cfg(any(target_os = "macos", target_os = "windows", test))]
fn display_name(name: Option<&std::ffi::OsStr>, fallback: &Path) -> String {
    name.map_or_else(|| fallback.display().to_string(), |n| n.to_string_lossy().into_owned())
}

/// What served the file the copy was pulled from. The archive refusals only ever come
/// from an archive; a repo or backup snapshot's reads that break off are plain
/// `Unreadable`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum OpenWithCopySource {
    /// An entry inside a zip, tar, or 7z Cmdr browses like a folder.
    Archive,
    /// A blob in one of a repo's virtual `.git` history trees.
    RepoHistory,
    /// A file in one of a restic repo's backup snapshots.
    Backup,
}

#[cfg(any(target_os = "macos", target_os = "windows", test))]
impl From<RoutedKind> for OpenWithCopySource {
    fn from(routed: RoutedKind) -> Self {
        match routed {
            RoutedKind::Archive | RoutedKind::ArchiveInSnapshot | RoutedKind::NestedArchive => Self::Archive,
            RoutedKind::GitPortal => Self::RepoHistory,
            RoutedKind::Restic => Self::Backup,
        }
    }
}

/// Why the copy couldn't be made, in the terms the toast words differently.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum OpenWithCopyRefusal {
    /// Over `OPEN_WITH_CAP_BYTES` (`cap`), refused before a byte was written.
    TooLarge { cap: u64 },
    /// The startup disk hasn't room for the copy's `needed` bytes, refused before a
    /// byte was written.
    NotEnoughSpace { needed: u64 },
    /// The container (an archive, a restic repo) needs a password it hasn't been
    /// given, or was given a wrong one (`wrong_attempt`). The main window asks for it
    /// and retries the launch.
    NeedsPassword {
        container: LockedContainer,
        wrong_attempt: bool,
    },
    /// The archive is damaged or uses something this build can't decode.
    ArchiveUnreadable,
    /// The archive is past what Cmdr spends on reading one. It may be fine, and another
    /// app may open it.
    ArchiveTooLarge,
    /// Anything else: the source went away or couldn't be read.
    Unreadable,
}

impl From<&ViewerError> for OpenWithCopyRefusal {
    fn from(error: &ViewerError) -> Self {
        match error {
            ViewerError::TooLargeToPreview { cap, .. } => Self::TooLarge { cap: *cap },
            ViewerError::NotEnoughSpace { needed, .. } => Self::NotEnoughSpace { needed: *needed },
            ViewerError::NeedsPassword {
                container,
                wrong_attempt,
            } => Self::NeedsPassword {
                container: *container,
                wrong_attempt: *wrong_attempt,
            },
            ViewerError::Archive {
                failure: ArchiveFailureKind::TooLarge,
                ..
            } => Self::ArchiveTooLarge,
            ViewerError::Archive {
                failure: ArchiveFailureKind::Unsupported | ArchiveFailureKind::Link | ArchiveFailureKind::Unreadable,
                ..
            } => Self::ArchiveUnreadable,
            ViewerError::Io { .. }
            | ViewerError::NotFound { .. }
            | ViewerError::IsDirectory
            | ViewerError::SessionNotFound { .. }
            | ViewerError::Cancelled
            | ViewerError::OutOfRange
            | ViewerError::TimedOut
            | ViewerError::StoppedResponding
            | ViewerError::DestinationIsReadOnly
            // An archive in S3 cold storage can't be opened to copy a row out of it.
            | ViewerError::ColdStorage
            // Open somewhere else: the row can't be read until it's closed there.
            | ViewerError::FileInUse
            | ViewerError::LinkTargetUnreachable
            | ViewerError::LinkNeedsConsent
            | ViewerError::PermissionDenied { .. }
            | ViewerError::DeviceDisconnected
            | ViewerError::DirectConnectionOff => Self::Unreadable,
        }
    }
}

/// A launch that couldn't copy one of its rows out: which one, and why.
#[cfg(any(target_os = "macos", target_os = "windows", test))]
#[derive(Debug)]
pub(crate) struct RefusedCopy {
    pub(crate) path: PathBuf,
    pub(crate) reason: OpenWithCopyRefusal,
    pub(crate) source: OpenWithCopySource,
    /// The volume physically holding `path`, which an unlock names the container by.
    pub(crate) parent_volume_id: String,
    /// The pull's own failure, for the log.
    pub(crate) error: ViewerError,
}

/// What to hand the app: each path as it is, or a fresh read-only copy of one only a
/// route serves. Sweeps the copies earlier launches this session left first, so they
/// can't pile up. Blocking (it streams the file out): run it off the main thread.
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub(crate) fn launch_paths(paths: &[PathBuf]) -> Result<Vec<PathBuf>, RefusedCopy> {
    let dir = open_with_dir();
    sweep_open_with_copies_at(&dir, std::time::SystemTime::now(), &SESSION_SWEEP);
    launch_paths_in(paths, &dir, OPEN_WITH_CAP_BYTES)
}

/// [`launch_paths`] into an explicit dir under an explicit cap, for tests. A row that
/// can't be copied takes the copies already made for the rows before it along: no app
/// will ever open them.
#[cfg(any(target_os = "macos", target_os = "windows", test))]
pub(super) fn launch_paths_in(paths: &[PathBuf], dir: &Path, cap: u64) -> Result<Vec<PathBuf>, RefusedCopy> {
    let spot = TempSpot {
        dir,
        prefix: TEMP_SUBDIR_PREFIX,
        check_room: true,
    };
    let mut launched = Vec::with_capacity(paths.len());
    let mut copy_folders = Vec::new();
    for path in paths {
        match launch_path(path, spot, cap) {
            Ok(Some(copy)) => {
                copy_folders.push(copy.cleanup_dir);
                launched.push(copy.temp_file);
            }
            Ok(None) => launched.push(path.clone()),
            Err(refused) => {
                for folder in &copy_folders {
                    if let Err(e) = cmdr_fs::dir_read::remove_dir_all(folder) {
                        log::debug!(target: "cmdr_lib::file_viewer", "couldn't remove unlaunched copy {}: {e}", LogPrivate::path(folder));
                    }
                }
                return Err(refused);
            }
        }
    }
    Ok(launched)
}

/// One row's read-only copy, or `None` when the row opens as it is.
#[cfg(any(target_os = "macos", target_os = "windows", test))]
fn launch_path(path: &Path, spot: TempSpot<'_>, cap: u64) -> Result<Option<MaterializedFile>, RefusedCopy> {
    let Some(app) = cmdr_fs::app_path::AppPathBuf::from_native(path)
        .ok()
        .filter(|app| app_path_routes_over_its_parent(app))
    else {
        return Ok(None);
    };
    // `None`: the route didn't confirm (a real folder named `foo.zip`), so the path is a
    // real file and opens as it is.
    let volume_id = parent_volume_id(path);
    let copy =
        extract_routed_into(&app, volume_id.as_str(), spot, cap).map_err(|RoutedPullFailure { routed, error }| {
            RefusedCopy {
                path: path.to_path_buf(),
                reason: OpenWithCopyRefusal::from(&error),
                source: OpenWithCopySource::from(routed),
                parent_volume_id: volume_id.to_string(),
                error,
            }
        })?;
    if let Some(copy) = &copy {
        make_read_only(&copy.temp_file);
        // After the mode change, which touches ctime only: the record's mtime holds.
        record_pull(&copy.temp_file);
    }
    Ok(copy)
}

/// The volume physically holding `path`: the longest registered mount under it, else
/// the default (boot) volume. The menu carries paths only, and a route rides on its
/// parent drive's volume (`VolumeManager::mount_id_for_path` skips routed volumes).
#[cfg(any(target_os = "macos", target_os = "windows", test))]
fn parent_volume_id(path: &Path) -> cmdr_fs::volume::VolumeId {
    let manager = get_volume_manager();
    manager
        .mount_id_for_path(&path.to_string_lossy())
        .or_else(|| manager.default_volume_id())
        .unwrap_or_else(cmdr_fs::volume::root_volume_id)
}

/// Best-effort: a copy that stays writable still opens, it just doesn't say "locked".
#[cfg(any(target_os = "macos", target_os = "windows", test))]
fn make_read_only(file: &Path) {
    let result = std::fs::metadata(file).and_then(|meta| {
        let mut permissions = meta.permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(file, permissions)
    });
    if let Err(e) = result {
        log::debug!(
            target: "cmdr_lib::file_viewer",
            "open-with copy stays writable, {}: {e}",
            LogPrivate::file_path(file)
        );
    }
}

/// The path to ask LaunchServices about for `path`'s "Open with" apps: `path` itself, or
/// for a path only a route serves, a real empty file with the same extension.
#[cfg(target_os = "macos")]
pub(crate) fn listing_path(path: &Path) -> PathBuf {
    listing_path_in(path, &open_with_dir())
}

/// `listing_path` in an explicit dir, for tests.
#[cfg(any(target_os = "macos", test))]
pub(super) fn listing_path_in(path: &Path, dir: &Path) -> PathBuf {
    if !cmdr_fs::app_path::AppPathBuf::from_native(path).is_ok_and(|path| app_path_routes_over_its_parent(&path)) {
        return path.to_path_buf();
    }
    let stand_ins = dir.join(STAND_IN_DIRNAME);
    let stand_in = match path.extension() {
        Some(extension) => stand_ins.join(STAND_IN_STEM).with_extension(extension),
        None => stand_ins.join(STAND_IN_STEM),
    };
    if stand_in.is_file() {
        return stand_in;
    }
    match std::fs::create_dir_all(&stand_ins).and_then(|()| std::fs::File::create(&stand_in)) {
        Ok(_) => stand_in,
        Err(e) => {
            // Asking about the path itself answers no apps, which is what the menu said
            // before this existed; "Other…" still works.
            log::debug!(
                target: "cmdr_lib::file_viewer",
                "no open-with stand-in at {}: {e}",
                LogPrivate::file_path(&stand_in)
            );
            path.to_path_buf()
        }
    }
}
