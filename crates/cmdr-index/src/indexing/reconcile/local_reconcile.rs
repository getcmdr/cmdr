//! The LOCAL full-tree reconcile rescan for the local volume.
//!
//! A LOCAL rescan of an already-populated index reconciles in place instead of
//! truncating and rebuilding: it BFS-walks the tree from the volume root
//! ([`reconciler::read_fs_children`], the same batched read the fresh scan uses),
//! diffs each directory against the DB
//! ([`reconciler::diff_dir_against_db`], shared with the live `reconcile_subtree`
//! and the network `reconcile_volume_via_trait`), and writes only the changes — so
//! the last-good directory sizes stay visible (marked stale) throughout, and a
//! rescan never mints the large freelist a mass-DELETE + bulk-reinsert does. A
//! FIRST/empty scan keeps today's truncate + parallel-walk path (the onboarding
//! moment stays fast); the `manager::start_scan` predicate picks between them.
//!
//! ## Why a separate serial walk
//!
//! The guarded parallel walker (`scanner::walker`) builds the fresh scan. The
//! reconcile is a separate serial BFS used only on the rare rescan (journal gap /
//! overflow / stale-on-launch / forced); it reuses proven per-dir diff code and a
//! single read connection, so there are no id races. Safety outranks speed on the
//! rare walk, so it stays serial — but it does share the fresh scan's *read*: on
//! macOS each directory comes back from one batched `getattrlistbulk` with every
//! child's attributes attached, instead of a `readdir` plus an `lstat` per entry.
//! Each read is capped by a [`GuardedReader`] (15 s) so a hung File Provider mount
//! can't freeze it; see `indexing/DETAILS.md` § "The guarded local walker".
//!
//! ## Two limits, two different questions
//!
//! The reader's timeout bounds ONE read. [`cost_budget`] bounds the SHARE of a
//! subtree's reads that may be slow for the work they did, which is the limit that
//! matters in practice: the measured 21-minute walk hit one timeout while spending
//! minutes inside directories that answered successfully, just slowly. It
//! deliberately bounds no TOTAL, because a big healthy tree runs up any total
//! eventually. Over its share, the walk stops DESCENDING into that subtree
//! — it never treats it as listed-and-empty, and never touches its epoch. See
//! `indexing/DETAILS.md` § "The reconcile cost budget".
//!
//! ## Integration shape
//!
//! [`start_local_reconcile`] returns the SAME `(ScanHandle, JoinHandle<Result<
//! ScanSummary, ScanError>>)` shape as [`scan_volume`](crate::indexing::scanner::scan_volume) and runs the
//! synchronous walk on a `std::thread` (NOT a tokio task). `manager::start_scan`
//! swaps it in for the `scanner::scan_volume` call on the reconcile branch, so the
//! existing completion handler — FSEvents drain → replay → `run_live_event_loop` —
//! is reused LITERALLY UNCHANGED. The shared finish (marks → one
//! `ComputeAllAggregates`) runs IN-THREAD, exactly as `scan_volume` does its
//! marks + aggregate before the thread joins.

use crate::indexing::paths::app_text::{native_child, native_text};
use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

mod cost_budget;
mod latency_probe;

use cost_budget::{Anchorage, BudgetVerdict, CostBudget, ReadCost};
use latency_probe::LatencyProbe;

use cmdr_fs::log_private::LogPrivate;

use crate::indexing::DEBUG_STATS;
use crate::indexing::IndexPathSpace;
use crate::indexing::deletes;
use crate::indexing::hold::{HoldKind, VolumeWork};
use crate::indexing::reconcile::reconciler::{self, FsChild, Listing, LiveChild, MissingRows};
use crate::indexing::scanner::{LOCAL_LIST_TIMEOUT, ScanError, ScanHandle, ScanProgress, ScanSummary};
use crate::indexing::store::IndexStore;
use crate::indexing::writer::{IndexWriter, WriteMessage};

/// One directory's normalized filesystem children, or `None` when the directory
/// can't be listed. The [`Listing`] also says whether the read saw everything, which
/// is what decides if this pass may delete the rows it didn't mention.
type FsChildrenResult = Option<Listing>;

/// The read closure a [`GuardedReader`] runs on its worker thread.
type ReadFn = Arc<dyn Fn(&Path) -> FsChildrenResult + Send + Sync>;

/// 8 MB worker stack, matching the parallel scanner: a File Provider `readdir` /
/// `lstat` can descend deep XPC override chains that overflow a smaller stack.
const READER_STACK_SIZE: usize = 8 * 1024 * 1024;

