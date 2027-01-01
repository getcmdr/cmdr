//! A search that keeps going: the app's one run registry, and the reads feeding a
//! run.
//!
//! `execute.rs` orchestrates a live search (coverage → the index and what memory
//! holds → the reads). The run registry, [`ResultStream`], the run-state data, and
//! the one terminal report ([`CoverageFacts`]) are `cmdr-search`'s
//! (`cmdr_search::run`); this module holds the app's ONE [`SearchRuns`] and owns
//! what a run does with the news of the reads it follows (`ground.rs`):
//!
//! - **[`follow`]**, which takes the news until every read is over.
//! - **[`WalkJudge`]**, which matches a found entry through the crate's
//!   `CompiledQuery` and `ExcludeRules`.
//!
//! ## Superseding is not cancelling
//!
//! A superseded run goes on taking its news (Decision 11): the read it started is
//! what the refined query joins, and it stops when the last run following it
//! leaves.
//!
//! An MCP call gets the same run, the same read, and the same answer, folded into
//! one reply by [`collect`] because its transport can't carry a stream.

use cmdr_fs::volume::VolumeId;
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, LazyLock, Mutex};

use cmdr_fs::entry::TagRef;
use cmdr_fs::path_hash::hash_path;
use cmdr_index::{CoveredEntry, GroundBatch};

use crate::ignore_poison::IgnorePoison;

use super::engine::{derive_icon_id, home_relative_parent};
use super::excludes::ExcludeRules;
use super::ground::{Folders, GroundNews, News};
use super::matcher::{AskedTags, CompiledQuery};
use super::types::SearchResultEntry;

pub(crate) mod collect;
pub(crate) mod events;
pub(crate) mod walked;

pub(crate) use cmdr_search::run::{
    BATCH_INTERVAL, CoverageFacts, CoverageKind, LiveAnswer, LiveRun, ResultStream, RunOrigin, RunSink, SearchPhase,
    SearchRunError, SearchRuns, UnreadableGround, UnresolvedScope, WalkEnding,
};
pub(crate) use collect::CollectingSink;
pub(crate) use events::TauriSearchEventSink;

// ── The app's runs ───────────────────────────────────────────────────

/// Every run in flight in this process, so the dialog closing or the app quitting
/// reaches each of them from wherever it notices.
static RUNS: LazyLock<SearchRuns> = LazyLock::new(SearchRuns::new);

/// Register a run, superseding the dialog runs it speaks over
/// ([`SearchRuns::register`]).
pub(crate) fn register(run_id: &str, volume_id: &VolumeId, origin: RunOrigin) -> Arc<LiveRun> {
    RUNS.register(run_id, volume_id, origin)
}

/// Forget a run that has reached its terminal state.
pub(crate) fn deregister(run_id: &str) {
    RUNS.deregister(run_id);
}

/// Stop one run and its walk. Returns whether there was one to stop.
pub(crate) fn cancel_live_run(run_id: &str) -> bool {
    RUNS.cancel(run_id)
}

/// Whether the run named will still report its ending ([`SearchRuns::is_live`]).
pub(crate) fn is_live_run(run_id: &str) -> bool {
    RUNS.is_live(run_id)
}

/// Stop every run and every walk behind them: the app quitting.
pub(crate) fn cancel_all_live_runs() {
    #[cfg(test)]
    crate::test_support::note_effect("searches stopped");
    RUNS.cancel_all();
}

/// Stop every DIALOG run except the one named: the dialog closing
/// ([`SearchRuns::cancel_dialog_runs_except`]).
pub(crate) fn cancel_dialog_runs_except(keep_run_id: Option<&str>) {
    RUNS.cancel_dialog_runs_except(keep_run_id);
}

/// Serializes the app tests that register a run in the app's one registry.
/// Registering supersedes every OTHER dialog run in it, so two tests running at
/// once would silence each other. The crate's own tests take a fresh
/// [`SearchRuns`] each and need no lock.
#[cfg(test)]
pub(crate) fn test_registry_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock_ignore_poison()
}

// ── The reads, taken into the stream ─────────────────────────────────

