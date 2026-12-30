//! The vocabulary every merge walker and write site shares: the operation's one
//! file-copy window ([`FileWindow`]), the context a merge walk resolves deep
//! clashes through ([`MergeCtx`], [`MergeProbe`]), and the per-source rollback
//! ledger ([`CreatedPaths`]).
//!
//! Kept out of `strategy.rs` and `stream_pipe.rs`, whose job is one source's
//! bytes: these types are what `merge.rs`, both copy drivers, both moves,
//! `naming.rs`, and `sequential_extract.rs` import.

use super::super::super::endings::{Endings, ItemEnding, LeftOutCounts, NotLanded};
use super::super::super::scan_source_tracker::shared_reason;
use cmdr_fs::app_path::{AppPath, AppPathBuf, Namer};
use cmdr_operation_log::types::OperationId;
use std::collections::HashMap;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use super::super::super::conflict::ApplyToAll;
use super::super::super::event_sinks::OperationEventSink;
use super::super::super::journal::{LandedFrom, TransferRoots};
use super::super::super::ledger::WrittenFile;
use super::super::super::locked_sources::LockedPlan;
use super::super::super::removal::Stamp;
use super::super::super::state::WriteOperationState;
use super::super::super::transfer_tree::NodeId;
use super::super::super::types::VolumeCopyConfig;
use super::super::transfer_probe::{OperationProbe, TaskRow};
use super::displaced_destination::DisplacedLedger;
use super::folder_metadata::FolderMetadata;
use super::link_carry::LinkCarry;
use super::piped_file::PipedFile;
use super::preflight::SourceHint;
use super::source_ledger::SourceLedger;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_operation_log::types::SkipReason;

/// The files a copy left out of one source, by why.
// DEFAULT-OK: nothing left out yet.
#[derive(Debug, Clone, Default)]
pub(crate) struct LeftInside {
    left_out: LeftOutCounts,
    /// The ones no path reaches.
    out_of_reach: usize,
}

impl LeftInside {
    pub(crate) fn add(&mut self, why: NotLanded, files: usize) {
        match why {
            NotLanded::LeftOut(why) => self.left_out.add(why, files),
            NotLanded::OutOfReach => self.out_of_reach += files,
        }
    }

    pub(crate) fn add_all(&mut self, more: &Self) {
        self.left_out.add_all(&more.left_out);
        self.out_of_reach += more.out_of_reach;
    }

    pub(crate) fn total(&self) -> usize {
        self.left_out.total() + self.out_of_reach
    }

    /// Records each in `endings`. ❌ Never through `WriteOperationState::settle`: the walk told the
    /// operation's `out_of_reach` about the ones no path reaches already.
    pub(crate) fn record_into(&self, endings: &Endings) {
        endings.record_left_out(&self.left_out);
        endings.record(ItemEnding::OutOfReach { bytes: 0 }, self.out_of_reach);
    }
}

/// How many FILE byte-copies this operation may have in flight at once, across
/// every merge walker at every level AND the concurrent driver's top-level file
/// tasks.
///
/// **ONE per operation.** ❌ Never one per directory level and ❌ never one per
/// top-level source: the concurrent driver already fans out `W` ways over
/// sources, so a `W`-wide window inside each walker would put `W²` files on one
/// connection — 100 at the shipped default of 10, far past the point where
/// throughput starts falling (measured 4-8 useful, degrading past it:
/// `docs/notes/transfer-subtree-concurrency-bench-2026-08-13.md`).
///
/// A width of 1 makes it [`FileWindow::is_serial`], which is what keeps MTP
/// (`max_concurrent_ops() == 1`) walking a subtree strictly one file at a time,
/// with no overlap of any kind — not even a directory create against a live
/// write. That backend's cap is a single USB bulk transport, not a guard-rail.
#[derive(Clone)]
pub(super) struct FileWindow(Option<Arc<tokio::sync::Semaphore>>);

impl FileWindow {
    /// `width` is [`super::copy::transfer_concurrency`]'s answer for the pair —
    /// the same number the top-level driver sizes its window with, ❌ never a
    /// second private constant.
    pub(super) fn new(width: usize) -> Self {
        Self((width > 1).then(|| Arc::new(tokio::sync::Semaphore::new(width))))
    }