/// The QoS class the walk and its reader threads run at: `Utility`, unless a dev build
/// sets `CMDR_RECONCILE_QOS=user-initiated`.
///
/// A measurement switch for `docs/notes/reconcile-load-test-2026-12-21.md`: it A/Bs the
/// class on the same subtrees under the same load, to tell the kernel's throttling and
/// scheduling of `Utility` work apart from a slow filesystem. Read once per process. Release
/// builds ignore it, so a shipped walk always yields to the UI.
fn reconcile_qos() -> cmdr_fs::thread_qos::QosClass {
    use cmdr_fs::thread_qos::QosClass;
    static CLASS: std::sync::LazyLock<QosClass> = std::sync::LazyLock::new(|| {
        if !cfg!(debug_assertions) {
            return QosClass::Utility;
        }
        let class = match std::env::var("CMDR_RECONCILE_QOS").as_deref().map(str::trim) {
            Ok("user-initiated") => QosClass::UserInitiated,
            _ => QosClass::Utility,
        };
        log::info!("local reconcile: walk and reader threads run at {class:?} QoS");
        class
    });
    *CLASS
}

/// What one guarded directory read came back with.
struct DirRead {
    /// `None` if the directory can't be listed or the read hit the timeout.
    listing: FsChildrenResult,
    /// Wall-clock time the walk spent on it.
    cost: Duration,
    /// Whether it was abandoned at the timeout. That says "not now", where any other
    /// `None` says "can't be listed", so only this one is worth a retry.
    timed_out: bool,
}

/// A serial directory reader with a per-read wall-clock cap.
///
/// The reconcile walk is serial, but a single `read_dir` on a disconnected File
/// Provider mount (a hung cloud / phone provider) blocks forever, which would
/// freeze the whole rescan. This runs each read on a persistent helper thread and
/// waits at most `timeout`: a read that overruns is *abandoned* (the helper is
/// left parked in the syscall and a fresh one is spawned for the next read) and
/// reported as `None`, so the walk treats a hung dir exactly like any other
/// unlistable one — skip it, keep its prior `listed_epoch` (honest), heal later —
/// and moves on. Only a genuinely hung read ever spawns a replacement, so the cost
/// is bounded and self-clearing. Reusing one persistent worker (not a thread per
/// read) keeps a healthy full rescan free of per-directory thread churn.
///
/// Every reader thread carries its own share of the volume's hold, so an abandoned
/// one keeps the drive held until its read returns, long after the walk has moved on
/// or ended: a stop that answered "released" over it would unmount under a read in
/// flight.
struct GuardedReader {
    read_fn: ReadFn,
    timeout: Duration,
    req_tx: Sender<PathBuf>,
    res_rx: Receiver<FsChildrenResult>,
    /// Per-directory latency observability, `None` unless
    /// `CMDR_RECONCILE_LATENCY_SPIKE` is set. See [`latency_probe`].
    latency: Option<LatencyProbe>,
    /// The readers' work (`ReconcileRead`), which each reader thread takes a share
    /// of when it's spawned.
    work: VolumeWork,
}

impl GuardedReader {
    /// Guard the production filesystem read (`reconciler::read_fs_children`) for the
    /// given volume path space (so a mount-rooted drive uses the right exclusion
    /// scope and skips firmlink normalization).
    fn for_fs(timeout: Duration, space: IndexPathSpace, work: VolumeWork) -> Self {
        Self::with_read_fn(
            timeout,
            Arc::new(move |p: &Path| reconciler::read_fs_children(p, &space)),
            work,
        )
    }

    fn with_read_fn(timeout: Duration, read_fn: ReadFn, work: VolumeWork) -> Self {
        let (req_tx, res_rx) = Self::spawn_worker(&read_fn, &work);
        Self {
            read_fn,
            timeout,
            req_tx,
            res_rx,
            latency: LatencyProbe::from_env(Instant::now()),
            work,
        }
    }

    fn spawn_worker(read_fn: &ReadFn, work: &VolumeWork) -> (Sender<PathBuf>, Receiver<FsChildrenResult>) {
        let (req_tx, req_rx) = channel::<PathBuf>();
        let (res_tx, res_rx) = channel::<FsChildrenResult>();
        let read_fn = Arc::clone(read_fn);
        let share = work.clone();
        std::thread::Builder::new()
            .name("reconcile-read".into())
            .stack_size(READER_STACK_SIZE)
            .spawn(move || {
                // Held until this thread exits, which is after its last read returns.
                let _share = share;
                // Yield CPU to the UI: this thread reads directories in the background.
                cmdr_fs::thread_qos::set_current_thread_qos(reconcile_qos());
                while let Ok(path) = req_rx.recv() {
                    let result = read_fn(&path);
                    // If the caller abandoned us (timed out and dropped the receiver),
                    // stop rather than spin.
                    if res_tx.send(result).is_err() {
                        break;
                    }
                }
            })
            .expect("failed to spawn reconcile reader thread");
        (req_tx, res_rx)
    }

