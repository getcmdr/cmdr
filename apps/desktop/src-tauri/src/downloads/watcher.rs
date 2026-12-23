//! `~/Downloads` watcher.
//!
//! Recursive `notify` watch (via `notify-debouncer-full`) on the resolved
//! Downloads directory. Filters each debounced event through
//! [`super::is_eligible`] and the [`super::IgnoreSet`] (Cmdr-own writes), then
//! pushes survivors into [`super::LatestRing`] and emits a `download-detected`
//! Tauri event.
//!
//! ## Lifecycle
//!
//! Tied to the FDA gate (`crate::fda_gate::is_fda_pending_runtime`). At
//! startup and on every main-window focus transition, `lib.rs` calls
//! [`refresh_runtime`](super::runtime::refresh_runtime) which starts the watcher when the gate is open and
//! stops it when the gate closes. The watcher holds no FDA-protected state
//! beyond its `notify` handle; dropping the handle releases the OS watch.
//!
//! ## Event classification
//!
//! `notify_debouncer_full::DebouncedEvent` carries the raw `notify::Event`
//! plus debounce timestamps. We translate each into an [`EventSummary`] then
//! ask [`classify_event`] for the path (if any) to surface. This keeps the
//! decision logic pure and testable without constructing `DebouncedEvent`
//! fixtures.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use notify::{
    EventKind, EventKindMask, RecommendedWatcher, RecursiveMode, Watcher,
    event::{ModifyKind, RenameMode},
};
use notify_debouncer_full::{Config, DebounceEventResult, DebouncedEvent, Debouncer, NoCache, new_debouncer_opt};
use serde::{Deserialize, Serialize};
use tauri::AppHandle;
use tauri_specta::Event as _;

use super::{IgnoreSet, LatestRing, is_eligible};

/// How long an `IgnoreSet` entry lives by default. Browser FS events land
/// within a few hundred ms of the syscall; 5 s is plenty of headroom.
pub const DEFAULT_IGNORE_TTL: Duration = Duration::from_secs(5);

/// Recursion cap for the cold-start [`scan_latest`] fallback. Six levels
/// covers realistic browser landings (`~/Downloads/Chrome/extracted/a/b/c/file`)
/// without devolving into a worst-case full-tree walk when a user has
/// stockpiled deep archives. The cold path is rare (ring empty AND fallback
/// requested), but the scan runs in a `spawn_blocking` task — the cap keeps
/// that task short-lived even in the pathological case.
pub(crate) const SCAN_MAX_DEPTH: usize = 6;

/// `notify-debouncer-full` window. Matches the listing watcher's default
/// (200 ms), small enough that the toast feels prompt but big enough that the
/// rename pair from a browser's `.crdownload` → final dance collapses into
/// one batched call.
const DEBOUNCE_MS: u64 = 200;

/// Payload of the `download-detected` Tauri event. Typed via `tauri_specta`;
/// the struct name carries an `…Event` suffix, so it pins the wire name with
/// `event_name`. The production `AppHandleSink` emits it through the typed
/// `Event::emit`; the `EventSink` trait stays untyped so test sinks don't need
/// a running Tauri app.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
#[tauri_specta(event_name = "download-detected")]
pub struct DownloadDetectedEvent {
    pub path: String,
    pub parent_dir: String,
    pub file_name: String,
    /// Milliseconds since the Unix epoch.
    pub observed_at_ms: u64,
    /// `true` when the file sits in a subdirectory under the Downloads root,
    /// `false` when it's a direct child.
    pub in_subdir: bool,
    /// Best-effort file size. `None` if the stat failed (file already gone,
    /// permission denied, etc.).
    pub size_bytes: Option<u64>,
}

/// Errors when starting the watcher.
#[derive(Debug, thiserror::Error)]
pub enum WatcherError {
    /// `notify-debouncer-full` couldn't build a debouncer.
    #[error("Failed to create downloads debouncer: {0}")]
    Debouncer(notify::Error),
    /// `Debouncer::watch` failed to attach to the resolved Downloads dir.
    #[error("Failed to watch Downloads dir: {0}")]
    Watch(notify::Error),
}