    /// A window that never overlaps anything: every leaf runs inline, exactly as
    /// the walk did before it had a window at all. What `merge: None` callers
    /// (the archive scratch pull) and MTP both get.
    pub(super) fn serial() -> Self {
        Self(None)
    }

    pub(super) fn is_serial(&self) -> bool {
        self.0.is_none()
    }

    /// Reserves one of the operation's slots for a leaf about to stream. The
    /// permit rides INSIDE the leaf's future, so the slot comes back the moment
    /// that file finishes, fails, or is dropped.
    ///
    /// ❌ Never hold one across a recursive descent: a walker that held a permit
    /// while waiting for its children to take permits would deadlock the whole
    /// operation at width 1.
    pub(super) async fn reserve(&self) -> Option<tokio::sync::OwnedSemaphorePermit> {
        match &self.0 {
            // `acquire_owned` errors only on a closed semaphore, and nothing
            // closes this one; a `None` here would merely widen the window, so
            // it can't turn into a hang either way.
            Some(permits) => Arc::clone(permits).acquire_owned().await.ok(),
            None => None,
        }
    }
}

/// Context threaded into the merge walk so each pre-existing level can
/// resolve its clashing children through the same conflict machinery the
/// top-level copy uses (Stop-wait, the apply-to-all latch, conditional reduce,
/// type mismatches), without widening `copy_directory_streaming`'s already-long
/// argument list per item.
///
/// `None` means "no conflict resolution" — the caller is a path that streams a
/// directory into a brand-new destination where nothing can clash (the
/// cross-volume move's copy phase, or a plain non-merging copy). In that case
/// every `create_directory` either succeeds fresh or — if the dest happens to
/// already hold a same-named dir — the walk still merges structurally, but
/// per-child file clashes overwrite blindly (today's behavior for that path).
/// The volume copy/move pipelines pass `Some(_)` so deep clashes honor the
/// user's file policy.
pub(super) struct MergeCtx<'a> {
    pub events: &'a dyn OperationEventSink,
    pub operation_id: &'a OperationId,
    pub config: &'a VolumeCopyConfig,
    /// The operation's shared state — carries the cancel `intent`, the
    /// `conflict_slot` a Stop-mode prompt is answered through, and the
    /// `conflict_dispatch_lock` the resolver uses to serialize the human across
    /// concurrent merges.
    pub state: &'a Arc<WriteOperationState>,
    /// Op-wide apply-to-all latch, shared between the top-level dispatch and
    /// every deep merge level so a "…all" choice applies everywhere. Held only
    /// briefly per resolve (copy out → run the async resolver on the stack local
    /// → store back), mirroring the serial top-level path; the `Cancelled`-safe
    /// serialization of the human is the `conflict_dispatch_lock`'s job, not
    /// this cell's.
    pub apply_to_all: &'a Mutex<ApplyToAll>,
    /// Per-source-path hints from the preflight scan. Deep merge children aren't
    /// top-level sources, so they never have a hint — the resolver falls back to
    /// trait calls for them (the size/mtime annotations come from `get_metadata`
    /// on the Stop path only, bounded by the user's click time).
    pub source_hints: &'a HashMap<AppPathBuf, SourceHint>,
    /// The operation-wide file-copy window, shared by every walker. See
    /// [`FileWindow`] for why there is exactly one of these per operation.
    pub window: FileWindow,
    /// The operation's ledger of what cross-type Overwrites set aside. A deep
    /// clash hands its aside here, and the operation settles them all when it
    /// ends (`displaced_destination.rs::DisplacedLedger`).
    pub displaced: &'a DisplacedLedger,
    /// The operation's live in-flight table plus the row of the source whose
    /// subtree this walk is, so each leaf a walker overlaps gets its OWN row
    /// (and its own stall-abort token), numbered under that source. `None` in
    /// the tests that register no probe. A leaf runs inside its row's
    /// `CURRENT_TASK_PROBE` scope, which is what keeps the invariant every
    /// `TaskProbe` field assumes — one row, one write attempt — true once a
    /// subtree streams several files at once.
    pub probe: Option<MergeProbe>,
    /// A MOVE's answer about Locked items: a child it skips stays out of the
    /// copy whole, like a conflict Skip, and the sweep keeps it. `None` on a
    /// copy, which never touches an original (`locked_sources.rs`).
    pub locked: Option<&'a LockedPlan>,
    /// Which symlinks this operation lands as symlinks. `None` on a move, which
    /// follows them (`link_carry.rs`).
    pub links: Option<&'a LinkCarry>,
    /// The one decode pass several selected top-level files of a sequential
    /// archive read from (`sequential_batch.rs`). Read only by a top-level FILE
    /// source; `None` wherever no batch formed.
    pub batch: Option<&'a super::sequential_batch::SequentialBatch>,
    /// Whether the source's own destination was there when the driver looked, so the
    /// resolver asked what it is. Otherwise a folder found there came since, and the walk
    /// asks before it goes in.
    pub root_was_there: bool,
}