    fn respawn(&mut self) {
        let (req_tx, res_rx) = Self::spawn_worker(&self.read_fn, &self.work);
        self.req_tx = req_tx;
        self.res_rx = res_rx;
    }

    /// List a directory, returning `None` if it can't be listed OR the read exceeds
    /// the timeout, plus what the read cost in wall-clock time.
    ///
    /// Every read is timed, including the timed-out ones: an abandoned read still
    /// costs the serial walk its full `timeout`, so leaving it out would flatter
    /// the latency probe's numbers AND hide a stuck subtree from the cost budget,
    /// which is the case the budget exists for. One clock serves both.
    fn read(&mut self, path: &Path) -> DirRead {
        let started = Instant::now();
        let (listing, timed_out) = self.read_uninstrumented(path);
        let now = Instant::now();
        let cost = now.duration_since(started);
        if let Some(probe) = self.latency.as_mut() {
            let entries = listing.as_ref().map_or(0, |listing| listing.children.len());
            probe.record(path, cost, entries, timed_out, now);
        }
        DirRead {
            listing,
            cost,
            timed_out,
        }
    }

    /// The read itself. Returns the listing and whether it hit the timeout.
    fn read_uninstrumented(&mut self, path: &Path) -> (FsChildrenResult, bool) {
        if self.req_tx.send(path.to_path_buf()).is_err() {
            // Worker gone (a previous read is still parked, or it panicked): get a
            // fresh one and retry once.
            self.respawn();
            if self.req_tx.send(path.to_path_buf()).is_err() {
                return (None, false);
            }
        }
        match self.res_rx.recv_timeout(self.timeout) {
            Ok(result) => (result, false),
            Err(RecvTimeoutError::Timeout) => {
                log::warn!(
                    "local reconcile: read timed out after {:?}, abandoning {} (kept stale, heals later)",
                    self.timeout,
                    LogPrivate::dir_path(&path)
                );
                self.respawn();
                (None, true)
            }
            Err(RecvTimeoutError::Disconnected) => {
                // The worker exited without answering (e.g. `read_fn` panicked). Get a
                // fresh one; report this read as unlistable.
                self.respawn();
                (None, false)
            }
        }
    }
}

impl Drop for GuardedReader {
    fn drop(&mut self) {
        if let Some(probe) = self.latency.as_mut() {
            probe.finish(Instant::now());
        }
    }
}

/// The walk's two injectable pieces: how a directory gets read, and how much
/// pathologically slow reading one subtree may pay for before the walk stops
/// descending into it. Production builds both from constants; the walk tests
/// substitute a scripted reader and a millisecond-scale budget.
struct WalkTools {
    reader: GuardedReader,
    budget: CostBudget,
}

/// Start a LOCAL full-tree reconcile on a background `std::thread`.
///
/// Mirrors [`scan_volume`](crate::indexing::scanner::scan_volume)'s return shape so `manager::start_scan`'s
/// completion handler is reused unchanged: a [`ScanHandle`] for progress +
/// cancellation, and a `JoinHandle` the handler joins for the [`ScanSummary`].
///
/// The thread carries `work`, and each of its reader threads a `ReconcileRead`
/// share under it, so the volume stays held until the walk and every read it
/// started are done.
pub(crate) fn start_local_reconcile(
    root: PathBuf,
    space: IndexPathSpace,
    writer: &IndexWriter,
    work: VolumeWork,
) -> Result<(ScanHandle, std::thread::JoinHandle<Result<ScanSummary, ScanError>>), ScanError> {
    // Each directory read is capped at `LOCAL_LIST_TIMEOUT` (a hung File Provider
    // mount is abandoned rather than freezing the rescan), and each subtree's total
    // read time is capped by the cost budget.
    start_local_reconcile_with(root, space, writer, work, |work, space| WalkTools {
        reader: GuardedReader::for_fs(LOCAL_LIST_TIMEOUT, space.clone(), work.child(HoldKind::ReconcileRead)),
        budget: CostBudget::production(),
    })
}

