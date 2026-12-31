//! Scan-preview state: one map from `preview_id` to everything the app knows
//! about that preview, the per-file `FileInfo` / `ScanResult` carriers, and the
//! TTL safety-net over settled entries.
//!
//! These types are owned here but re-exported from `lifecycle/state.rs`, so existing
//! `state::FileInfo` / `state::ScanResult` / `state::CachedScanResult` paths
//! keep resolving.
//!
//! The map is a private field of [`ScanPreviews`], one per engine: every
//! insert, read, and take goes through a method here, so the coherence canary
//! and the request binding can't be bypassed by a new call site writing the
//! map.
//!
//! ## One map, because "the preview is gone" is ambiguous
//!
//! A preview is either in flight or settled, and a settled one carries WHY it
//! settled: complete (with its `CachedScanResult`), errored (with the typed
//! failure its operation reports), or cancelled. Splitting in-flight state from results would leave a window
//! where a worker has dropped its in-flight entry but not yet published its
//! result, and an operation waiting on that preview cannot tell that window
//! apart from "evicted", "errored", or "never existed". One entry, replaced in
//! place, makes the publication atomic.
//!
//! ## Claims
//!
//! An operation that intends to consume a preview CLAIMS it, exactly one owner
//! per preview (`claim_preview`). The claim is what lets the progress bridge
//! forward the walk's counts under the operation's id, what exempts the result
//! from TTL eviction while its owner waits behind a busy lane, and what stops a
//! dialog teardown from freeing a result an operation is about to read.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use cmdr_fs::app_path::{AppPath, AppPathBuf};

use super::transfer_tree::{NodeId, TreeModel, TreeOrder, built, from_local_scan};
use super::types::{ScanPreviewPurpose, WriteOperationError};
use cmdr_fs::volume::{CopyScanResult, LeftOutFiles, ScannedFile};

#[path = "scan_cache_previews.rs"]
mod previews;
pub(super) use previews::{PreviewClaim, ScanOutcome, ScanPreviewState, ScanPreviews};
#[cfg(test)]
pub(super) use previews::{SCAN_RESULT_TTL, expired_scan_result_ids};

/// Cached result from a completed scan preview.
///
/// ❌ The fields are PRIVATE and stay that way: build one through
/// `from_local_walk` or `from_volume_batch`. The two production walks emit
/// genuinely different shapes, and a hand-written literal is how a test invents
/// a third one that production has never once produced — which is exactly how
/// the empty-`per_path` bug got certified by a suite full of fully-populated
/// fixtures.
pub(super) struct CachedScanResult {
    /// What the preview was walked for. A walk keeps what its dialog needs, so
    /// one purpose's file list isn't another's: only a delete's stops at a
    /// mount and counts a selected link as the link, and the local delete
    /// walker removes the list as is (`ScanPreviews::take_cached_delete_scan`).
    purpose: ScanPreviewPurpose,
    /// The top-level paths the preview was asked to walk. A `preview_id` proves
    /// the frontend once asked for a scan; it proves nothing about WHICH scan,
    /// so `take_cached_scan_result` refuses an entry whose sources don't match
    /// the operation's own. Without this, an operation on `/b` would happily
    /// act on a cached preview of `/a`, and on delete that has no rollback.
    /// Typed, as the start that asked for the preview holds them, whichever
    /// walk ran: a volume batch scan's as it walked them, a local walk's read
    /// back from its `std::path` values (`wire_paths::engine_app`).
    sources: Vec<AppPathBuf>,
    files: Vec<FileInfo>,
    dirs: Vec<PathBuf>,
    file_count: usize,
    /// Write footprint (un-dedup'd). See `CopyScanResult::total_bytes`.
    total_bytes: u64,
    /// `du`-equivalent source footprint (hardlinks counted once). See
    /// `CopyScanResult::dedup_bytes`.
    dedup_bytes: u64,
    /// Per-source-path scan results: one `CopyScanResult` per top-level source,
    /// carrying its type and totals. The copy pipeline's cached branch rebuilds
    /// `source_hints` from it rather than probing `is_directory` per path
    /// (which on MTP each list the parent dir), so a source missing from here
    /// costs a round trip and a source wrongly absent costs a wrong answer.
    /// Keyed typed, as `sources` is.
    per_path: Vec<(AppPathBuf, CopyScanResult)>,
    /// Every file's size and date from a volume scan whose backend keeps them
    /// (S3, `BatchScanResult::files`), for a cost estimate. `None` otherwise.
    scanned_files: Option<Vec<ScannedFile>>,
    /// The transfer's live tree, built by a `ScanPreviewPurpose::Transfer`
    /// walk and handed to the operation that consumes this preview, the way
    /// `per_path` is. `None` for a delete's or a compress's preview.
    tree: Option<TreeModel>,
    /// What the walk left out (`ScanPreviewState::leaves_out`). An operation that
    /// leaves out something else isn't a hit: its totals and file list would
    /// name files it won't write, or miss ones it will.
    leaves_out: LeftOutFiles,
    /// See [`ScanResult::left_out_by_filter`].
    left_out_by_filter: LeftOutByFilter<AppPathBuf>,
    /// See [`ScanResult::loops_left_out`].
    loops_left_out: Vec<PathBuf>,
    /// See [`ScanResult::special_left_out`].
    special_left_out: Vec<PathBuf>,
    /// See [`ScanResult::out_of_reach`].
    out_of_reach: Vec<PathBuf>,
    /// The top-level items' native paths, for a VOLUME scan of one of this computer's own drives
    /// (a second disk, a stick). It counted its files without listing them, so what needs each one
    /// (`stream_losses.rs`) walks again from here. Empty for any other volume and for a local walk,
    /// whose `files` and `dirs` say it all.
    native_tops: Vec<PathBuf>,
    /// Which item holds an extra data stream, once a dialog asked (`stream_losses.rs`).
    found_stream: super::stream_losses::FoundStream,
}

