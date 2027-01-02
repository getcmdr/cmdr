//! What a cancelled operation's reversal is allowed to touch, and how it says
//! what it left alone.
//!
//! Reversing a transfer deletes files and renames items back. Both acts are
//! destructive and both land at a path the operation may have written hours
//! earlier, so each one is decided by rechecking the ledger's snapshot
//! ([`super::ledger`]) against what's at the path RIGHT NOW. Still the entry
//! this operation wrote ⇒ act. Changed, or unprovable ⇒ leave it, and say why.
//!
//! **Recheck immediately before acting.** ❌ Never verify a batch and then act
//! on it: a verification that sat while other items were processed no longer
//! authorizes anything. `crates/cmdr-operation-log/DETAILS.md` explains why the same rule
//! shapes the history engine's loop.
//!
//! The vocabulary is deliberately the history engine's: [`verify_snapshot`]
//! decides what "this file changed" means for both, and the verdicts are
//! [`SkipReason`]s, so a user meets one set of answers whether they cancelled a
//! transfer or pressed Roll back in history.
//!
//! **What the copy made, the reversal can remove.** A copy that carried Locked
//! or a `deny delete` ACL onto what it landed made something `unlink` refuses,
//! even for its owner. A verified item whose removal is refused is cleared and
//! retried once (`cmdr_fs::metadata::remove_file_clearing_blockers`); one this
//! process can't clear (`schg`) is reported as [`SkipReason::Locked`].
//!
//! **What something else holds is tried again**: a few times on the spot
//! ([`LocalRetries`]), and a file once more when every other one is done. Each try is the
//! whole item, recheck first, ❌ never the bare removal: whoever held it may have saved over
//! it, so a retry also needs the file as the last try saw it ([`LastTry`]). Still held ⇒ [`SkipReason::InUse`]. The waits are the history engine's
//! (`cmdr_operation_log::rollback::InUseWaits`).

use cmdr_fs::disk as fs;
use std::io;
use std::path::{Path, PathBuf};

use cmdr_fs::entry::FileEntry;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::metadata::{RemovalRefusal, remove_dir_clearing_blockers, remove_file_clearing_blockers};
use cmdr_fs::volume::LandedModified;

use cmdr_operation_log::rollback::{
    InUseWaits, ItemResult, ItemsInUse, SkipTally, SnapshotVerdict, WaitPhase, verify_snapshot,
};
use cmdr_operation_log::types::SkipReason;

#[cfg(test)]
use super::ledger::CopyTransaction;
use super::ledger::{WrittenFile, WrittenIdentity};
use super::node_id::NodeId;
use super::put_back::is_in_use;
use super::state::WindDown;
use super::types::{CancelRollback, CancelRollbackOutcome};

/// What a reversal found at a path its ledger claims.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Recheck {
    /// Still the entry this operation put here. Go ahead.
    Act,
    /// Nothing is there any more: the end state the reversal wanted already
    /// holds, so this is an idempotent success rather than something to report.
    AlreadyGone,
    /// Leave it, and report this reason.
    Skip(SkipReason),
}

impl Recheck {
    /// Translate a snapshot verdict into the reversal's decision.
    fn of(verdict: SnapshotVerdict) -> Self {
        match PresentRecheck::of(verdict) {
            PresentRecheck::Act => Self::Act,
            PresentRecheck::Skip(reason) => Self::Skip(reason),
        }
    }
}

/// The same decision for an entry the caller has ALREADY found present, so
/// "nothing is there" can't be one of the answers.
///
/// It's a separate type rather than a [`Recheck`] whose `AlreadyGone` never
/// happens: a caller that fetched the entry itself has already answered that
/// question, and an arm it can't reach reads to the next author as a case
/// somebody forgot to think about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PresentRecheck {
    /// Still the entry this operation put here. Go ahead.
    Act,
    /// Leave it, and report this reason.
    Skip(SkipReason),
}