/// [`start_local_reconcile`] with the walk's tools built by `tools`, on the thread,
/// from the thread's own work: production builds the shipped reader and budget, and
/// a test scripts the reader.
fn start_local_reconcile_with(
    root: PathBuf,
    space: IndexPathSpace,
    writer: &IndexWriter,
    work: VolumeWork,
    tools: impl FnOnce(&VolumeWork, &IndexPathSpace) -> WalkTools + Send + 'static,
) -> Result<(ScanHandle, std::thread::JoinHandle<Result<ScanSummary, ScanError>>), ScanError> {
    let progress = Arc::new(ScanProgress::new());
    let handle = ScanHandle::new(Arc::clone(&progress), work.cancel.clone());

    let writer = writer.clone();
    let thread_handle = std::thread::Builder::new()
        .name("index-local-reconcile".into())
        .spawn(move || {
            // Yield CPU to the UI: reconcile walks the tree in the background.
            cmdr_fs::thread_qos::set_current_thread_qos(reconcile_qos());
            // Catch a panic INSIDE the walk and convert it to a typed
            // `ScanError::Panicked` so the `JoinHandle` resolves to
            // `Ok(Err(_))` (clean logged message + `ScanFailed` ⇒ Stale) rather
            // than a raw thread panic that surfaces as the handler's opaque
            // `Err(_)` "thread panicked" arm.
            let tools = tools(&work, &space);
            run_catching_panics(|| run_local_reconcile(&root, &space, &writer, &progress, &work, tools))
        })
        .map_err(ScanError::Io)?;

    Ok((handle, thread_handle))
}

/// Run a reconcile closure, converting any panic inside it into a typed
/// [`ScanError::Panicked`] (carrying the panic message) instead of unwinding the
/// scanner thread. See `start_local_reconcile` for why.
fn run_catching_panics(f: impl FnOnce() -> Result<ScanSummary, ScanError>) -> Result<ScanSummary, ScanError> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(inner) => inner,
        Err(payload) => Err(ScanError::Panicked(panic_message(payload.as_ref()))),
    }
}

/// Best-effort human-readable text from a panic payload. `panic!` / `assert!`
/// produce either a `&'static str` or a formatted `String`; handle both, with a
/// fallback for anything else.
fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "unknown panic payload".to_string()
    }
}

/// Normalize one directory's filesystem children into source-agnostic
/// [`LiveChild`]s, accumulating the live counters the progress bar reads (so a
/// multi-minute reconcile doesn't show a frozen bar) and the summary totals.
///
/// `seen_inodes` is the SINGLE set threaded across the whole BFS (NOT per-dir),
/// mirroring the fresh scan's one global `seen_inodes` in `run_scan`: it dedups hardlinks
/// so each inode's physical bytes land in `total_physical_bytes` / `bytes_scanned`
/// exactly ONCE, keeping the reconcile's `ScanSummary` byte totals identical to a
/// fresh scan of the same tree. Files with `nlink == 1` skip the set entirely.
///
/// ❌ Don't also zero the `LiveChild` snapshot's sizes here (the way `run_scan`
/// zeroes its `EntryRow`). The PERSISTED entries are deduped one layer down, by the
/// writer's `UpsertEntryV2` (`has_sized_entry_for_inode`); zeroing here would race
/// that dedup. The reconcile's first-seen-keeps choice is independent of which
/// occurrence the DB currently sizes, so on a mismatch the diff would send
/// `Upsert(old-null, S)` + `Upsert(old-sized, None)` and the writer could null BOTH,
/// UNDER-counting the inode. So the snapshot stays raw and only the totals dedup.
fn build_live_children(
    fs_children: Vec<FsChild>,
    space: &IndexPathSpace,
    seen_inodes: &mut HashSet<u64>,
    total_entries: &mut u64,
    total_dirs: &mut u64,
    total_physical_bytes: &mut u64,
    progress: &ScanProgress,
) -> Vec<LiveChild> {
    let mut live = Vec::with_capacity(fs_children.len());
    for child in fs_children {
        let FsChild {
            name,
            is_dir,
            is_symlink,
            mut snap,
        } = child;
        // Null the inode on FAT/exFAT (unstable derived inode): the stored value
        // must never let the live rename pre-pass false-match a reused inode. The
        // byte-total dedup below is inert on those formats (`nlink` is always 1).
        snap.inode = space.trust_inode(snap.inode);
        // Hardlink dedup for the byte totals, matching `run_scan`: count each inode's
        // physical bytes once. `insert` returns false on a repeat inode → contributes 0.
        let counts_physical = if !is_dir && !is_symlink && matches!(snap.nlink, Some(n) if n > 1) {
            seen_inodes.insert(snap.inode.unwrap_or(0))
        } else {
            true
        };
        let entry_physical = if counts_physical {
            snap.physical_size.unwrap_or(0)
        } else {
            0
        };
        *total_physical_bytes += entry_physical;
        *total_entries += 1;
        progress.entries_scanned.fetch_add(1, Ordering::Relaxed);
        progress.bytes_scanned.fetch_add(entry_physical, Ordering::Relaxed);
        if is_dir {
            *total_dirs += 1;
            progress.dirs_found.fetch_add(1, Ordering::Relaxed);
        }
        live.push(LiveChild {
            name,
            is_directory: is_dir,
            is_symlink,
            snap,
            // The tag pass goes over every row again once this walk is done.
            tags: None,
        });
    }
    live
}