/// The in-flight table as a merge walk sees it: the operation's probe, plus the
/// row of the TOP-LEVEL source this walk descends from.
///
/// The two travel together because a leaf row can't be opened without both: the
/// table to open it in, and the source to number it under. Handing a walker the
/// probe alone is what let a walker and its own first leaf both render as `#0`.
#[derive(Clone)]
pub(super) struct MergeProbe {
    pub operation: Arc<OperationProbe>,
    /// The walker's own row. Every leaf of the subtree hangs off it.
    pub source_row: TaskRow,
}

/// A link the copy makes at the end.
pub(super) struct WaitingLink {
    pub(super) source: AppPathBuf,
    /// Where it goes: its name in the folder the walk made or found for its own folder.
    pub(super) dest: AppPathBuf,
    /// What the scan counted for it, which the bars get however it ends.
    pub(super) listed_size: u64,
    pub(super) node: Option<NodeId>,
    /// Its folder can't hold the name at all: `dest` is what the question shows.
    pub(super) name_refused: bool,
}

/// Records exactly what a single `copy_single_path` call wrote to the
/// destination, so rollback can remove only what this operation created — never
/// dest-only files that pre-existed a merged destination directory.
///
/// A directory source merges into an existing dest directory ("Overwrite means
/// merge for dirs"), so recording the top-level dest directory and recursively
/// deleting it on rollback would destroy the user's untouched files. Instead we
/// record:
/// - `files`: every destination FILE the copy streamed, in write order, each with
///   the byte count it was written with. Rollback deletes these individually; the
///   size is what lets both the in-flight reversal and the operation log
///   recognize a leaf INSIDE a copied folder (see [`WrittenFile`]).
/// - `dirs`: every destination DIRECTORY this copy newly created (i.e. the
///   `create_directory` call returned `Ok`, not `AlreadyExists`), in
///   creation order (shallowest first). Rollback removes these with a
///   non-recursive delete (empty-only on real backends), deepest first, so a
///   directory that still holds a pre-existing sibling survives.
///
/// Every path is an app path, as the walk joined it: on Windows a POSIX
/// server's `a\b` is one name, which a `std::path` value would split (into a
/// folder `a`, or in a journal row's folder and name). The driver hands each
/// ledger on in the `std::path` spelling the in-flight reversal reads, once
/// the journal has its rows (`WrittenFile::map_path`).
// DEFAULT-OK: an empty ledger is an operation that has created nothing yet, which is the
// one state where rollback correctly has nothing to undo.
#[derive(Default)]
pub(super) struct CreatedPaths {
    pub files: Mutex<Vec<WrittenFile<AppPathBuf>>>,
    pub dirs: Mutex<Vec<AppPathBuf>>,
    // The ones among `dirs` whose source folder holds nothing to copy, so they're whole as
    // they are: a Cancel takes back only an empty folder that was still to be filled.
    whole_while_empty: Mutex<HashSet<AppPathBuf>>,
    // The files the walk left out, for a pull that packs what landed
    // (`strategy.rs::pull_path_to_local`). ❌ Never the completion's count: that's `Endings`,
    // which each leaf reports to (`SourceProgress::skip_leaves`).
    pub left_inside: Mutex<LeftInside>,
    // The SOURCE path of each skipped child, and why (`skip_reason`). A skipped child never landed at
    // the destination, so the source copy is the only one: a MOVE sweeps its
    // source folder while preserving exactly these (see
    // `skipped_source_paths`), and a move out of an archive keeps the whole
    // source there while any is left (`left_anything_out`).
    pub skipped_sources: Mutex<Vec<(AppPathBuf, NotLanded)>>,
    // Deep-merge children that REPLACED an existing dest file. The operation-log
    // capture reads this per source (`overwrote_count`) so a copy / move whose
    // subtree overwrote anything finalizes `not_rollbackable` — deleting the
    // copies can't bring the overwritten originals back.
    pub overwrote_files: std::sync::atomic::AtomicUsize,
    // What a MOVE's copy walk carried out of the SOURCE: every file it copied,
    // with what the listing said about it, and every folder it listed. The
    // move's source sweep removes exactly this and nothing else
    // (`source_sweep.rs`). `None` on a copy, which never sweeps.
    pub source_ledger: Option<Mutex<SourceLedger>>,
    // When a top-level FILE source was last modified, for its journal row. `files` lists
    // no top-level file (the caller owns that path's bookkeeping), so its date rides here.
    source_modified: Mutex<Option<u64>>,
    // The folder walk in progress, by its two ends, and the originals of the files that
    // landed under another name in it (`journal::LandedFrom`).
    walk: Mutex<Option<(AppPathBuf, Namer, AppPathBuf)>>,
    landed_from: Mutex<LandedFrom>,
    // The links the walk met in a stranger's archive, which the copy makes after its last
    // file and folder (`links_last.rs`), and the folders it made, dated only then.
    waiting_links: Mutex<Vec<WaitingLink>>,
    held_folders: Mutex<FolderMetadata>,
    // Whether something had the name of a folder that must be new, so nothing was written.
    root_is_taken: std::sync::atomic::AtomicBool,
    // Whether files landed that `files` no longer lists: the driver took them when it held
    // this source for its links.
    landed_files_before: std::sync::atomic::AtomicBool,
}

