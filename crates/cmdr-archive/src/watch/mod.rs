//! Live content watch on the backing `.zip` file.
//!
//! When an `ArchiveVolume` registers, it starts a watch so an external edit to
//! the archive (an editor rewriting it, a `cp` over it, an in-app mutation's
//! final rename) refreshes any open listing inside the zip.
//!
//! ## Why watch the parent directory, not the file
//!
//! macOS editors and every safe-overwrite (including this app's own temp+rename)
//! replace the file's inode: they write `foo.zip.tmp`, then atomically rename it
//! over `foo.zip`. A `notify` watch pinned to the OLD inode goes silent after
//! such a swap. Watching the archive's PARENT DIRECTORY (non-recursive) tracks
//! the stable directory inode instead, so it keeps firing across inode swaps with
//! no re-arming; we filter the directory's events down to the archive path. This
//! mirrors the local listing watcher (`file_system::watcher::start_watching`),
//! which watches a directory non-recursively for the same reason.
//!
//! ## Lifecycle (leak-free by construction)
//!
//! The [`ArchiveContentWatch`] handle lives in the `ArchiveVolume`. When the
//! archive LRU evicts the volume (or the app tears down), the volume's `Arc`
//! drops, this handle drops, and the `Debouncer`'s own `Drop` stops the OS watch.
//! [`active_watch_count`] observes the live-handle count, so a test can see that
//! a watch really did arm.

use cmdr_fs::volume::VolumeId;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use notify_debouncer_full::{
    Config, DebounceEventResult, Debouncer, NoCache, new_debouncer_opt,
    notify::{self, Event, EventKindMask, RecommendedWatcher, RecursiveMode},
};

use super::ArchiveIndexCache;
use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::firmlinks;
#[cfg(any(test, feature = "testing"))]
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::host::VolumeHost;

/// Debounce window for archive content events. Matches the listing watcher's
/// default so a burst of writes during a rewrite collapses into one refresh.
const ARCHIVE_WATCH_DEBOUNCE: Duration = Duration::from_millis(200);

/// Count of live archive content watches. Incremented when a watch starts,
/// decremented when its handle drops (eviction or teardown). It's process-wide,
/// so a test asserts presence rather than an exact total; that eviction leaks no
/// watcher is proven from the registry's `Arc` count instead.
static ACTIVE_ARCHIVE_WATCHES: AtomicUsize = AtomicUsize::new(0);

/// Number of archive content watches currently live. For tests and diagnostics.
pub fn active_watch_count() -> usize {
    ACTIVE_ARCHIVE_WATCHES.load(Ordering::SeqCst)
}

/// Handle for a live archive content watch. Holding it keeps the watch running;
/// dropping it stops the OS watch (via the `Debouncer`'s `Drop`) and releases the
/// live-count slot. Crate-private: `ArchiveVolume::start_content_watch` is the
/// one caller, and the host reaches the watch only through the volume.
pub(crate) struct ArchiveContentWatch {
    #[allow(
        dead_code,
        reason = "held to keep the stream alive; read only by the test-build `has_os_stream`"
    )]
    stream: WatchStream,
}

/// What keeps a content watch delivering: the OS stream, which disarms when dropped.
enum WatchStream {
    Notify(
        #[allow(dead_code, reason = "held only to keep the debouncer (and its OS watch) alive")]
        Box<Debouncer<RecommendedWatcher, NoCache>>,
    ),
    /// A test build's watch: the volume's bookkeeping (coverage, the live count, the
    /// drop on eviction) without an OS stream, so a test that asserts arming or
    /// eviction never waits on `fseventsd`. Gated on `testing` as well as `test`,
    /// because the app's test build compiles this crate without `cfg(test)`.
    #[cfg(any(test, feature = "testing"))]
    Scripted,
}

impl ArchiveContentWatch {
    /// Whether this watch holds an OS stream.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn has_os_stream(&self) -> bool {
        matches!(self.stream, WatchStream::Notify(_))
    }
}