impl CachedScanResult {
    /// Records what the walk left out.
    pub(super) fn leaving_out(self, leaves_out: impl Into<LeftOutFiles>) -> Self {
        Self {
            leaves_out: leaves_out.into(),
            ..self
        }
    }

    /// Records what the person's filter left out of a volume's walk.
    pub(super) fn filtering_out(self, left_out_by_filter: LeftOutByFilter<AppPathBuf>) -> Self {
        Self {
            left_out_by_filter,
            ..self
        }
    }

    /// [`Self::filtering_out`] for the local walk's `std::path` values.
    pub(super) fn filtering_out_native(self, left_out: LeftOutByFilter) -> Self {
        self.filtering_out(LeftOutByFilter {
            files: left_out.files,
            // Each is one of `sources`, which all have a key when any preview is a hit.
            selected: previews::stored_keys(&left_out.selected).unwrap_or_default(),
        })
    }

    /// Records what the walk couldn't reach.
    pub(super) fn without_reaching(self, out_of_reach: Vec<PathBuf>) -> Self {
        Self { out_of_reach, ..self }
    }

    /// Carries a volume scan's kept files along, for `cached_cost_facts`.
    pub(super) fn keeping_files(self, scanned_files: Option<Vec<ScannedFile>>) -> Self {
        Self { scanned_files, ..self }
    }

    /// Records the links back up their own path the walk left out.
    pub(super) fn noting_loops(self, loops_left_out: Vec<PathBuf>) -> Self {
        Self { loops_left_out, ..self }
    }

    /// Records the pipes, sockets, and devices the walk left out.
    pub(super) fn noting_special_files(self, special_left_out: Vec<PathBuf>) -> Self {
        Self {
            special_left_out,
            ..self
        }
    }

    /// Carries where a volume scan of this computer's own drive started ([`Self::native_tops`]).
    pub(super) fn on_this_computer_at(self, native_tops: Vec<PathBuf>) -> Self {
        Self { native_tops, ..self }
    }

    /// Carries the transfer tree a transfer's preview built.
    pub(super) fn with_tree(self, tree: Option<TreeModel>) -> Self {
        Self { tree, ..self }
    }