/// Everything matching a found entry needs, resolved once per run.
pub(crate) struct WalkJudge<'a> {
    /// The same predicates the arena scan applied, by construction
    /// (`matcher.rs`).
    pub(crate) compiled: &'a CompiledQuery,
    /// The same exclusions the arena scan applied (`excludes.rs`), against a
    /// found entry's own path rather than an ancestor id chain.
    pub(crate) excludes: &'a ExcludeRules,
    /// Where the ancestor walk stops: the volume's mount root, or `None` for the
    /// boot volume.
    pub(crate) volume_root: Option<&'a str>,
    /// The absolute home directory, for the `~` in a row's parent path.
    pub(crate) home_dir: Option<&'a str>,
    /// The paths the index already answered for, by hash (`ground::answer`).
    pub(crate) answered: &'a HashSet<u64>,
    /// Folders memory already answered for, everything in them included
    /// (`ground::Plan`).
    pub(crate) passed_over: &'a Folders,
    /// The Finder tags the query names, or `None` when it names none.
    pub(crate) asked_tags: Option<&'a AskedTags>,
    /// Reads one path's tags off the disk (`disk_tags.rs`), or answers none on a drive without.
    pub(crate) read_tags: &'a dyn Fn(&str) -> Vec<TagRef>,
}

impl WalkJudge<'_> {
    /// Judge one batch and hand what survives to the stream. `roots` are the
    /// folders this run wants out of a read that may be on others too.
    ///
    /// ❌ It reports no progress: where a read is comes from its own heartbeat
    /// (see [`set_walk_progress`](ResultStream::set_walk_progress)), so a run
    /// that is receiving no batches still shows one.
    fn consume(&self, batch: &GroundBatch, roots: &Folders, stream: &mut ResultStream<'_>) {
        if !stream.wants_results() {
            return;
        }
        let own = batch.roots.iter().filter_map(|root| root.entry.as_ref());
        for entry in own.chain(batch.entries.iter().map(|found| &found.entry)) {
            if !walked::matches_walked(self.compiled, entry, self.home_dir) {
                continue;
            }
            let path = entry.path.to_string_lossy();
            if !roots.hold(&path) || self.passed_over.hold(&path) {
                continue;
            }
            if !self.answered.is_empty() && self.answered.contains(&hash_path(&path)) {
                continue;
            }
            // Last of the predicates, since it asks the disk; before the exclusions, so an untagged
            // entry never counts as hidden.
            let asked = self.asked_tags.map(|asked| (asked, (self.read_tags)(&path)));
            if asked.as_ref().is_some_and(|(asked, tags)| !asked.pass(tags)) {
                continue;
            }
            if let Some(hidden) = self.excludes.hidden_walked(&path, self.volume_root) {
                stream.note_excluded(hidden);
                continue;
            }
            let mut row = live_result_entry(entry, &path, self.home_dir);
            if let Some((_, tags)) = asked {
                row.tags = tags;
            } else if stream.takes_rows() {
                row.tags = (self.read_tags)(&path);
            }
            stream.add_walked(row);
        }
    }
}

/// One found entry as a result row.
///
/// `entry_id` is `0`: a found entry has no row in the index, and nothing downstream may
/// use one to look it up. Its size is its own (pre-hardlink-dedup, what a listing
/// shows), and a directory arrives without a recursive size, since what's in it is
/// still being read (Accepted difference 5).
fn live_result_entry(entry: &CoveredEntry, path: &str, home_dir: Option<&str>) -> SearchResultEntry {
    // The name the matcher judged it under, not a second derivation of it: a row
    // shown under a different name than it matched by is the same silent fork
    // `matcher.rs` exists to prevent.
    let name = walked::covered_name(&entry.path).into_owned();
    SearchResultEntry {
        icon_id: derive_icon_id(&name, entry.is_directory),
        name,
        parent_path: home_relative_parent(path, home_dir),
        path: path.to_string(),
        is_directory: entry.is_directory,
        size: entry.logical_size,
        modified_at: entry.modified_at,
        tags: Vec::new(),
        entry_id: 0,
        shown_size: Default::default(),
    }
}