impl Drop for ArchiveContentWatch {
    fn drop(&mut self) {
        ACTIVE_ARCHIVE_WATCHES.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Starts a content watch on `archive_path`'s parent directory, filtering events
/// down to the archive file. On a matching change it drops the stale parsed index
/// (`cache.clear()`, releasing the old `Arc`) and asks the host to refresh every
/// open listing inside the zip.
///
/// Returns `None` when the watch can't be established (no parent directory, or
/// `notify` refuses the path) — the caller then leaves `listing_watch_coverage`
/// reporting `None`, so a listing never claims freshness it can't back.
///
/// `archive_path` is the backing file's NATIVE path (what `notify` watches and
/// its events carry); `shown_at` is the same file's APP path, the one the refresh
/// names.
///
/// `parent_volume_id` is the archive's PARENT DRIVE id (the id the listing cache
/// keys on); the refresh re-resolves `(parent_volume_id, inner_path)` back to this
/// archive. `cache` is the volume's own `ArchiveIndexCache`, shared so the
/// callback can invalidate it. `host` supplies both the runtime the callback
/// spawns onto and the listing seam the refresh goes through.
pub(crate) fn start_watch(
    archive_path: PathBuf,
    shown_at: AppPathBuf,
    parent_volume_id: VolumeId,
    cache: Arc<ArchiveIndexCache>,
    host: VolumeHost,
) -> Option<ArchiveContentWatch> {
    let stream = arm_stream(archive_path, shown_at, parent_volume_id, cache, host)?;
    ACTIVE_ARCHIVE_WATCHES.fetch_add(1, Ordering::SeqCst);
    Some(ArchiveContentWatch { stream })
}

/// The OS half of a content watch. A test build arms `WatchStream::Scripted` unless
/// the archive opted in with `watch_for_real`; it still refuses an archive with no
/// parent directory to watch, as `notify` would. (Plain backticks: both are gated on
/// `testing`, so rustdoc can't always resolve a link.)
fn arm_stream(
    archive_path: PathBuf,
    shown_at: AppPathBuf,
    parent_volume_id: VolumeId,
    cache: Arc<ArchiveIndexCache>,
    host: VolumeHost,
) -> Option<WatchStream> {
    #[cfg(any(test, feature = "testing"))]
    if !REAL_STREAMS.lock_ignore_poison().contains(&archive_path) {
        return archive_path
            .parent()
            .is_some_and(cmdr_fs::disk::is_dir)
            .then_some(WatchStream::Scripted);
    }
    arm_notify_stream(archive_path, shown_at, parent_volume_id, cache, host)
        .map(|debouncer| WatchStream::Notify(Box::new(debouncer)))
}

/// Archive paths whose content watch arms a real OS stream in a test build.
#[cfg(any(test, feature = "testing"))]
static REAL_STREAMS: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<PathBuf>>> =
    std::sync::LazyLock::new(Default::default);

/// Makes `archive_path`'s content watch arm a real OS stream in this test build. Only
/// for a test that blocks on the OS delivering an event; keyed by path, not a global
/// switch, so it holds when every test shares one process.
#[cfg(any(test, feature = "testing"))]
pub fn watch_for_real(archive_path: &Path) {
    REAL_STREAMS.lock_ignore_poison().insert(archive_path.to_path_buf());
}

/// A debounced `notify` stream on the archive's parent directory, refreshing the
/// archive's listings whenever a batch touches the archive file.
fn arm_notify_stream(
    archive_path: PathBuf,
    shown_at: AppPathBuf,
    parent_volume_id: VolumeId,
    cache: Arc<ArchiveIndexCache>,
    host: VolumeHost,
) -> Option<Debouncer<RecommendedWatcher, NoCache>> {
    let watch_dir = archive_path.parent()?.to_path_buf();
    debouncer_on(&watch_dir, move |result: DebounceEventResult| {
        // The watched directory reports events for ALL its children; act only
        // when the batch touches our archive file. An `Err` counts too: on Windows
        // it's a deleted folder's other answer, beside its removal, and the last
        // thing the watch says.
        // A multi-volume set's later parts sit beside the first, in the
        // watched directory: the parse that read them named them.
        let parts = cache.later_part_names();
        if result.is_ok_and(|events| {
            !events
                .iter()
                .any(|event| event_targets_set(event, &archive_path, &parts))
        }) {
            return;
        }

        // Drop the stale parsed index so the re-read re-parses the new bytes
        // (the `(path, size, mtime)` key would miss anyway, but clearing also
        // releases the old `Arc` instead of leaking one index per edit).
        cache.clear();

        // The debouncer callback runs on notify-rs's own thread, which has no
        // Tokio runtime — `tokio::spawn` would panic there. `host.runtime()`
        // RESOLVES the app's runtime instead of inheriting an ambient one, so it
        // works from any thread (same rule as `file_system::watcher`).
        let volume_id = parent_volume_id.clone();
        let shown_at = shown_at.clone();
        let host = host.clone();
        host.runtime().spawn(async move {
            host.listings().refresh_archive_listings(&volume_id, &shown_at).await;
        });
    })
}

/// The OS stream on `watch_dir`, handing `on_batch` everything that happens to its children.
fn debouncer_on(
    watch_dir: &Path,
    on_batch: impl FnMut(DebounceEventResult) + Send + 'static,
) -> Option<Debouncer<RecommendedWatcher, NoCache>> {
    // `NoCache`: the default `FileIdMap` stats every sibling (through links) at arm
    // time and on each create, to pair renames this filter never reads (#1538).
    let mut debouncer = new_debouncer_opt::<_, RecommendedWatcher, NoCache>(
        // ❌ Never `Open`: the refresh reads the archive, so each one would ask for the next.
        // A write's close stays in, because it's all a program writing through a memory map gives.
        Config::default()
            .with_timeout(ARCHIVE_WATCH_DEBOUNCE)
            .with_notify_config(
                notify::Config::default().with_event_kinds(EventKindMask::CORE | EventKindMask::ACCESS_CLOSE),
            ),
        on_batch,
        NoCache,
    )
    .map_err(|e| log::warn!("archive watch: failed to create debouncer: {e}"))
    .ok()?;

    debouncer
        .watch(watch_dir, RecursiveMode::NonRecursive)
        .map_err(|e| {
            log::warn!(
                "archive watch: failed to watch {}: {e}",
                LogPrivate::dir_path(watch_dir)
            )
        })
        .ok()?;
    Some(debouncer)
}

/// Whether an event may have changed the archive: it names the file or one of its later parts,
/// it says events were lost (which names no child, and often no path at all), or it says the
/// folder around them went. The debouncer drops what it still held for a folder's children when
/// the folder goes, even one that's back by now, so that one event is all there is.
fn event_targets_set(event: &Event, archive_path: &Path, later_parts: &[String]) -> bool {
    event.need_rescan()
        || event.paths.iter().any(|path| {
            event_path_targets_set(path, archive_path, later_parts)
                || (event.kind.is_remove()
                    && archive_path
                        .parent()
                        .is_some_and(|folder| event_path_targets_archive(path, folder)))
        })
}

/// Whether a directory-watch event path refers to the archive file.
///
/// Compares on the firmlink/symlink-normalized forms, because on macOS FSEvents
/// reports canonical paths (`/private/tmp/…`) while the archive path is the
/// user-navigated form (`/tmp/…`) — the same rebasing the listing watcher does in
/// `rebase_event_path`. A raw comparison would miss every event for archives
/// under `/tmp`, `/var`, or `/etc`.
fn event_path_targets_archive(event_path: &Path, archive_path: &Path) -> bool {
    if event_path == archive_path {
        return true;
    }
    let event_normalized = firmlinks::normalize_path(&event_path.to_string_lossy());
    let archive_normalized = firmlinks::normalize_path(&archive_path.to_string_lossy());
    event_normalized == archive_normalized
}

/// Whether a directory-watch event path refers to the archive file or to one of
/// its later parts (`later_parts`: file names beside it, which the parse
/// generated from the archive's own name).
fn event_path_targets_set(event_path: &Path, archive_path: &Path, later_parts: &[String]) -> bool {
    event_path_targets_archive(event_path, archive_path)
        || later_parts
            .iter()
            .any(|part| event_path_targets_archive(event_path, &archive_path.with_file_name(part)))
}

#[cfg(test)]
mod host_seam_test;
#[cfg(test)]
mod watch_answers_test;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_matches_the_exact_archive_path() {
        assert!(event_path_targets_archive(
            Path::new("/Users/test_user_12/docs/bundle.zip"),
            Path::new("/Users/test_user_12/docs/bundle.zip"),
        ));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn event_matches_across_the_private_firmlink() {
        // FSEvents reports the canonical `/private/tmp/…`; the archive was
        // navigated as `/tmp/…`. Without normalization the watch never fires.
        assert!(event_path_targets_archive(
            Path::new("/private/tmp/work/bundle.zip"),
            Path::new("/tmp/work/bundle.zip"),
        ));
    }

    #[test]
    fn event_ignores_a_sibling_file_in_the_watched_directory() {
        // The parent-directory watch reports every child; a sibling must not
        // trigger an archive refresh.
        assert!(!event_path_targets_archive(
            Path::new("/Users/test_user_12/docs/other.txt"),
            Path::new("/Users/test_user_12/docs/bundle.zip"),
        ));
    }

    #[test]
    fn event_on_a_later_part_of_the_set_counts_as_the_archive() {
        let first = Path::new("/Users/test_user_12/docs/movie.part1.rar");
        let parts = ["movie.part2.rar".to_string(), "movie.part3.rar".to_string()];
        assert!(event_path_targets_set(
            Path::new("/Users/test_user_12/docs/movie.part3.rar"),
            first,
            &parts
        ));
        assert!(event_path_targets_set(first, first, &parts));
        // A part the parse never read (a fourth beyond the set's end) or a
        // neighbor isn't the archive.
        for other in ["movie.part4.rar", "notes.txt"] {
            assert!(!event_path_targets_set(
                &Path::new("/Users/test_user_12/docs").join(other),
                first,
                &parts
            ));
        }
        assert!(!event_path_targets_set(
            Path::new("/Users/test_user_12/other/movie.part2.rar"),
            first,
            &parts
        ));
    }

    #[test]
    fn lost_events_and_the_folder_going_count_as_the_archive() {
        use notify::event::{CreateKind, EventKind, Flag, RemoveKind};

        let archive = Path::new("/Users/test_user_12/docs/bundle.zip");
        let about = |kind: EventKind, path: &Path| Event::new(kind).add_path(path.to_path_buf());

        // The OS lost events, so the archive's own may be among them. It names no path, or on
        // macOS a folder above the watched one.
        assert!(event_targets_set(
            &Event::new(EventKind::Other).set_flag(Flag::Rescan),
            archive,
            &[]
        ));
        assert!(event_targets_set(
            &about(EventKind::Other, Path::new("/Users")).set_flag(Flag::Rescan),
            archive,
            &[]
        ));
        assert!(event_targets_set(
            &about(
                EventKind::Remove(RemoveKind::Any),
                Path::new("/Users/test_user_12/docs")
            ),
            archive,
            &[]
        ));
        for other in [
            about(
                EventKind::Create(CreateKind::Folder),
                Path::new("/Users/test_user_12/docs"),
            ),
            about(
                EventKind::Remove(RemoveKind::Any),
                Path::new("/Users/test_user_12/docs/other.zip"),
            ),
        ] {
            assert!(!event_targets_set(&other, archive, &[]), "{other:?}");
        }
    }

    #[test]
    fn event_ignores_a_prefix_similar_sibling() {
        // `bundle.zip.tmp` (an editor's temp) and `bundle.zipper` share a prefix
        // but aren't the archive; only the exact file counts.
        assert!(!event_path_targets_archive(
            Path::new("/Users/test_user_12/docs/bundle.zip.tmp"),
            Path::new("/Users/test_user_12/docs/bundle.zip"),
        ));
        assert!(!event_path_targets_archive(
            Path::new("/Users/test_user_12/docs/bundle.zipper"),
            Path::new("/Users/test_user_12/docs/bundle.zip"),
        ));
    }
}