impl PresentRecheck {
    fn of(verdict: SnapshotVerdict) -> Self {
        match verdict {
            SnapshotVerdict::Match => Self::Act,
            SnapshotVerdict::Drift => Self::Skip(SkipReason::Drift),
            SnapshotVerdict::Unverifiable => Self::Skip(SkipReason::UnverifiablePrecondition),
        }
    }
}

/// Is what's at `file.path` right now still what this operation put there?
///
/// Read with `symlink_metadata`, matching how the ledger recorded it: a copied
/// symlink that dangles has to be FOUND here, and `metadata` would follow it to
/// its missing target and call the link absent.
pub(crate) fn recheck_local(file: &WrittenFile) -> Recheck {
    match stat_landed(&file.path) {
        Ok(live) => recheck_stat(file, &live),
        Err(decided) => decided,
    }
}

/// What's at `path` now, or what a recheck says when that can't be read.
fn stat_landed(path: &Path) -> Result<fs::Metadata, Recheck> {
    fs::symlink_metadata(path).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => Recheck::AlreadyGone,
        _ if is_in_use(&e) => Recheck::Skip(SkipReason::InUse),
        // The stat itself refused (a permission change, a dead mount). Nothing
        // is provable, so fail safe.
        _ => Recheck::Skip(SkipReason::UnverifiablePrecondition),
    })
}

/// [`recheck_local`] over the stat the caller holds.
fn recheck_stat(file: &WrittenFile, live: &fs::Metadata) -> Recheck {
    match &file.identity {
        WrittenIdentity::Unverifiable => Recheck::Skip(SkipReason::UnverifiablePrecondition),
        WrittenIdentity::VolumeFile { .. } | WrittenIdentity::VolumeLink { .. } => {
            // A volume entry in a local ledger is a bookkeeping bug, not a file
            // to delete on a guess.
            log::warn!(
                "reversal: {} was recorded through a volume backend but is being rechecked locally, leaving it",
                LogPrivate::path(&file.path)
            );
            Recheck::Skip(SkipReason::UnverifiablePrecondition)
        }
        WrittenIdentity::LocalDir { node } => match NodeId::of_stat(&file.path, live) {
            // A directory's own size shifts as children come and go, so the node
            // id is the whole check.
            Some(live_node) if live_node == *node => Recheck::Act,
            Some(_) => Recheck::Skip(SkipReason::Drift),
            None => Recheck::Skip(SkipReason::UnverifiablePrecondition),
        },
        WrittenIdentity::LocalFile { size, node } => match NodeId::of_stat(&file.path, live) {
            Some(live_node) if live_node != *node => Recheck::Skip(SkipReason::Drift),
            Some(_) => Recheck::of(verify_snapshot(Some(*size as i64), None, Some(live.len()), None)),
            None => Recheck::Skip(SkipReason::UnverifiablePrecondition),
        },
    }
}

/// Is what the backend reports at a volume path still what this operation wrote?
///
/// By its size, and by the date and the version it had once it landed, where the backend
/// told them: a save of the same size shows in those alone. One that was told and isn't
/// any more proves nothing, so the file stays.
///
/// `live` is the entry the caller already fetched, which is why the
/// answer is a [`PresentRecheck`]: a path the backend says is gone never reaches
/// here, so nothing pays a second round trip to re-ask.
pub(crate) fn recheck_volume<P: cmdr_fs::log_private::LogText>(
    file: &WrittenFile<P>,
    live: &FileEntry,
) -> PresentRecheck {
    match &file.identity {
        WrittenIdentity::VolumeFile { size } => {
            match (file.landed_version, live.version) {
                (Some(landed), Some(now)) if landed != now => return PresentRecheck::Skip(SkipReason::Drift),
                (Some(_), None) => return PresentRecheck::Skip(SkipReason::UnverifiablePrecondition),
                _ => {}
            }
            let landed_at = match file.landed_modified {
                LandedModified::Known(at) => at.and_then(|secs| i64::try_from(secs).ok()),
                LandedModified::Unknown => None,
            };
            PresentRecheck::of(verify_snapshot(
                Some(*size as i64),
                landed_at,
                live.size,
                as_dated_at_landing(landed_at, live.modified_at),
            ))
        }
        // No volume backend reports a node id, so a local identity can't be
        // rechecked here, and a link answers to `recheck_volume_link`. Reaching
        // this is a bookkeeping bug; fail safe.
        WrittenIdentity::LocalFile { .. } | WrittenIdentity::LocalDir { .. } | WrittenIdentity::VolumeLink { .. } => {
            log::warn!(
                "reversal: {} was recorded as a local entry but is being rechecked through a volume, leaving it",
                LogPrivate::path(&file.path)
            );
            PresentRecheck::Skip(SkipReason::UnverifiablePrecondition)
        }
        WrittenIdentity::Unverifiable => PresentRecheck::Skip(SkipReason::UnverifiablePrecondition),
    }
}