    /// The LOCAL `std::fs` walk's shape (`run_scan_preview`): a per-file
    /// `FileInfo` list, the directories it found, one `CopyScanResult` per
    /// top-level source.
    ///
    /// `file_count` is derived from `files`: a caller passing it is one more
    /// thing to get wrong. The walk's sources and per-source results come back
    /// typed through the store's one read-back (`previews::stored_key`), the way back from the
    /// `start_native` crossing that handed the walk its `std::path` sources.
    pub(super) fn from_local_walk(
        purpose: ScanPreviewPurpose,
        sources: Vec<PathBuf>,
        files: Vec<FileInfo>,
        dirs: Vec<PathBuf>,
        total_bytes: u64,
        dedup_bytes: u64,
        per_path: Vec<(PathBuf, CopyScanResult)>,
    ) -> Self {
        // A source with no key (none a start crossed) leaves the entry keyed by nothing, a miss.
        let sources = previews::stored_keys(&sources).unwrap_or_default();
        let per_path: Vec<(AppPathBuf, CopyScanResult)> = per_path
            .into_iter()
            .filter_map(|(path, scan)| Some((previews::stored_key(&path)?, scan)))
            .collect();
        // Stronger than `insert_scan_result`'s generic canary, because this
        // constructor knows which shape it's building: a local walk that found
        // files walked at least one source, so it recorded at least one.
        debug_assert!(
            files.is_empty() || !per_path.is_empty(),
            "a local walk that found {} files must record a per-source result",
            files.len()
        );
        Self {
            purpose,
            sources,
            file_count: files.len(),
            files,
            dirs,
            total_bytes,
            dedup_bytes,
            per_path,
            scanned_files: None,
            tree: None,
            leaves_out: LeftOutFiles::default(),
            left_out_by_filter: LeftOutByFilter::default(),
            loops_left_out: Vec::new(),
            special_left_out: Vec::new(),
            native_tops: Vec::new(),
            found_stream: super::stream_losses::FoundStream::default(),
            out_of_reach: Vec::new(),
        }
    }

    /// The VOLUME batch scan's shape (`run_volume_scan_preview`, SMB / MTP): no
    /// per-file list at all (consumers read `per_path`, and a delete that needs
    /// paths recurses itself), and aggregate counters.
    pub(super) fn from_volume_batch(
        purpose: ScanPreviewPurpose,
        sources: Vec<AppPathBuf>,
        file_count: usize,
        total_bytes: u64,
        dedup_bytes: u64,
        per_path: Vec<(AppPathBuf, CopyScanResult)>,
    ) -> Self {
        Self {
            purpose,
            sources,
            files: Vec::new(),
            dirs: Vec::new(),
            file_count,
            total_bytes,
            dedup_bytes,
            per_path,
            scanned_files: None,
            tree: None,
            leaves_out: LeftOutFiles::default(),
            left_out_by_filter: LeftOutByFilter::default(),
            loops_left_out: Vec::new(),
            special_left_out: Vec::new(),
            native_tops: Vec::new(),
            found_stream: super::stream_losses::FoundStream::default(),
            out_of_reach: Vec::new(),
        }
    }

    /// What an operation reads of it.
    fn into_scan(self) -> ScanResult<AppPathBuf> {
        ScanResult {
            files: self.files,
            dirs: self.dirs,
            file_count: self.file_count,
            total_bytes: self.total_bytes,
            dedup_bytes: self.dedup_bytes,
            per_path: self.per_path,
            tree: self.tree,
            loops_left_out: self.loops_left_out,
            special_left_out: self.special_left_out,
            out_of_reach: self.out_of_reach,
            left_out_by_filter: self.left_out_by_filter,
            unreadable: Vec::new(),
        }
    }
}

/// What a cost estimate reads off a settled preview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanCostFacts {
    /// How many files the preview counted.
    pub files: usize,
    /// How many folders it counted.
    pub dirs: usize,
    /// How many bytes those files hold.
    pub bytes: u64,
    /// Every file's size, and its date where the scan saw one: a local walk's
    /// sizes (undated: a local file's date bills nothing), or an S3 scan's
    /// sizes and upload dates. `None` when the scan kept no per-file list.
    pub per_file: Option<Vec<ScannedFile>>,
    /// How many of the selected items are folders. The estimate needs the
    /// shape of the selection, not only its totals: each selected item is
    /// stat'd and its name probed at the destination, and only what lands
    /// inside a folder the operation makes skips the no-overwrite check.
    pub selected_folders: usize,
    /// The size of each selected item that's a file, in selection order.
    pub selected_file_sizes: Vec<u64>,
}