/// Resolve the Downloads directory: `dirs::download_dir()` with a `$HOME/Downloads` fallback.
///
/// Returns `None` if neither lookup succeeds (no `HOME`, no XDG dir, etc.).
///
/// Under `CMDR_E2E_MODE` this resolves to the run's isolated Downloads dir
/// instead. Watching the real `~/Downloads` during a test run means any browser
/// download lands a `download-detected` toast in whatever spec is mid-flight,
/// which the overlay-leak guard then reports against a test that never touched
/// it. `CMDR_DATA_DIR` already isolates persisted state; this closes the same
/// hole for the one directory the app watches outside it.
pub fn resolved_downloads_dir() -> Option<PathBuf> {
    if let Some(isolated) = crate::test_mode::e2e_downloads_dir() {
        return Some(isolated);
    }
    dirs::download_dir().or_else(|| dirs::home_dir().map(|h| h.join("Downloads")))
}

/// Sink for `download-detected` events. Production uses [`AppHandleSink`];
/// tests use an mpsc-backed sink so they don't need a running Tauri app.
pub trait EventSink: Send + Sync + 'static {
    fn emit(&self, event: DownloadDetectedEvent);
}

/// `AppHandle`-backed sink. Forwards each event to the frontend via the typed
/// `Event::emit`.
pub struct AppHandleSink {
    app: AppHandle,
}

impl AppHandleSink {
    pub fn new(app: AppHandle) -> Self {
        Self { app }
    }
}

impl EventSink for AppHandleSink {
    fn emit(&self, event: DownloadDetectedEvent) {
        if let Err(err) = event.emit(&self.app) {
            log::warn!(
                target: "downloads::watcher",
                "Failed to emit download-detected event: {err}",
            );
        }
    }
}

/// Internal classifier input. One per `notify::Event` after we collapse
/// `paths` and the `kind` into the shape `classify_event` cares about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum EventSummary {
    /// File or final-form create. `notify::EventKind::Create(_)`.
    Create(PathBuf),
    /// Rename carrying both endpoints in one event (`RenameMode::Both`).
    RenameBoth { from: PathBuf, to: PathBuf },
    /// Half a rename pair (`RenameMode::To`). We only act on the `To`
    /// variant; debouncing usually upgrades this to `RenameBoth`, but on
    /// systems where it doesn't, the `To` half still carries the final-form
    /// path.
    RenameTo(PathBuf),
    /// A rename half whose direction the platform didn't state
    /// (`RenameMode::Any`), which is every half macOS FSEvents reports.
    /// Either endpoint can arrive this way, so eligibility decides: the
    /// vanished `from` path fails its `fs::metadata` stat and drops, while the
    /// surviving `to` path carries the final-form name.
    RenameAny(PathBuf),
    /// Anything we deliberately drop: modify-content, attribute changes,
    /// access, removes, `RenameFrom` alone, etc. Carried for tests but never
    /// emits.
    Other,
}

/// What [`classify_event`] decided to surface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Classification {
    /// Surface this path (already eligible AND not ignored).
    Emit(PathBuf),
    /// Suppress: matched the ignore set, on either half of a rename or a
    /// direct create.
    Suppressed,
    /// Dropped: ineligible (hidden, partial suffix, directory) or unhandled
    /// event kind. No toast, no log.
    Dropped,
}