/// A live date, read as the landed one where only a FAT drive's storage is between them: it keeps even
/// seconds alone, and the server's OS can show the odd one it was given until it reads the drive again.
/// ❗ Rounding only ever goes down by one, so any later date still says somebody saved.
fn as_dated_at_landing(landed_at: Option<i64>, live: Option<u64>) -> Option<u64> {
    let landed = landed_at.and_then(|secs| u64::try_from(secs).ok());
    match (landed, live) {
        (Some(landed), Some(now)) if now % 2 == 0 && now + 1 == landed => Some(landed),
        _ => live,
    }
}

/// Is the symlink at a volume path still the one this operation landed? It is
/// when it holds the target it landed with; `live_target` is what the backend
/// reads there now, `None` for something that isn't a link.
pub(crate) fn recheck_volume_link(recorded: &Path, live_target: Option<&Path>) -> PresentRecheck {
    if live_target == Some(recorded) {
        PresentRecheck::Act
    } else {
        PresentRecheck::Skip(SkipReason::Drift)
    }
}

/// When the last try saw a local file saved, which the next one has to find unchanged: an
/// edit in place keeps the node, and can keep the size.
///
/// ❗ Two stats of the landed file, never the ledger's word against a stat: that's what makes a
/// date sound here ([`WrittenIdentity`] says why the ledger holds none). In whole seconds, so
/// a drive that rounds the date it was given can't pass for an edit.
// DEFAULT-OK: no try yet, so there is nothing the next one has to match.
#[derive(Debug, Default)]
pub(crate) struct LastTry {
    saw: Option<Option<i64>>,
}

impl LastTry {
    /// Whether `live` is dated as the last try saw it, or there was none. Notes it for the next.
    fn saw_the_same(&mut self, live: &fs::Metadata) -> bool {
        let now = super::journal::mtime_secs(live);
        self.saw.replace(now).is_none_or(|before| before == now)
    }
}

/// What an I/O refusal comes to: held by something else, or not doable.
pub(crate) fn refusal_reason(e: &io::Error) -> SkipReason {
    if is_in_use(e) {
        SkipReason::InUse
    } else {
        SkipReason::Failed
    }
}

/// The two removals a local reversal makes. A seam, because no portable test can make the
/// OS call a file busy; production is always [`OnDisk`].
pub(crate) trait Removals {
    /// Remove one file, or a link itself.
    fn file(&self, path: &Path) -> Result<(), RemovalRefusal>;
    /// Remove one empty directory.
    fn dir(&self, path: &Path) -> Result<(), RemovalRefusal>;
}

/// The real removals, clearing what the copy carried over.
pub(crate) struct OnDisk;

impl Removals for OnDisk {
    fn file(&self, path: &Path) -> Result<(), RemovalRefusal> {
        remove_file_clearing_blockers(path)
    }

    fn dir(&self, path: &Path) -> Result<(), RemovalRefusal> {
        remove_dir_clearing_blockers(path)
    }
}

/// The tries a local reversal gives what something else holds. Blocks between them, so it
/// belongs on the blocking thread these reversals run on.
pub(crate) struct LocalRetries<'a> {
    waits: InUseWaits<'a>,
    wind_down: &'a WindDown,
}