// ============================================================================
// FileInfo (used for scanning and sorting)
// ============================================================================

/// File info collected during scan (used for sorting).
#[derive(Debug, Clone)]
pub(super) struct FileInfo {
    pub path: PathBuf,
    /// Parent of the original source (used to compute relative path for destination)
    pub source_root: PathBuf,
    pub size: u64,
    /// Bytes this entry contributes to operation progress. Equals `size` for
    /// the first occurrence of an inode in the scan; `0` for subsequent
    /// hardlink pairs to the same inode. Active-phase counters (delete,
    /// trash, copy, move) sum this so the bar denominator (`total_bytes`,
    /// also dedup'd at scan time) and the numerator (`bytes_done`) stay in
    /// agreement. Without this split, a hardlink-heavy tree like cargo's
    /// `target/` overshoots — 81.6 GB delete numerator against a 59.84 GB
    /// scan denominator on a real-world repro.
    ///
    /// Set per call site: scan sets it from inode tracking; sites that build
    /// `FileInfo` without inode info (the oracle path in `walk_cached_entries`,
    /// MTP synthesis) fall back to `size` and accept the documented
    /// cross-boundary overshoot (see `crates/cmdr-operations/DETAILS.md`).
    pub progress_bytes: u64,
    pub is_symlink: bool,
    /// This file's row in the transfer's live tree, set when the tree is built
    /// from the walk (`ScanResult::order_by_transfer_tree`), so the driver reports
    /// against it without looking a path up. `None` outside a transfer.
    pub tree_node: Option<NodeId>,
}

impl FileInfo {
    /// Construct a `FileInfo` from filesystem metadata, treating it as the
    /// first observation of its inode (`progress_bytes == size`). Use
    /// `with_progress_bytes` to override when the scan-side inode tracker
    /// has already seen this inode.
    pub(crate) fn new(path: PathBuf, source_root: PathBuf, metadata: &std::fs::Metadata) -> Self {
        let size = metadata.len();
        Self {
            path,
            source_root,
            size,
            progress_bytes: size,
            is_symlink: metadata.is_symlink(),
            tree_node: None,
        }
    }

    /// Override `progress_bytes` (typically with `0`) when the scan-side
    /// inode tracker reports this file shares an inode with a previously-seen
    /// `FileInfo`. Keeps `size` (the actual file size) intact for sites that
    /// need it (conflict checks, file-size limits).
    #[must_use]
    pub(crate) fn with_progress_bytes(mut self, progress_bytes: u64) -> Self {
        self.progress_bytes = progress_bytes;
        self
    }

    /// Compute the destination path for this file given the destination root.
    pub(crate) fn dest_path(&self, destination: &Path) -> PathBuf {
        // Strip source_root from path to get relative path, then join with destination
        if let Ok(relative) = self.path.strip_prefix(&self.source_root) {
            // allowed-std-join: a native transfer's destination (only `named_destination` asks)
            destination.join(relative)
        } else {
            // Fallback: just use the filename
            // allowed-std-join: a native transfer's destination (only `named_destination` asks)
            destination.join(self.path.file_name().unwrap_or_default())
        }
    }
}