/// Decide what to do with one classified event.
///
/// Pure function: takes a pre-computed [`EventSummary`] and the ignore set,
/// plus an `is_eligible_fn` so tests can inject a stub that doesn't touch
/// the disk. The default caller passes [`is_eligible`].
pub(crate) fn classify_event(
    summary: &EventSummary,
    ignore_set: &IgnoreSet,
    is_eligible_fn: &dyn Fn(&Path) -> bool,
) -> Classification {
    match summary {
        EventSummary::Create(path) => {
            if ignore_set.is_pending(path) {
                return Classification::Suppressed;
            }
            if is_eligible_fn(path) {
                Classification::Emit(path.clone())
            } else {
                Classification::Dropped
            }
        }
        EventSummary::RenameBoth { from, to } => {
            // If either endpoint is in the ignore set, this rename came from
            // Cmdr (own write to a final path, or own move-out). Drop both
            // halves silently.
            if ignore_set.is_pending(from) || ignore_set.is_pending(to) {
                return Classification::Suppressed;
            }
            if is_eligible_fn(to) {
                Classification::Emit(to.clone())
            } else {
                Classification::Dropped
            }
        }
        // `RenameAny` gets the same treatment as `RenameTo` on purpose:
        // eligibility stats the path, so a direction-less half naming a file
        // that no longer exists (the `from` side) drops without a separate
        // existence probe.
        EventSummary::RenameTo(path) | EventSummary::RenameAny(path) => {
            if ignore_set.is_pending(path) {
                return Classification::Suppressed;
            }
            if is_eligible_fn(path) {
                Classification::Emit(path.clone())
            } else {
                Classification::Dropped
            }
        }
        EventSummary::Other => Classification::Dropped,
    }
}

/// Translate one `DebouncedEvent` into zero or more [`EventSummary`]s.
///
/// `notify` emits one event per filesystem operation. For renames the
/// debouncer usually pairs them (`RenameMode::Both` with two paths), but not
/// always: we fall back to per-half summaries. The output preserves
/// multiplicity (a single `Create` with two paths becomes two summaries).
pub(crate) fn translate_debounced(event: &DebouncedEvent) -> Vec<EventSummary> {
    match &event.kind {
        EventKind::Create(_) => event.paths.iter().cloned().map(EventSummary::Create).collect(),
        EventKind::Modify(ModifyKind::Name(mode)) => match mode {
            RenameMode::Both if event.paths.len() >= 2 => {
                vec![EventSummary::RenameBoth {
                    from: event.paths[0].clone(),
                    to: event.paths[1].clone(),
                }]
            }
            RenameMode::To => event.paths.iter().cloned().map(EventSummary::RenameTo).collect(),
            // macOS FSEvents cannot associate a rename's two halves, so it
            // reports both as `Any` and the debouncer pairs them by file ID.
            // When that pairing misses (a move IN from outside the watch, or a
            // create the kernel coalesced into the rename so the old path's ID
            // was never cached), the final-form path arrives only here.
            RenameMode::Any => event.paths.iter().cloned().map(EventSummary::RenameAny).collect(),
            // `From` alone names a path that's gone, and `Other` is unusable.
            _ => vec![EventSummary::Other],
        },
        // Modify-content, attribute changes, access, removes, etc.
        _ => vec![EventSummary::Other],
    }
}

/// What the debouncer calls with each batch, and what a scripted test watcher
/// calls by hand: one closure, so both reach exactly the same handling.
pub(crate) type BatchHandler = Arc<dyn Fn(DebounceEventResult) + Send + Sync>;

/// Handle to the running watcher. Drop to stop watching.
pub struct DownloadsWatcher {
    // Held to keep the OS watch alive; never read directly. `None` only for a
    // scripted test watcher, which arms nothing with the OS.
    #[allow(dead_code, reason = "Debouncer must outlive the watcher to keep notify alive")]
    debouncer: Option<Debouncer<RecommendedWatcher, DownloadsCache>>,
    ignore_set: Arc<IgnoreSet>,
    latest_ring: Arc<LatestRing>,
    downloads_root: PathBuf,
    /// The handler [`Self::deliver`] feeds. Only a scripted watcher has one.
    #[cfg(test)]
    scripted: Option<BatchHandler>,
}