impl<'a> LocalRetries<'a> {
    /// `tell` hears what the reversal waits for, once that's worth saying
    /// ([`WindDown::report_waiting`]).
    pub(crate) fn telling(wind_down: &'a WindDown, tell: impl Fn(Option<ItemsInUse>) + Send + Sync + 'a) -> Self {
        Self {
            waits: InUseWaits::telling(tell),
            wind_down,
        }
    }

    /// Run `try_item` (the WHOLE item at `path`, its recheck included) until it's decided,
    /// its tries are used up, or the person stops the reversal.
    pub(crate) fn run(
        &mut self,
        phase: WaitPhase,
        path: &Path,
        mut try_item: impl FnMut() -> ItemResult,
    ) -> ItemResult {
        let stop = || self.wind_down.stop_requested();
        let mut retries = 0;
        loop {
            let result = try_item();
            let again = self
                .waits
                .block_again(phase, || shown_name(path), &result, &mut retries, &stop);
            if !again {
                return result;
            }
        }
    }

    /// Put an item that's still in use off until [`last_tries`](Self::last_tries).
    pub(crate) fn set_aside(&mut self) {
        self.waits.set_aside();
    }

    /// Give everything `held` its last try through `try_item`, after one short wait, and hand
    /// each result to `decided`. `path_of` is where an item sits. Once the person stops the
    /// reversal, the rest is decided as still in use without a try. Whether it ran to the end
    /// without a stop.
    pub(crate) fn last_tries<T>(
        &mut self,
        held: Vec<T>,
        path_of: impl Fn(&T) -> &Path,
        mut try_item: impl FnMut(&mut T) -> ItemResult,
        mut decided: impl FnMut(ItemResult, &T),
    ) -> bool {
        let stop = || self.wind_down.stop_requested();
        let Some(first) = held.first().map(|item| shown_name(path_of(item))) else {
            return true;
        };
        let mut trying = self.waits.block_to_settle(first, &stop);
        for mut item in held {
            trying = trying && !stop();
            let result = if trying {
                try_item(&mut item)
            } else {
                ItemResult::Skipped(SkipReason::InUse)
            };
            decided(result, &item);
        }
        trying
    }
}

/// What a person knows the item at `path` by.
fn shown_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Remove one local file this operation wrote, if it's still that file, and still as an
/// earlier try saw it.
pub(crate) fn remove_local_file(file: &WrittenFile, last_try: &mut LastTry, removals: &dyn Removals) -> ItemResult {
    let recheck = match stat_landed(&file.path) {
        Ok(live) => match recheck_stat(file, &live) {
            Recheck::Act if !last_try.saw_the_same(&live) => Recheck::Skip(SkipReason::Drift),
            decided => decided,
        },
        Err(decided) => decided,
    };
    match recheck {
        Recheck::AlreadyGone => ItemResult::Skipped(SkipReason::AlreadyGone),
        Recheck::Skip(reason) => ItemResult::Skipped(reason),
        Recheck::Act => removal_result(removals.file(&file.path), &file.path),
    }
}

/// The verdict on one removal a recheck authorized.
fn removal_result(removed: Result<(), RemovalRefusal>, path: &Path) -> ItemResult {
    match removed {
        Ok(()) => ItemResult::Reversed,
        Err(RemovalRefusal::Io(e)) if e.kind() == io::ErrorKind::NotFound => {
            ItemResult::Skipped(SkipReason::AlreadyGone)
        }
        Err(RemovalRefusal::Locked) => {
            log::warn!(
                "reversal: {} wears a lock this process can't clear",
                LogPrivate::file_path(path)
            );
            ItemResult::Skipped(SkipReason::Locked)
        }
        Err(RemovalRefusal::Io(e)) => {
            log::warn!("reversal: couldn't remove {}: {e}", LogPrivate::file_path(path));
            ItemResult::Skipped(refusal_reason(&e))
        }
    }
}