impl CreatedPaths {
    /// Notes that something has the name of the folder this walk was to make new.
    pub(super) fn note_root_is_taken(&self) {
        self.root_is_taken.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// Whether the walk ended before its first write, on a name taken since the driver looked
    /// (`free_folder_name.rs`). Asked once per walk: the next one starts with "no", and with
    /// everything else this ledger holds.
    pub(super) fn take_root_is_taken(&self) -> bool {
        self.root_is_taken.swap(false, std::sync::atomic::Ordering::Relaxed)
    }

    /// Whether this source's walk made the folder at `path`.
    pub(super) fn made_folder(&self, path: &AppPath) -> bool {
        (self.dirs.lock_ignore_poison().iter()).any(|made| **made == *path)
    }

    /// Notes a link the copy makes at the end.
    pub(super) fn wait_with(&self, link: WaitingLink) {
        self.waiting_links.lock_ignore_poison().push(link);
    }

    /// Whether this source has links to wait for, so it isn't done yet.
    pub(super) fn has_waiting_links(&self) -> bool {
        !self.waiting_links.lock_ignore_poison().is_empty()
    }

    /// The links it waits for, in the order the walk met them.
    pub(super) fn take_waiting_links(&self) -> Vec<WaitingLink> {
        std::mem::take(&mut *self.waiting_links.lock_ignore_poison())
    }

    /// Keeps the folders the walk made undated until the links are in: making one bumps
    /// its folder's date.
    pub(super) fn hold_folders(&self, folders: FolderMetadata) {
        *self.held_folders.lock_ignore_poison() = folders;
    }

    /// The folders [`Self::hold_folders`] kept.
    pub(super) fn take_held_folders(&self) -> FolderMetadata {
        std::mem::take(&mut *self.held_folders.lock_ignore_poison())
    }

    /// Hands over what landed so far, for a source held for its links: the driver records
    /// it right away, so a stop before the links leaves nothing unrecorded.
    pub(super) fn hand_over_landed(&self) -> Vec<WrittenFile<AppPathBuf>> {
        let files = std::mem::take(&mut *self.files.lock_ignore_poison());
        if !files.is_empty() {
            self.landed_files_before
                .store(true, std::sync::atomic::Ordering::Relaxed);
        }
        files
    }

    /// Whether [`Self::hand_over_landed`] handed over any file.
    pub(super) fn landed_files_before(&self) -> bool {
        self.landed_files_before.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// A ledger that also keeps the [`SourceLedger`] a move's source sweep reads.
    /// `os_junk` is what the walk leaves out, which the sweep then removes with
    /// a folder that holds nothing else.
    pub(super) fn recording_sources(os_junk: cmdr_fs::os_junk_files::OsJunkFiles) -> Self {
        Self {
            source_ledger: Some(Mutex::new(SourceLedger::leaving_out(os_junk))),
            ..Self::default()
        }
    }

    /// Whether a move will sweep what this walk carries.
    pub(super) fn records_sources(&self) -> bool {
        self.source_ledger.is_some()
    }

    /// Notes a source folder the copy walk listed. A no-op on a copy.
    pub(super) fn record_walked_source_dir(&self, dir: &AppPath) {
        if let Some(ledger) = &self.source_ledger {
            ledger.lock_ignore_poison().record_walked_dir(dir.to_owned());
        }
    }

    /// Notes a source file the copy walk is carrying, with its stamp from before
    /// the copy (`source_ledger.rs::stamp_listed`). A no-op on a copy.
    pub(super) fn record_carried_source(&self, file: &AppPath, stamp: Stamp) {
        if let Some(ledger) = &self.source_ledger {
            ledger.lock_ignore_poison().record_carried_file(file.to_owned(), stamp);
        }
    }

    /// Notes the folder walk these paths come from: `source`, landing at `dest`.
    pub(super) fn record_walk(&self, source: &AppPath, source_namer: Namer, dest: &AppPath) {
        *self.walk.lock_ignore_poison() = Some((source.to_owned(), source_namer, dest.to_owned()));
    }

    /// Notes which original, a file or a folder, landed at `at`, for the history: the names can
    /// differ. Only inside a walked folder; a picked file's own row has both ends already.
    pub(super) fn record_landing(&self, original: &AppPath, at: &AppPath) {
        if let Some((source, source_namer, dest)) = &*self.walk.lock_ignore_poison() {
            let roots = TransferRoots {
                source,
                source_namer: *source_namer,
                dest,
            };
            self.landed_from.lock_ignore_poison().note(roots, at, original);
        }
    }

    /// The originals [`Self::record_landing`] noted, handed over whole.
    pub(super) fn take_landed_from(&self) -> LandedFrom {
        std::mem::take(&mut *self.landed_from.lock_ignore_poison())
    }

    /// Takes back a carried source file that never landed (a refused name the
    /// person skipped), so nothing about it reads as carried. The sweep spares
    /// a skipped path whatever the ledger says; this keeps the ledger true as
    /// well. A no-op on a copy.
    pub(super) fn forget_carried_source(&self, file: &AppPath) {
        if let Some(ledger) = &self.source_ledger {
            ledger.lock_ignore_poison().forget_carried_file(file);
        }
    }

    /// The source ledger a move's sweep reads, handed over whole. Empty on a
    /// copy.
    pub(super) fn take_source_ledger(&self) -> SourceLedger {
        self.source_ledger
            .as_ref()
            .map(|ledger| std::mem::take(&mut *ledger.lock_ignore_poison()))
            .unwrap_or_default()
    }

    /// Notes a file the copy landed at `path`: its bytes, the landed modified time its
    /// write reported (`LandedModified::Unknown` when it reported none), and its source's.
    pub(super) fn record_file(&self, path: AppPathBuf, piped: PipedFile) {
        self.files.lock_ignore_poison().push(
            WrittenFile::volume_at(path, piped.bytes)
                .landed_at(piped.landed)
                .copied_from(piped.source_modified),
        );
    }

    /// Notes when a top-level FILE source was last modified, as its copy read it.
    pub(super) fn note_source_modified(&self, modified: Option<u64>) {
        *self.source_modified.lock_ignore_poison() = modified;
    }

    /// What [`Self::note_source_modified`] noted; `None` for a folder source, whose files
    /// each carry their own.
    pub(super) fn source_modified(&self) -> Option<u64> {
        *self.source_modified.lock_ignore_poison()
    }

    /// Notes a symlink the copy landed at `path`, holding `target`.
    pub(super) fn record_link(&self, path: AppPathBuf, target: PathBuf) {
        self.files
            .lock_ignore_poison()
            .push(WrittenFile::volume_link(path, target));
    }

    /// Notes a folder the walk made at `path`, for the one it read at `source`.
    pub(super) fn record_dir(&self, source: &AppPath, path: AppPathBuf) {
        self.record_landing(source, &path);
        self.dirs.lock_ignore_poison().push(path);
    }

    /// Notes that nothing goes into the folder at `path`: the source's own is empty.
    pub(super) fn note_whole_while_empty(&self, path: &AppPath) {
        self.whole_while_empty.lock_ignore_poison().insert(path.to_owned());
    }

    /// The folders this walk made that something was still to go into.
    pub(super) fn dirs_to_fill(&self) -> Vec<AppPathBuf> {
        let whole = self.whole_while_empty.lock_ignore_poison();
        let dirs = self.dirs.lock_ignore_poison();
        dirs.iter().filter(|dir| !whole.contains(*dir)).cloned().collect()
    }

    /// Notes one child the walk left out, by its SOURCE path, so a move's source sweep can spare
    /// it.
    pub(super) fn record_skip(&self, source: AppPathBuf, why: NotLanded) {
        self.record_skipped_subtree(source, 1, why);
    }

    /// [`record_skip`](Self::record_skip) for a whole subtree at once (a folder whose own name
    /// the destination refused): `files` leaves under `source`, which a move's sweep then spares
    /// whole.
    pub(super) fn record_skipped_subtree(&self, source: AppPathBuf, files: usize, why: NotLanded) {
        self.left_inside.lock_ignore_poison().add(why, files);
        self.skipped_sources.lock_ignore_poison().push((source, why));
    }

    /// Tallies `items` of a source folder that no path reaches (`unreached_rows.rs`). ❌ Never
    /// under their paths: each names another item, which the move does carry and sweep.
    pub(super) fn record_unreached(&self, items: usize) {
        self.left_inside.lock_ignore_poison().add(NotLanded::OutOfReach, items);
    }

    /// The typed reason a folder left out whole was, or `None` when its skips
    /// have no reason of their own, or not all the same one.
    pub(super) fn skip_reason(&self) -> Option<SkipReason> {
        shared_reason(self.skipped_sources.lock_ignore_poison().iter().map(|(_, why)| *why))
    }

    /// Why the source stayed, for one that is a single item (a selected link). `None` when it
    /// didn't.
    pub(super) fn why_left_out(&self) -> Option<NotLanded> {
        self.skipped_sources.lock_ignore_poison().first().map(|(_, why)| *why)
    }

    /// Tally one child a deep merge overwrote (replaced an existing dest file).
    pub(super) fn record_overwrite(&self) {
        self.overwrote_files.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    /// Whether this copy overwrote any existing dest file in its subtree — the
    /// operation-log capture uses it (with the top-level file→file overwrite) to
    /// mark the op `not_rollbackable`.
    pub(super) fn any_overwrote(&self) -> bool {
        self.overwrote_files.load(std::sync::atomic::Ordering::Relaxed) > 0
    }

    /// Whether anything of the source stayed behind. ❌ Not the same as
    /// [`left_inside`](Self::left_inside) holding any: a folder left out for its name holds no file when it's empty, or when its
    /// files couldn't be counted. The move-out op deletes from the archive only
    /// what left nothing out.
    pub(super) fn left_anything_out(&self) -> bool {
        !self.skipped_sources.lock_ignore_poison().is_empty()
    }

    /// Whether something stayed because it failed (`../../carry_on.rs`).
    pub(super) fn any_failed(&self) -> bool {
        let skipped = self.skipped_sources.lock_ignore_poison();
        skipped.iter().any(|(_, why)| *why == NotLanded::FAILED)
    }

    /// Whether something stayed for a reason of its own, ❌ not a clash.
    pub(super) fn left_for_a_reason(&self) -> bool {
        let skipped = self.skipped_sources.lock_ignore_poison();
        skipped.iter().any(|(_, why)| why.has_own_reason())
    }

    /// The FILES this copy left out, by why.
    pub(super) fn take_left_inside(&self) -> LeftInside {
        std::mem::take(&mut *self.left_inside.lock_ignore_poison())
    }

    /// The source paths a deep merge skipped. A MOVE passes these to
    /// `remove_tree` so its source sweep spares the
    /// children that never landed at the destination — deleting them would
    /// destroy the user's only copy.
    pub(super) fn skipped_source_paths(&self) -> HashSet<AppPathBuf> {
        self.skipped_sources
            .lock_ignore_poison()
            .iter()
            .map(|(source, _)| source.clone())
            .collect()
    }
}