impl DownloadsWatcher {
    /// Start a watcher on the user's resolved Downloads directory and emit
    /// events through `app`. Returns `Err(WatcherError)` if `notify` couldn't
    /// attach (missing dir, permission denied, etc.).
    pub fn start(app: &AppHandle) -> Result<Self, WatcherError> {
        let root = resolved_downloads_dir().unwrap_or_else(|| PathBuf::from("/tmp/cmdr-downloads-missing"));
        // The E2E root is a throwaway path that nothing else creates, and
        // `notify` can't attach to a directory that doesn't exist yet.
        if crate::test_mode::is_e2e_mode() {
            let _ = std::fs::create_dir_all(&root);
        }
        let sink: Arc<dyn EventSink> = Arc::new(AppHandleSink::new(app.clone()));
        Self::start_at(root, sink)
    }

    /// Test-friendly constructor: watch `downloads_root` and route events to
    /// `sink`. Production code uses [`Self::start`].
    ///
    /// `downloads_root` is canonicalized so it matches the paths `notify`
    /// reports (macOS FSEvents resolves firmlinks: `/var/...` →
    /// `/private/var/...`). Without canonicalization, ignore-set lookups
    /// and `parent_dir == downloads_root` checks would compare a
    /// user-facing path against a canonical one and silently miss.
    pub fn start_at(downloads_root: PathBuf, sink: Arc<dyn EventSink>) -> Result<Self, WatcherError> {
        let (mut watcher, handler) = Self::unarmed(downloads_root, sink);
        let debouncer = arm_debouncer::<RecommendedWatcher>(&watcher.downloads_root, handler)?;

        log::info!(
            target: "downloads::watcher",
            "Started watching Downloads at {}",
            cmdr_fs::log_private::LogPrivate::dir_path(&watcher.downloads_root),
        );

        watcher.debouncer = Some(debouncer);
        Ok(watcher)
    }

    /// A watcher on `downloads_root` that arms nothing with the OS: a test
    /// hands it event batches through [`Self::deliver`], and they run through
    /// the same handler a real FSEvents batch does.
    ///
    /// Use this for everything that isn't "does the OS deliver?". Arming a real
    /// FSEvents stream is itself a slow `fseventsd` round trip under load, and
    /// a delivery can take seconds or vanish, so every real-watch test is a
    /// timeout waiting for a busy host. `watcher_test.rs` keeps exactly one
    /// real-delivery cell for the wiring.
    #[cfg(test)]
    pub fn scripted_at(downloads_root: PathBuf, sink: Arc<dyn EventSink>) -> Self {
        let (mut watcher, handler) = Self::unarmed(downloads_root, sink);
        watcher.scripted = Some(handler);
        watcher
    }

    /// Hand a scripted watcher one debounced batch, as the debouncer would.
    /// Synchronous: the sink has seen every emit by the time this returns.
    #[cfg(test)]
    pub fn deliver(&self, events: Vec<DebouncedEvent>) {
        let handler = self
            .scripted
            .as_ref()
            .expect("deliver() needs a watcher from scripted_at(); a real one takes its events from the OS");
        handler(Ok(events));
    }

    /// Everything but the OS watch: the root resolved, the ignore set and ring
    /// built, and the batch handler that routes into them.
    fn unarmed(downloads_root: PathBuf, sink: Arc<dyn EventSink>) -> (Self, BatchHandler) {
        // The ignore set resolves the root (it has to know both spellings to
        // match a registration against an event), so take its answer rather
        // than resolving a second time.
        let ignore_set = Arc::new(IgnoreSet::new(downloads_root));
        let downloads_root = ignore_set.canonical_root().to_path_buf();
        let latest_ring = Arc::new(LatestRing::new());

        let ignore_for_cb = Arc::clone(&ignore_set);
        let ring_for_cb = Arc::clone(&latest_ring);
        let root_for_cb = downloads_root.clone();
        let handler: BatchHandler = Arc::new(move |result: DebounceEventResult| match result {
            Ok(events) => {
                handle_events(&events, &ignore_for_cb, &ring_for_cb, &root_for_cb, sink.as_ref());
            }
            Err(errors) => {
                for err in errors {
                    log::warn!(target: "downloads::watcher", "Watch error: {err}");
                }
            }
        });

        let watcher = Self {
            debouncer: None,
            ignore_set,
            latest_ring,
            downloads_root,
            #[cfg(test)]
            scripted: None,
        };
        (watcher, handler)
    }