/// The level drained and it had new directories: flush, so the read connection sees
/// their freshly assigned ids, then queue them for recursion. ❌ Don't wrap the walk in
/// one `BEGIN` read txn: autocommit per-dir reads keep the snapshot fresh so these
/// post-flush resolves see the new rows (and avoid freelist pinning).
fn queue_new_dirs(
    new_dirs: &mut Vec<(PathBuf, i64, String, Anchorage)>,
    queue: &mut VecDeque<(PathBuf, i64, Anchorage)>,
    conn: &rusqlite::Connection,
    writer: &IndexWriter,
) {
    if let Err(e) = writer.flush_blocking() {
        log::warn!("local reconcile: flush before resolving new dirs failed: {e}");
    }
    for (parent_path, parent_id, child_name, child_anchorage) in new_dirs.drain(..) {
        let child_path = native_child(&parent_path, &child_name);
        // Resolve by `(parent_id, name)`: single-component lookup under the id we
        // already hold, robust to any root.
        match IndexStore::resolve_component(conn, parent_id, &child_name) {
            Ok(Some(id)) => queue.push_back((child_path, id, child_anchorage)),
            Ok(None) => log::debug!(
                "local reconcile: couldn't resolve new dir after flush: {}",
                LogPrivate::dir_path(&child_path)
            ),
            Err(e) => log::warn!(
                "local reconcile: resolve_component failed for {}: {e}",
                LogPrivate::dir_path(&child_path)
            ),
        }
    }
}

fn summary(entries: u64, dirs: u64, physical_bytes: u64, start: Instant) -> ScanSummary {
    ScanSummary {
        total_entries: entries,
        total_dirs: dirs,
        total_physical_bytes: physical_bytes,
        duration_ms: start.elapsed().as_millis() as u64,
    }
}