/// Reverse a local copy's whole ledger: every file it still claims, newest
/// first, then the directories it created deepest-first and empty-only, then
/// the entries it displaced, back to their own names.
///
/// **The cells' composition, and only theirs.** In production a person is
/// always behind a reversal, so the walk that runs is
/// `transfer::copy::rollback::rollback_with_progress` — the same order and the
/// same per-item recheck, plus the reverse-progress frames and the mid-rollback
/// stop check a person needs. Nothing auto-reverses a copy any more: a failure
/// keeps what landed, because a file in that ledger may already have replaced
/// the user's original. This one exists so the recheck rules can be exercised
/// on a bare ledger without a sink.
#[cfg(test)]
pub(crate) fn reverse_copy_transaction(transaction: &mut CopyTransaction) -> ReversalTally<PathBuf> {
    let mut tally = ReversalTally::default();
    while let Some(file) = transaction.pop_file() {
        let result = remove_local_file(&file, &mut LastTry::default(), &OnDisk);
        tally.record(result, file.path);
    }
    for dir in transaction.created_dirs.iter().rev() {
        tally.record(remove_local_dir_if_empty(dir, &OnDisk), dir.clone());
    }
    // Last, once the names are free again: an entry a landing renamed out of the
    // way comes home. Deliberately not tallied — the person counted the items
    // they asked to copy, and putting one of their own files back isn't one of
    // them. A restore that can't land says so in the log and leaves the aside.
    transaction.restore_displaced();
    tally
}

/// Remove a directory this operation created, but only once it's empty.
///
/// **Establishes the emptiness itself** rather than reading it off the removal's
/// refusal, so a non-empty directory is reported as the honest `DirNotEmpty`
/// instead of a generic failure. A directory holding something the operation
/// didn't write (a file the user dropped in, a neighbour a drifted sibling kept
/// alive) stays, which is the whole point.
pub(crate) fn remove_local_dir_if_empty(dir: &Path, removals: &dyn Removals) -> ItemResult {
    let mut entries = match cmdr_fs::dir_read::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return ItemResult::Skipped(SkipReason::AlreadyGone),
        Err(e) => return ItemResult::Skipped(refusal_reason(&e)),
    };
    if entries.next().is_some() {
        return ItemResult::Skipped(SkipReason::DirNotEmpty);
    }
    match removals.dir(dir) {
        Ok(()) => ItemResult::Reversed,
        Err(RemovalRefusal::Io(e)) if e.kind() == io::ErrorKind::NotFound => {
            ItemResult::Skipped(SkipReason::AlreadyGone)
        }
        // Something arrived after the look above.
        Err(RemovalRefusal::Io(e)) if e.kind() == io::ErrorKind::DirectoryNotEmpty => {
            ItemResult::Skipped(SkipReason::DirNotEmpty)
        }
        Err(RemovalRefusal::Locked) => ItemResult::Skipped(SkipReason::Locked),
        Err(RemovalRefusal::Io(e)) => ItemResult::Skipped(refusal_reason(&e)),
    }
}

/// Where the two draining counters stand after `processed` of `total` ledger
/// entries. Both are interpolated over the ledger rather than decremented, so
/// they reach zero together at the end of the walk however many entries the
/// reversal actually removed — the bar lands on its end whether an entry was
/// removed, left alone, or refused to go.
pub(crate) fn drained(files_at_cancel: usize, bytes_at_cancel: u64, processed: u32, total: usize) -> (usize, u64) {
    if total == 0 || processed as usize >= total {
        return (0, 0);
    }
    let left = 1.0 - f64::from(processed) / total as f64;
    (
        (files_at_cancel as f64 * left) as usize,
        (bytes_at_cancel as f64 * left) as u64,
    )
}

/// Whether the item is as it was before the operation, whoever saw to it.
pub(crate) fn is_undone(result: ItemResult) -> bool {
    result.on_the_original().1.is_none()
}

/// What one reversal did, accumulated item by item.
///
/// Mirrors the history engine's accumulator, and reports twice: on the
/// `write-cancelled` event ([`Self::into_cancel_rollback`]), and to the history, whose
/// rows get each item's outcome when the operation is finalized ([`Self::take_decided`]).
///
/// `P` is how the reversal's ledger holds a path: the disk's own, or a volume's app path.
#[derive(Debug)]
pub(crate) struct ReversalTally<P> {
    reversed: u32,
    skipped: u32,
    skips: SkipTally,
    canceled: bool,
    /// Every item decided so far, where it had landed. Off the ledger's entries as they're
    /// popped, so a big copy's paths are never held twice.
    decided: Vec<(P, ItemResult)>,
}