    /// Stop watching. Equivalent to dropping the handle; explicit version
    /// exists so call sites can be obvious about lifecycle.
    pub fn stop(self) {
        log::info!(
            target: "downloads::watcher",
            "Stopped watching Downloads at {}",
            cmdr_fs::log_private::LogPrivate::dir_path(&self.downloads_root),
        );
        // `self` drops here; debouncer drop releases the OS watch.
    }

    /// Register a Cmdr-own pending write so its FS event gets suppressed.
    /// Silently no-ops for paths outside the watched Downloads root.
    ///
    /// Matching the spelling `notify` reports is the ignore set's prefix swap
    /// (`IgnoreSet::key_for`). ❌ Don't resolve the path here: every write op
    /// registers its target on an async worker, a share's folder included,
    /// and a `realpath` on a network mount waits on the server, seconds on a
    /// busy NAS (ERR-AREUV's slow New Folder).
    pub fn note_pending_write(&self, path: PathBuf, ttl: Duration) {
        self.ignore_set.note_pending(path, ttl);
    }

    /// Test-only view of the ignore set: is `path` registered right now?
    #[cfg(test)]
    pub fn is_pending_write(&self, path: &Path) -> bool {
        self.ignore_set.is_pending(path)
    }

    /// What "go to latest download" reads, copied out so its disk I/O runs
    /// outside the runtime's lock (the main thread's focus refresh takes it).
    pub fn latest_lookup(&self) -> LatestLookup {
        LatestLookup {
            ring: Arc::clone(&self.latest_ring),
            downloads_root: self.downloads_root.clone(),
        }
    }
}

/// A detached view of a watcher's ring and root. See [`DownloadsWatcher::latest_lookup`].
/// Every method touches the disk: call them off the IPC thread.
pub struct LatestLookup {
    ring: Arc<LatestRing>,
    downloads_root: PathBuf,
}

impl LatestLookup {
    /// The download the user means: [`Self::latest_seen`], else [`Self::scanned`].
    pub fn find(&self) -> Option<PathBuf> {
        self.latest_seen().or_else(|| self.scanned())
    }

    /// The most recently observed download that is STILL an eligible file on
    /// disk, or `None` if no ring entry is. Stats up to the ring's 10 paths.
    pub fn latest_seen(&self) -> Option<PathBuf> {
        self.ring.latest_where(is_eligible)
    }

    /// The most recently modified eligible file in Downloads: the cold-start
    /// answer when no download has landed this session. A bounded walk.
    pub fn scanned(&self) -> Option<PathBuf> {
        scan_latest(&self.downloads_root)
    }
}

/// The debouncer's file-ID cache: none (#1538).
///
/// The default `FileIdMap` exists only to pair a rename's two halves by file
/// ID, and to fill it the debouncer walks the tree, following links, on
/// `watch()`, on every `Create` (a whole tree for a new folder), every
/// rename-to, and every rescan. A Downloads folder holding a Wine bundle's
/// `dosdevices/z: -> /` made that a walk of the whole disk. The pairing buys
/// us nothing: on macOS it missed on every observed run anyway, and
/// [`classify_event`] reads an unpaired half the same as a pair (§ "Reading a
/// rename on macOS" in `DETAILS.md`).
type DownloadsCache = NoCache;