/// How the reads ended, and whether what they found was all there was.
///
/// Two answers rather than one, because they're independent: a read can get to
/// the end of every root, uncancelled, and still have abandoned directories inside
/// them (Accepted difference 9). Folding that into [`WalkEnding::Interrupted`]
/// would make the UI say the drive went away, which isn't what happened.
pub(crate) struct WalkResult {
    pub(crate) ending: WalkEnding,
    /// A read gave up on ground it started, so its rows are a lower bound
    /// whatever `ending` says.
    pub(crate) abandoned_ground: bool,
    /// Folders a read couldn't open while the volume stayed there
    /// (`GroundOutcome::failed_roots`). Each one is a folder nothing read.
    pub(crate) failed_roots: Vec<String>,
}

/// One read as the run following it sees it.
#[derive(Default)]
pub(crate) struct Reading {
    /// The folders the run wants from it.
    pub(crate) roots: Folders,
    /// How many folders it has started on, all of its roots counted.
    pub(crate) dirs_scanned: Arc<AtomicU64>,
    pub(crate) current_dir: Arc<Mutex<Option<String>>>,
}

/// Take the news of `reads` into `stream` until they're all over or somebody stops
/// the run. News carries a read's place in `reads`.
pub(super) fn follow(
    news: &Receiver<GroundNews>,
    reads: &[Reading],
    judge: &WalkJudge<'_>,
    stream: &mut ResultStream<'_>,
) -> WalkResult {
    // Said ONCE up front rather than waited for: a run learns it has moved on from
    // the arena at the moment it does, and the stream's own record of the phase is
    // right from the first turn.
    let phase = SearchPhase::Walking;
    report_progress(reads, stream);
    stream.announce(phase);

    let mut result = WalkResult {
        ending: WalkEnding::Completed,
        abandoned_ground: false,
        failed_roots: Vec::new(),
    };
    let mut going = reads.len();
    while going > 0 && !stream.run().is_cancelled() {
        report_progress(reads, stream);
        match news.recv_timeout(BATCH_INTERVAL) {
            Ok((read, News::Batch(batch))) => {
                judge.consume(&batch, &reads[read].roots, stream);
                stream.flush_if_due(phase);
            }
            Ok((read, News::Ended(outcome))) => {
                going -= 1;
                if !outcome.finished {
                    result.ending = WalkEnding::Interrupted;
                }
                result.abandoned_ground |= outcome.abandoned_ground;
                let wanted = |root: &String| reads[read].roots.hold(root);
                result
                    .failed_roots
                    .extend(outcome.failed_roots.into_iter().filter(wanted));
            }
            // Nothing arrived, so nothing new to say — but a row found 99 ms ago
            // has waited long enough, and a cancel is checked at the top.
            Err(RecvTimeoutError::Timeout) => stream.flush_if_due(phase),
            // A read went away without a word, so nothing may claim its ground.
            Err(RecvTimeoutError::Disconnected) => {
                result.ending = WalkEnding::Interrupted;
                break;
            }
        }
    }
    // One last reading, so the terminal event carries the directories the reads
    // got through after the final tick rather than stopping short of them.
    report_progress(reads, stream);
    // Ahead of whatever the reads say: they stopped because we did, and a read that
    // stopped without us stopped because its ground went away (an ejected drive, a
    // share that dropped), which is a different sentence and a different state.
    if stream.run().is_cancelled() {
        result.ending = WalkEnding::Cancelled;
    }
    result
}

/// Copy the reads' own progress into the stream. Called every turn, so "still
/// working" survives a read that is finding nothing.
fn report_progress(reads: &[Reading], stream: &mut ResultStream<'_>) {
    let scanned = reads.iter().map(|read| read.dirs_scanned.load(Ordering::Relaxed)).sum();
    let current = reads
        .iter()
        .rev()
        .find_map(|read| read.current_dir.lock_ignore_poison().clone());
    stream.set_walk_progress(scanned, current);
}

#[cfg(test)]
mod tests;