/// A tally nobody has recorded into is a reversal that has processed nothing, which is
/// exactly what every zero here says.
impl<P> Default for ReversalTally<P> {
    fn default() -> Self {
        Self {
            reversed: 0,
            skipped: 0,
            skips: SkipTally::default(),
            canceled: false,
            decided: Vec::new(),
        }
    }
}

impl ReversalTally<PathBuf> {
    /// Count one item. `path` is where the reversal found it, so a report can
    /// name the file rather than only the reason.
    pub(crate) fn record(&mut self, result: ItemResult, path: PathBuf) {
        self.record_named(result, path, |path| shown_name(path));
    }
}

impl<P> ReversalTally<P> {
    /// [`ReversalTally::record`] for a caller holding the item at an app path (the volume
    /// reversal): `example_name` is its leaf name as the progress row shows it, read only for a
    /// skip.
    pub(crate) fn record_named(&mut self, result: ItemResult, path: P, example_name: impl FnOnce(&P) -> String) {
        // What counts as undone is worth nothing to a user reading what got left behind.
        match result.on_the_original().1 {
            None => self.reversed += 1,
            Some(reason) => {
                self.skipped += 1;
                self.skips.record_named(reason, example_name(&path));
            }
        }
        self.decided.push((path, result));
    }

    /// Hands over what became of each item, for the history (`journal::record_own_rollback`).
    pub(crate) fn take_decided(&mut self) -> Vec<(P, ItemResult)> {
        std::mem::take(&mut self.decided)
    }

    /// The user stopped the reversal partway, so the ledger still claims files.
    pub(crate) fn mark_canceled(&mut self) {
        self.canceled = true;
    }

    /// How many items this reversal has walked past so far, undone or not — what
    /// the progress bar advances on, so it always reaches its end.
    pub(crate) fn processed(&self) -> u32 {
        self.reversed + self.skipped
    }

    /// How the reversal ended.
    ///
    /// The three outcomes mirror `cmdr_operation_log::rollback::resolve_final_state`:
    /// a stop before the reversal reached a single item undid nothing; a stop
    /// after it did, or a full pass that skipped something, is partial; a full
    /// pass with no skips is the complete undo (vacuously so for an empty
    /// ledger, which is honest — everything this operation wrote is gone).
    pub(crate) fn outcome(&self) -> CancelRollbackOutcome {
        if self.canceled {
            if self.processed() == 0 {
                CancelRollbackOutcome::NotRolledBack
            } else {
                CancelRollbackOutcome::PartiallyRolledBack
            }
        } else if self.skipped == 0 {
            CancelRollbackOutcome::RolledBack
        } else {
            CancelRollbackOutcome::PartiallyRolledBack
        }
    }

    /// Fold into the payload the `write-cancelled` event carries.
    pub(crate) fn into_cancel_rollback(self) -> CancelRollback {
        CancelRollback {
            outcome: self.outcome(),
            reversed: self.reversed,
            skips: self.skips.into_breakdowns(),
            // The abandoned-write sweep runs OUTSIDE the ledger walk, so its
            // leftovers are attached by the caller that ran it
            // (`CancelRollback::with_staged_leftovers`).
            staged_leftovers: Vec::new(),
            // Only a cross-FS move's source sweep has originals to account for,
            // and it has no ledger to walk — it never reaches this tally.
            originals_still_in_place: None,
            // A displaced-original restore runs outside this tally. Its caller
            // attaches any fallback names after the ledger walk.
            recovered: Vec::new(),
            may_be_deleted: None,
            deletes_unanswered: 0,
            // Said on the event's way out (`ending_said.rs`).
            goes_on: false,
        }
    }
}

#[cfg(test)]
#[path = "reversal_tests.rs"]
mod tests;