/// The synchronous LOCAL reconcile walk. Runs on the scanner thread.
///
/// Serial BFS from the volume root over `std::fs::read_dir`, diffing each dir
/// against the DB ([`reconciler::diff_dir_against_db`]) and writing only changes,
/// then the shared finish (marks before the single `ComputeAllAggregates`). Honors
/// the cancel flag, the empty-root guard, the read-only connection, the
/// `(parent_id, name)` new-dir resolution + shared id counter, and the
/// recurse-into-every-matched-child-dir rule. Keeps the read connection in
/// autocommit (no long-lived `BEGIN` read txn) so post-flush new-dir resolves see
/// fresh rows.
fn run_local_reconcile(
    root: &Path,
    space: &IndexPathSpace,
    writer: &IndexWriter,
    progress: &ScanProgress,
    work: &VolumeWork,
    tools: WalkTools,
) -> Result<ScanSummary, ScanError> {
    let WalkTools {
        mut reader,
        budget: cost_budget,
    } = tools;
    let start = Instant::now();
    let db_path = writer.db_path();

    // A READ connection. A write-mode connection's pragmas can `SQLITE_BUSY`
    // and silently kill live indexing.
    let conn = IndexStore::open_read_connection(&db_path).map_err(|e| ScanError::WriterSend(e.to_string()))?;
    // `start_scan` already bumped + flushed `current_epoch` before spawning this
    // walk, so read the bumped value back and stamp every re-listed dir with it.
    let epoch = IndexStore::read_current_epoch(&conn).map_err(|e| ScanError::WriterSend(e.to_string()))?;

    // The volume root maps to its DB id (`ROOT_ID`). For the boot disk
    // `resolve_path("/")` is `ROOT_ID`; for a mount-rooted drive the mount root
    // (`/Volumes/X`) strips to `/` and resolves to `ROOT_ID` the same way — the
    // strip is applied at `resolve_abs`, while `root_str` stays absolute for the FS
    // walk below. Resolving it (rather than hardcoding `ROOT_ID`) also lets the
    // walker be exercised from any root in tests.
    let root_str = space.absolute(&native_text(root));
    let root_id = match space
        .resolve_abs(&conn, &root_str)
        .map_err(|e| ScanError::WriterSend(e.to_string()))?
    {
        Some(id) => id,
        None => {
            return Err(ScanError::Io(std::io::Error::other(
                "local reconcile: root is not in the index",
            )));
        }
    };

    let mut listed_ids: Vec<i64> = Vec::new();
    // ONE set for the whole walk (NOT per-dir), exactly like the fresh scan's single
    // `seen_inodes` in `run_scan`: dedups hardlinks across the entire tree so an
    // inode's bytes hit the summary totals once. See `build_live_children`.
    let mut seen_inodes: HashSet<u64> = HashSet::new();
    let mut total_entries = 0u64;
    let mut total_dirs = 0u64;
    let mut total_physical_bytes = 0u64;
    let (mut added, mut removed, mut updated) = (0u64, 0u64, 0u64);

    // BFS by (absolute dir path, its DB id, which subtree pays for reading it).
    // New dirs discovered this pass are resolved to ids after a writer flush
    // before we recurse into them.
    let mut queue: VecDeque<(PathBuf, i64, Anchorage)> = VecDeque::new();
    queue.push_back((root.to_path_buf(), root_id, cost_budget.root_anchorage(root)));
    // (parent dir path, parent DB id, child name, the child's anchorage): resolved
    // by `(parent_id, name)` after a level's flush, never by absolute path.
    let mut new_dirs: Vec<(PathBuf, i64, String, Anchorage)> = Vec::new();
    // Directories the first pass put off: those in a subtree that ran out of budget,
    // and those whose read timed out. Each gets ONE more go once everything else is
    // walked, because both verdicts can come from a busy machine rather than from the
    // directory (issue #1894). `retrying` says that go is underway, so a second verdict
    // is final and a dead mount can't hold the walk.
    let mut postponed: Vec<(PathBuf, i64, Anchorage)> = Vec::new();
    let mut retrying = false;
    // Subtrees refused for good, and directories left undescended because of it.
    // Mirrored onto `DEBUG_STATS` for the debug surface.
    let (mut budget_subtrees, mut budget_skipped) = (0u64, 0u64);

    // Suppress per-entry ancestor propagation for the bulk walk; the guard restores
    // it on EVERY exit (clean finish, cancel, empty-root, error). The shared finish
    // recomputes all dir_stats via one `ComputeAllAggregates`, so the per-entry walk
    // would be redundant O(entries × depth) work that wedges the writer on a large
    // delta. See `reconciler::BulkReconcileGuard`.
    let _bulk_guard = reconciler::BulkReconcileGuard::begin(writer);

    loop {
        // ❌ Refill only here, never at the end of the loop body: a level can end on a
        // directory the body `continue`s past (unlistable, over budget), and the walk
        // would finish without descending into the new directories it found.
        let Some((dir_path, dir_id, anchorage)) = queue.pop_front() else {
            if !new_dirs.is_empty() {
                queue_new_dirs(&mut new_dirs, &mut queue, &conn, writer);
                continue;
            }
            if postponed.is_empty() {
                break;
            }
            log::info!(
                "local reconcile: retrying {} put off for slow reads",
                cmdr_fs::pluralize::pluralize(postponed.len() as u64, "dir"),
            );
            retrying = true;
            // Renew every budget BEFORE the first retry read: siblings share one.
            for (_, _, anchorage) in &postponed {
                cost_budget.renew(anchorage);
            }
            queue.extend(postponed.drain(..));
            continue;
        };
        if work.cancel.is_cancelled() {
            // Cancel: leave the prior index intact (no truncate ran) and send NO
            // marks/aggregate. Entries already diffed this pass got no ancestor
            // `dir_stats` propagation (the walk runs under `BulkReconcileGuard`,
            // `SetDeltaPropagation(false)`) and there's no final aggregate here —
            // so the guard's exit pays that debt with one `ComputeAllAggregates`,
            // and the unpaid marker it wrote covers a death before that.
            return Err(ScanError::Cancelled(summary(
                total_entries,
                total_dirs,
                total_physical_bytes,
                start,
            )));
        }

        // Cost backstop: this directory's subtree has already lost more time to
        // pathologically slow reads than its budget allows, so don't descend: put it
        // off to the end of the walk, or on the retry, leave it for good.
        //
        // ❌ Skipping is "we never listed it", NEVER "we listed it and it was
        // empty". Don't be tempted to run the diff with an empty listing here:
        // `diff_dir_against_db` reaps DB children the live listing lacks, so that
        // would DELETE the whole subtree and strip its bytes out of every
        // ancestor's `dir_stats` for good. And don't stamp `listed_epoch` (least
        // of all `0`, which `absorbing_min_epoch` propagates up to `~` and `/`,
        // marking the home folder incomplete). Leaving both alone keeps the
        // subtree honestly stale: last-known sizes stay visible, the live watcher
        // keeps maintaining it, and a later pass heals it. Same word as the
        // verification guard's "decline", same reason, opposite of a delete.
        if matches!(cost_budget.verdict(&anchorage), BudgetVerdict::Skip) {
            if retrying {
                budget_skipped += 1;
                DEBUG_STATS.record_reconcile_budget_skip();
            } else {
                postponed.push((dir_path, dir_id, anchorage));
            }
            continue;
        }

        // The rows BEFORE the listing, ❌ never after: see `reconcile_subtree`.
        let db_children =
            IndexStore::list_children_on(dir_id, &conn).map_err(|e| ScanError::WriterSend(e.to_string()))?;
        // Say where the walk is BEFORE the read: a read that hangs is the one the
        // scan pulse's log line should name.
        progress.walk.entering(&dir_path);
        let DirRead {
            listing,
            cost: read_duration,
            timed_out,
        } = reader.read(&dir_path);
        // The entry count is half the cost signal: it's what tells a slow
        // filesystem apart from a big directory. An unlistable read returned
        // nothing, and is measured against the fixed allowance alone.
        let read_cost = ReadCost {
            duration: read_duration,
            entries: listing.as_ref().map_or(0, |listing| listing.children.len()),
        };
        if let Some(tripped) = cost_budget.charge(&anchorage, read_cost) {
            let slow_percent = 100.0 * f64::from(tripped.slow_reads) / f64::from(tripped.total_reads.max(1));
            if retrying {
                budget_subtrees += 1;
                DEBUG_STATS.record_reconcile_budget_trip();
                log::warn!(
                    "local reconcile: subtree {} was pathologically slow on its retry too ({} of {} reads, {slow_percent:.1}%, costing {:.1}s), so not descending further into it, its index rows stay as they are",
                    LogPrivate::dir_path(&tripped.path),
                    tripped.slow_reads,
                    tripped.total_reads,
                    tripped.slow_spent.as_secs_f64(),
                );
            } else {
                log::info!(
                    "local reconcile: subtree {} is reading slowly ({} of {} reads, {slow_percent:.1}%, costing {:.1}s), so putting the rest of it off to the end of the walk",
                    LogPrivate::dir_path(&tripped.path),
                    tripped.slow_reads,
                    tripped.total_reads,
                    tripped.slow_spent.as_secs_f64(),
                );
            }
        }
        let listing = match listing {
            Some(listing) => listing,
            None => {
                if dir_path == *root {
                    // The ROOT itself is unlistable (its read errored or timed out):
                    // for a mount-rooted drive this means the mount VANISHED
                    // mid-reconcile (a yanked USB stick / SD card). Surface the typed
                    // `RootUnlistable` so the completion handler writes no
                    // `scan_completed_at` AND emits `index-scan-aborted` (clearing the
                    // stuck "scanning" row); the prior index is untouched and heals on
                    // a later pass. Distinct from `EmptyRoot` (a readable-but-empty
                    // root), which does NOT abort.
                    return Err(ScanError::RootUnlistable);
                }
                // A sub-directory we can't list: skip it, after one retry if the read
                // timed out. It keeps its old `listed_epoch` (honest "stale/unknown")
                // and heals on a later pass.
                if timed_out && !retrying {
                    postponed.push((dir_path, dir_id, anchorage));
                }
                continue;
            }
        };

        // Empty-root guard: if the VOLUME ROOT lists empty, bail BEFORE diffing
        // it — otherwise the diff sees an empty live listing and DELETES every
        // existing child, blanking the index. A reconcile only runs over an
        // already-populated index, so an empty root is a transient half-dead `/`,
        // not a real "everything deleted". A non-root dir that lists empty is a
        // genuine empty subdir and reconciles normally (its stale children are swept).
        if dir_path == *root && listing.children.is_empty() {
            log::warn!(
                "local reconcile: root listed empty for {} — treating as a failed rescan, keeping prior index",
                LogPrivate::dir_path(&dir_path)
            );
            return Err(ScanError::EmptyRoot);
        }

        // This dir's listing succeeded (incl. empty) — stamp it after the walk.
        listed_ids.push(dir_id);
        if dir_path == *root {
            // The volume ROOT listed, which is half of what clears the delete
            // generation; the presence read below is the other half.
            deletes::root_listed(work.volume_id());
        }

        // ⚠️ **Presence AFTER the read, ❌ never before.** An unmounted `/Volumes/X`
        // whose mount-point folder survives lists as EMPTY and complete; the
        // empty-ROOT guard above catches that for the root, and this catches it for
        // every directory below. One read per directory, ❌ never per entry.
        let drive_listed = work.drive_is_listed();
        if drive_listed {
            // Also the presence half of the delete generation's reset.
            deletes::drive_seen(work.volume_id());
        } else {
            // And the batches this walk already sent are the ones nothing can take
            // back, so the index says so on disk.
            deletes::note_the_drive_left(work.volume_id(), writer);
        }
        let missing = if listing.complete && drive_listed {
            MissingRows::Delete
        } else {
            MissingRows::Keep
        };

        let live_children = build_live_children(
            listing.children,
            space,
            &mut seen_inodes,
            &mut total_entries,
            &mut total_dirs,
            &mut total_physical_bytes,
            progress,
        );

        let diff = reconciler::diff_dir_against_db(dir_id, &live_children, &db_children, missing, writer);
        if diff.removed > 0 {
            deletes::batch_sent(work.volume_id());
        }
        added += diff.added;
        removed += diff.removed;
        updated += diff.updated;
        progress.changes.record(diff.added, diff.removed, diff.updated);
        // Recurse into EVERY matched child dir (changed or not).
        for (child_id, child_name) in diff.matched_child_dirs {
            let child_path = native_child(&dir_path, &child_name);
            let child_anchorage = cost_budget.child(&anchorage, &child_path);
            queue.push_back((child_path, child_id, child_anchorage));
        }
        for child_name in diff.new_child_dir_names {
            let child_anchorage = cost_budget.child(&anchorage, &native_child(&dir_path, &child_name));
            new_dirs.push((dir_path.clone(), dir_id, child_name, child_anchorage));
        }
    }

    // ⚠️ **The completion gate.** A walk whose drive left keeps the coverage it
    // genuinely earned — every directory in `listed_ids` really was listed, and a
    // mark is a fact about a read that happened — and claims nothing beyond it: an
    // aggregate is a claim about what this pass covered, and the checkpoint is work
    // on behalf of one. The typed vanish is what the completion handler needs to
    // hear to leave the index unstamped.
    if !work.drive_is_listed() {
        reconciler::send_marks(&listed_ids, epoch, writer).map_err(|e| ScanError::WriterSend(e.to_string()))?;
        deletes::note_the_drive_left(work.volume_id(), writer);
        log::warn!(
            "local reconcile: {} stopped being listed, so its pass claims no completion",
            LogPrivate::dir_path(&root)
        );
        return Err(ScanError::RootUnlistable);
    }
    deletes::drive_seen(work.volume_id());

    // Clean finish: stamp every re-listed dir (marks before the single aggregate), then ONE `ComputeAllAggregates`
    // (never per-dir propagation), then trim the post-rescan WAL spike.
    reconciler::finish_reconcile(&listed_ids, epoch, writer).map_err(|e| ScanError::WriterSend(e.to_string()))?;
    writer
        .send(WriteMessage::WalCheckpoint)
        .map_err(|e| ScanError::WriterSend(e.to_string()))?;

    let budget_note = if budget_subtrees > 0 {
        format!(
            ", {} over budget ({} left undescended)",
            cmdr_fs::pluralize::pluralize(budget_subtrees, "subtree"),
            cmdr_fs::pluralize::pluralize(budget_skipped, "dir"),
        )
    } else {
        String::new()
    };
    log::info!(
        "local reconcile: complete for {}: +{added} -{removed} ~{updated} ({} re-listed) in {}ms{budget_note}",
        LogPrivate::dir_path(&root),
        cmdr_fs::pluralize::pluralize(total_dirs, "dir"),
        start.elapsed().as_millis()
    );

    Ok(summary(total_entries, total_dirs, total_physical_bytes, start))
}

#[cfg(test)]
mod tests;