/// Information about files to be processed.
pub(super) struct ScanResult<K = PathBuf> {
    pub files: Vec<FileInfo>,
    /// For deletion: in reverse order, deepest first.
    pub dirs: Vec<PathBuf>,
    /// Not including directories.
    pub file_count: usize,
    /// Write footprint (un-dedup'd): every file at full size. Copy's
    /// disk-space check and active-phase bar use this. See
    /// `CopyScanResult::total_bytes`.
    pub total_bytes: u64,
    /// `du`-equivalent source footprint (hardlinks counted once). Delete's
    /// active phase uses this; the Copy dialog shows it as context. See
    /// `CopyScanResult::dedup_bytes`.
    pub dedup_bytes: u64,
    /// Per-source-path scan results, populated by volume scan previews so the
    /// copy pipeline can seed `source_hints` without re-statting, keyed as the
    /// caller asked: a native door's `std::path` values, or the typed door's app
    /// paths. The local walk records them too.
    pub per_path: Vec<(K, CopyScanResult)>,
    /// The transfer tree a transfer's preview built, `None` when this result
    /// came from anywhere else.
    pub tree: Option<TreeModel>,
    /// Links on an OS mount that lead back to a folder above them, which the
    /// walk left out (`cmdr_fs::dir_read::hidden_loops`). A transfer counts each as
    /// skipped; a delete refuses.
    pub loops_left_out: Vec<PathBuf>,
    /// Pipes, sockets, and devices, which the walk left out: there's nothing in one to copy. A transfer
    /// counts each as skipped.
    pub special_left_out: Vec<PathBuf>,
    /// What the walk left out because no path reaches it, a path per row
    /// (`WalkContext::on_out_of_reach`). Whoever acts on this result owes
    /// `out_of_reach::note_unreached_paths`, so the completion names it.
    pub out_of_reach: Vec<PathBuf>,
    /// What "Only some files" left out of a copy (#707). In none of the counts above.
    pub left_out_by_filter: LeftOutByFilter<K>,
    /// The folders the walk left out because they wouldn't open, for an operation that carries on past
    /// a failure (`carry_on.rs`); in none of the lists and counts above. Whoever acts on this result
    /// owes each of them the question whether the operation goes on without it. ❗ What's in one is
    /// unknown. Empty from a preview, which fails on the first.
    pub unreadable: Vec<UnreadableFolder>,
}

/// What the person's filter left out of a copy's scan (`cmdr_fs::copy_filter`). Its default is
/// nothing left out, which is every scan without a filter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LeftOutByFilter<K = PathBuf> {
    /// How many files, the `selected` ones included: what the dialog and the finished copy say.
    pub files: usize,
    /// The top-level sources it left out, which the copy then never starts on.
    pub selected: Vec<K>,
}

impl<K> Default for LeftOutByFilter<K> {
    fn default() -> Self {
        Self {
            files: 0,
            selected: Vec::new(),
        }
    }
}

impl<K: Clone + Eq + std::hash::Hash> LeftOutByFilter<K> {
    /// `sources` without the ones the filter left out, in their own order.
    pub(super) fn left_of(&self, sources: &[K]) -> Vec<K> {
        let out: HashSet<&K> = self.selected.iter().collect();
        sources.iter().filter(|source| !out.contains(source)).cloned().collect()
    }
}

/// A folder a walk couldn't open, and why.
#[derive(Debug, Clone)]
pub(super) struct UnreadableFolder {
    pub(super) path: PathBuf,
    pub(super) error: WriteOperationError,
}

impl ScanResult<AppPathBuf> {
    /// The same result with each source's own filed under the value `asked` has for it
    /// ([`first_asked`]); one nobody asked for goes.
    pub(super) fn filed_as(self, asked: &HashMap<&AppPath, &PathBuf>) -> ScanResult {
        let per_path = self
            .per_path
            .into_iter()
            .filter_map(|(key, scan)| Some(((*asked.get(&*key)?).clone(), scan)))
            .collect();
        let left_out_by_filter = LeftOutByFilter {
            files: self.left_out_by_filter.files,
            selected: (self.left_out_by_filter.selected.iter())
                .filter_map(|key| asked.get(&**key).map(|source| (*source).clone()))
                .collect(),
        };
        ScanResult {
            left_out_by_filter,
            files: self.files,
            dirs: self.dirs,
            file_count: self.file_count,
            total_bytes: self.total_bytes,
            dedup_bytes: self.dedup_bytes,
            per_path,
            tree: self.tree,
            loops_left_out: self.loops_left_out,
            special_left_out: self.special_left_out,
            out_of_reach: self.out_of_reach,
            unreadable: self.unreadable,
        }
    }
}

/// A settled preview's result, taken from the store.
struct Taken {
    scan: ScanResult<AppPathBuf>,
    /// It covers more than was asked for. ❗ Its lists name items nobody asked for, until [`ScanResult::only`].
    walked_more: bool,
}