/// Build the debouncer and arm a recursive watch on `root`, routing batches to
/// `handler`. With [`DownloadsCache`] this does no filesystem walk; it's still
/// an `fseventsd` round trip, so call it off the main thread. Generic over the
/// OS watcher so a test can arm it with `notify::NullWatcher` and time the
/// debouncer's own work without FSEvents.
pub(crate) fn arm_debouncer<W: Watcher>(
    root: &Path,
    handler: BatchHandler,
) -> Result<Debouncer<W, DownloadsCache>, WatcherError> {
    let mut debouncer = new_debouncer_opt::<_, W, DownloadsCache>(
        Config::default()
            .with_timeout(Duration::from_millis(DEBOUNCE_MS))
            .with_notify_config(
                notify::Config::default()
                    // inotify arms a recursive watch per directory, walking the tree to
                    // do it (and again under each new folder); this keeps that walk out
                    // of a linked `/`. FSEvents and `ReadDirectoryChangesW` don't walk.
                    .with_follow_symlinks(false)
                    // Reads and closes never name a download.
                    .with_event_kinds(EventKindMask::CORE),
            ),
        move |result: DebounceEventResult| handler(result),
        DownloadsCache::default(),
    )
    .map_err(WatcherError::Debouncer)?;
    debouncer
        .watch(root, RecursiveMode::Recursive)
        .map_err(WatcherError::Watch)?;
    Ok(debouncer)
}

/// Process a batch of debounced events. Pulled out so the callback closure
/// stays small.
fn handle_events(
    events: &[DebouncedEvent],
    ignore_set: &IgnoreSet,
    latest_ring: &LatestRing,
    downloads_root: &Path,
    sink: &dyn EventSink,
) {
    for raw in events {
        for summary in translate_debounced(raw) {
            match classify_event(&summary, ignore_set, &is_eligible) {
                Classification::Emit(path) => {
                    let observed = Instant::now();
                    latest_ring.push(path.clone(), observed);
                    let payload = build_payload(&path, downloads_root);
                    log::debug!(
                        target: "downloads::watcher",
                        "Emitting download-detected for {} (in_subdir={})",
                        cmdr_fs::log_private::LogPrivate::file_path(&payload.path),
                        payload.in_subdir,
                    );
                    sink.emit(payload);
                }
                Classification::Suppressed => {
                    log::debug!(
                        target: "downloads::watcher",
                        "Suppressed event for {:?} (Cmdr-own write or move)",
                        summary,
                    );
                }
                Classification::Dropped => {}
            }
        }
    }
}

fn build_payload(path: &Path, downloads_root: &Path) -> DownloadDetectedEvent {
    let parent_dir = path
        .parent()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let in_subdir = path.parent().is_some_and(|p| p != downloads_root);
    let size_bytes = std::fs::metadata(path).ok().map(|m| m.len());
    let observed_at_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);

    DownloadDetectedEvent {
        path: path.to_string_lossy().to_string(),
        parent_dir,
        file_name,
        observed_at_ms,
        in_subdir,
        size_bytes,
    }
}

/// Walk `root` recursively (capped at [`SCAN_MAX_DEPTH`]) and return the path
/// with the greatest mtime among eligible files. `None` if no eligible file is
/// found or `root` is missing.
pub(crate) fn scan_latest(root: &Path) -> Option<PathBuf> {
    let mut best: Option<(PathBuf, SystemTime)> = None;
    for entry in cmdr_fs::dir_read::walk(root)
        .max_depth(SCAN_MAX_DEPTH)
        .filter_map(Result::ok)
    {
        let path = entry.path();
        if !is_eligible(path) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let Ok(mtime) = meta.modified() else {
            continue;
        };
        match &best {
            None => best = Some((path.to_path_buf(), mtime)),
            Some((_, best_mt)) if mtime > *best_mt => best = Some((path.to_path_buf(), mtime)),
            _ => {}
        }
    }
    best.map(|(p, _)| p)
}

/// Pure helper: decide whether the watcher should be running given the FDA
/// gate's state. Extracted for unit testing without a Tauri runtime.
///
/// Returns `true` when the gate is open (`pending == false`); `false`
/// otherwise. Callers compare this against whether the watcher is currently
/// alive and start/stop accordingly.
pub fn desired_running(fda_pending: bool) -> bool {
    !fda_pending
}