/// Whether `walked` holds every one of `requested`.
fn holds_all(walked: &[AppPathBuf], requested: &[AppPathBuf]) -> bool {
    let walked: HashSet<&AppPath> = walked.iter().map(|path| &**path).collect();
    requested.iter().all(|path| walked.contains(&**path))
}

/// Whether two path lists hold the same paths, ignoring order and duplicates.
fn same_path_set(a: &[AppPathBuf], b: &[AppPathBuf]) -> bool {
    // The usual case, and hashing 200,000 paths twice took 200 ms no cancel could stop.
    if a == b {
        return true;
    }
    let left: HashSet<&AppPath> = a.iter().map(|path| &**path).collect();
    let right: HashSet<&AppPath> = b.iter().map(|path| &**path).collect();
    left == right
}

/// Which of `sources` each key stands for, `keys` naming them by position: the first, for one
/// asked twice. Hashed, ❌ never a search per key: that's the square of a big selection (#2462).
fn first_asked<'a>(keys: &'a [AppPathBuf], sources: &'a [PathBuf]) -> HashMap<&'a AppPath, &'a PathBuf> {
    let mut asked = HashMap::with_capacity(keys.len());
    for (key, source) in keys.iter().zip(sources) {
        asked.entry(&**key).or_insert(source);
    }
    asked
}

impl ScanResult {
    /// What a delete's walk found at and under `sources`, part of what was walked: "Delete the others" takes
    /// exactly what the dialog's walk found there. A file whose other name isn't in here frees nothing, and the
    /// totals say so.
    fn only(mut self, sources: &[PathBuf]) -> Self {
        let kept: HashSet<&Path> = sources.iter().map(PathBuf::as_path).collect();
        let under = |path: &Path| path.ancestors().any(|above| kept.contains(above));
        self.files.retain(|file| under(&file.path));
        self.dirs.retain(|dir| under(dir));
        self.loops_left_out.retain(|link| under(link));
        self.special_left_out.retain(|path| under(path));
        self.out_of_reach.retain(|path| under(path));
        self.file_count = self.files.len();
        self.total_bytes = self.files.iter().map(|file| file.size).sum();
        self.dedup_bytes = self.files.iter().map(|file| file.progress_bytes).sum();
        self
    }

    /// What the walk met and listed nowhere, so nothing walks it and it stays where it is.
    pub(super) fn unwalked(&self) -> impl Iterator<Item = &PathBuf> {
        self.loops_left_out.iter().chain(&self.special_left_out)
    }

    /// Names each link and each special file the walk left out in the operation's skip list. A transfer settles
    /// them as `SkipReason::LinkLoop` and `SkipReason::NoContent`. ❌ Not the whole operation state, which is
    /// built on this module.
    pub(super) fn note_left_out(&self, skips: &super::skip_list::SkipList) {
        for (paths, cause) in [
            (&self.loops_left_out, super::types::SkipCause::Link),
            (&self.special_left_out, super::types::SkipCause::SpecialFile),
        ] {
            for path in paths {
                skips.record(crate::wire_paths::engine_text(path), cause);
            }
        }
    }

    /// The transfer's live tree for what this local walk found, with `files`
    /// put in its order: the order the copy starts them in, so the rows below
    /// the active one really are next. The tree is the preview's, or built here
    /// from `files` and `dirs`, every file learning its node.
    ///
    /// ❗ A tree bug (`transfer_tree::built`) answers `None` and leaves `files`
    /// in the walk's order with no nodes: the copy a tree-less transfer makes.
    /// Nothing is reordered until every rank is known, so a panic midway can't
    /// leave the list half sorted.
    pub(super) fn order_by_transfer_tree(&mut self, sources: &[PathBuf], order: &TreeOrder) -> Option<TreeModel> {
        let preview_tree = self.tree.take();
        let (files, dirs) = (&self.files, &self.dirs);
        let ordered = built(order, "ordering a local walk", || {
            let (tree, nodes): (TreeModel, Vec<Option<NodeId>>) = match preview_tree {
                Some(tree) => (tree, files.iter().map(|file| file.tree_node).collect()),
                None => from_local_scan(
                    sources,
                    dirs,
                    files.iter().map(|file| (file.path.as_path(), file.size)),
                    order,
                )?,
            };
            let ranks = tree.tree_order_ranks();
            // Every walked file has a node; one without would go last, not nowhere.
            let keys: Vec<u32> = nodes
                .iter()
                .map(|node| node.map_or(u32::MAX, |node| ranks.of(node)))
                .collect();
            Some((tree, nodes, keys))
        })
        .flatten();
        let Some((tree, nodes, keys)) = ordered else {
            log::warn!(
                target: "cmdr_operations",
                "transfer tree: none for this copy, so its files go in the walk's order"
            );
            for file in &mut self.files {
                file.tree_node = None;
            }
            return None;
        };
        let mut keyed: Vec<(u32, FileInfo)> = keys
            .into_iter()
            .zip(self.files.drain(..))
            .zip(nodes)
            .map(|((key, mut file), node)| {
                file.tree_node = node;
                (key, file)
            })
            .collect();
        keyed.sort_by_key(|(key, _)| *key);
        self.files = keyed.into_iter().map(|(_, file)| file).collect();
        Some(tree)
    }
}

#[cfg(test)]
#[path = "scan_cache_tests.rs"]
mod cache_binding_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt::Instant;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    // ---- expired_scan_result_ids (TTL safety net) ----

    #[test]
    fn expired_scan_result_ids_returns_only_stale_entries() {
        let now = Instant::now();
        let ttl = Duration::from_secs(300);
        let fresh = now - Duration::from_secs(10);
        let stale = now - Duration::from_secs(400);
        let fresh_id = String::from("fresh");
        let stale_id = String::from("stale");
        let entries = vec![(&fresh_id, fresh), (&stale_id, stale)];

        let expired = expired_scan_result_ids(entries, now, ttl);

        assert_eq!(expired, vec![String::from("stale")]);
    }

    #[test]
    fn expired_scan_result_ids_empty_when_all_fresh() {
        let now = Instant::now();
        let ttl = Duration::from_secs(300);
        let a = String::from("a");
        let b = String::from("b");
        let entries = vec![(&a, now), (&b, now - Duration::from_secs(299))];

        let expired = expired_scan_result_ids(entries, now, ttl);

        assert!(expired.is_empty());
    }

    #[test]
    fn expired_scan_result_ids_boundary_is_strictly_greater_than_ttl() {
        // Exactly at the TTL is NOT expired; one tick past it is.
        let now = Instant::now();
        let ttl = Duration::from_secs(300);
        let at_ttl = String::from("at-ttl");
        let past_ttl = String::from("past-ttl");
        let entries = vec![
            (&at_ttl, now - Duration::from_secs(300)),
            (&past_ttl, now - Duration::from_secs(301)),
        ];

        let expired = expired_scan_result_ids(entries, now, ttl);

        assert_eq!(expired, vec![String::from("past-ttl")]);
    }

    // ---- FileInfo derived sort keys ----

    fn make_file_info(path: &str, source_root: &str) -> FileInfo {
        FileInfo {
            path: crate::testing::start_native_text(path),
            source_root: crate::testing::start_native_text(source_root),
            size: 0,
            progress_bytes: 0,
            is_symlink: false,
            tree_node: None,
        }
    }

    #[test]
    fn dest_path_preserves_relative_layout_under_destination_root() {
        // Kills: replace dest_path → Default::default().
        let info = make_file_info("/src/dir/sub/leaf.txt", "/src");
        assert_eq!(
            info.dest_path(Path::new("/dst")),
            PathBuf::from("/dst/dir/sub/leaf.txt")
        );
    }

    #[test]
    fn dest_path_falls_back_to_filename_when_prefix_does_not_match() {
        // The fallback branch: when strip_prefix fails, just place the file
        // by name at the destination root.
        let info = make_file_info("/elsewhere/file.bin", "/different-root");
        assert_eq!(info.dest_path(Path::new("/dst")), PathBuf::from("/dst/file.bin"));
    }
}
