//! How one file of a local copy settles: counted done or skipped (with its
//! progress milestone), asked about when the destination refuses its name, and,
//! once it landed, journaled and recorded in the in-flight ledger.
//!
//! The per-file bookkeeping `copy_single_item` (`single_item.rs`) calls at every
//! exit, kept apart from the copy flow so the two landing branches (a symlink
//! carried as-is, a regular file) settle through one door and can't drift. And how
//! the whole copy closes out its ledger, one function per way it can end.

use cmdr_fs::disk as fs;
use cmdr_operation_log::types::OperationId;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cmdr_fs::log_private::LogPrivate;
use cmdr_operation_log::types::{NotRollbackableReason, SkipReason};

use crate::conflict::note_clash_skip;
use crate::endings::{LeftOut, NotLanded};
use crate::event_sinks::OperationEventSink;
use crate::ledger::{CopyTransaction, WrittenFile};
use crate::refused_name::{RefusedItem, RefusedNameAnswer, ask_blocking, refusal_reason};
use crate::scan_cache::ScanResult;
use crate::scan_source_tracker::FileVerdict;
use crate::scope::OpScope;
use crate::state::{FileInfo, WriteOperationState};
use crate::transfer::failed_local::{FailedLocal, Place, leave_out_unreadable};
use crate::transfer::named_destination::Landings;
use crate::transfer::recovered_name::take_kept_originals;
use crate::transfer_tree::TreeLeaf;
use crate::types::{
    RecoveredOriginal, SourceItemOutcome, WriteOperationError, WriteOperationPhase, WriteOperationType,
    WriteSourceItemDoneEvent,
};

/// A name the destination refused, and the person left out.
const NAME_REFUSED: NotLanded = NotLanded::because(SkipReason::NameRefused);

/// Operation-wide context for the per-file milestone emit. Bundled into one
/// struct so the six emit sites in `copy_single_item` don't each restate
/// ten arguments to [`record_file_done`].
pub(super) struct PerFileCtx<'a> {
    pub(super) events: &'a dyn OperationEventSink,
    pub(super) state: &'a Arc<WriteOperationState>,
    pub(super) operation_id: &'a OperationId,
    pub(super) operation_type: WriteOperationType,
    pub(super) files_total: usize,
    pub(super) bytes_total: u64,
    /// The file's transfer-tree row.
    pub(super) row: &'a TreeLeaf,
}

/// Marks one file as completed: settles its tree row by `verdict`, bumps the
/// cumulative counters, and emits a `Copying`-phase `WriteProgressEvent`
/// carrying the bumped values. The row settles first, so a view pulled on
/// that event already shows it.
///
/// Called from every `Ok`-return site in `copy_single_item` (regular file
/// copy, symlink copy, per-file Skip, type-mismatch parent Skip, same-file
/// no-op). Owning the milestone here — rather than in the driver's
/// `Transferred` arm — means both `copy_files_with_progress_inner` (which
/// goes through `drive_transfer_serial_sync`) and `move_with_staging` (which
/// calls `copy_single_item` directly inside its own copy loop) see the same
/// per-file milestone shape. Without that, single-file ops never see the FE's
/// files-done axis cross `0/1` before the dialog closes on the complete
/// event, because the chunked-copy callback (or an instant clonefile) leaves
/// the axis snapshotted at the pre-iteration value.
///
/// Fires unconditionally (no throttle): per-file milestones are bounded by
/// file count, and throttle suppression of this specific event is the bug
/// being fixed. The chunked intra-file emit inside `copy_single_item` keeps
/// its own throttle for the byte-axis stream.
pub(super) fn record_file_done(
    ctx: &PerFileCtx<'_>,
    source: &Path,
    write_weight: u64,
    files_done: &mut usize,
    bytes_done: &mut u64,
    verdict: FileVerdict,
) {
    match verdict {
        FileVerdict::CarriedOut => ctx.row.complete(),
        FileVerdict::Skipped(why) => ctx.row.skip(why.left_as()),
    }
    *files_done += 1;
    *bytes_done += write_weight;
    super::super::transfer_driver::emit_progress_and_status(
        ctx.events,
        ctx.state,
        ctx.operation_id,
        ctx.operation_type,
        WriteOperationPhase::Copying,
        source.file_name().map(|n| n.to_string_lossy().to_string()),
        *files_done,
        ctx.files_total,
        *bytes_done,
        ctx.bytes_total,
    );
}

/// A file write that failed with `error`: when the destination refused the
/// file's NAME, asks the person (`crate::refused_name`), and a Skip counts the
/// file as skipped. Anything else, a Stop included, is the failure it was.
///
/// Nothing of the file is at the destination by then and nothing is in the
/// ledger, so a cross-FS move's sweep (which deletes the ledger) keeps its
/// source.
pub(super) fn skip_if_refused(
    error: WriteOperationError,
    source: &Path,
    dest: &Path,
    write_weight: u64,
    ctx: &PerFileCtx<'_>,
    files_done: &mut usize,
    bytes_done: &mut u64,
) -> Result<FileVerdict, WriteOperationError> {
    // One that carries on past a failure asks nobody: the refusal goes on its list.
    if ctx.state.carry_on.is_on() {
        return Err(error);
    }
    let Some(reason) = refusal_reason(&error) else {
        return Err(error);
    };
    let item = RefusedItem {
        operation_id: ctx.operation_id,
        source_path: crate::wire_paths::engine_text(source),
        dest_path: crate::wire_paths::engine_text(dest),
        source_size: Some(write_weight),
        source_is_directory: false,
        reason,
    };
    match ask_blocking(ctx.state, ctx.events, &item) {
        RefusedNameAnswer::Skip => {
            record_file_done(
                ctx,
                source,
                write_weight,
                files_done,
                bytes_done,
                FileVerdict::Skipped(NAME_REFUSED),
            );
            Ok(FileVerdict::Skipped(NAME_REFUSED))
        }
        RefusedNameAnswer::Stop => Err(error),
        RefusedNameAnswer::Cancelled => Err(WriteOperationError::Cancelled {
            message: "Operation cancelled by user".into(),
        }),
    }
}

/// What a loop over [`copy_single_item`](super::copy_single_item) counts against, for one of its files
/// that failed.
pub(in crate::transfer) struct LoopTotals<'a> {
    pub(in crate::transfer) events: &'a dyn OperationEventSink,
    pub(in crate::transfer) state: &'a Arc<WriteOperationState>,
    pub(in crate::transfer) operation_id: &'a OperationId,
    pub(in crate::transfer) operation_type: WriteOperationType,
    pub(in crate::transfer) files_total: usize,
    pub(in crate::transfer) bytes_total: u64,
}

impl<'a> LoopTotals<'a> {
    fn with_row(self, row: &'a TreeLeaf) -> PerFileCtx<'a> {
        PerFileCtx {
            events: self.events,
            state: self.state,
            operation_id: self.operation_id,
            operation_type: self.operation_type,
            files_total: self.files_total,
            bytes_total: self.bytes_total,
            row,
        }
    }
}

/// `file`'s copy failed with `error`: counted as left out when the operation carries on past it
/// (`crate::carry_on`), else the failure it was. `place` is where it was to land.
///
/// Nothing of it is in the ledger, which gets a file only once it landed, so a cross-FS move's sweep
/// keeps its source.
pub(in crate::transfer) fn leave_out_failed(
    totals: LoopTotals<'_>,
    file: &FileInfo,
    place: &Place,
    row: &TreeLeaf,
    files_done: &mut usize,
    bytes_done: &mut u64,
    error: WriteOperationError,
) -> Result<FileVerdict, WriteOperationError> {
    let failed = FailedLocal {
        original: &file.path,
        is_folder: false,
        files: 1,
        is_uncounted: false,
        place,
    };
    if !failed.is_left_out(totals.state, &error) {
        return Err(error);
    }
    let verdict = FileVerdict::Skipped(NotLanded::FAILED);
    record_file_done(
        &totals.with_row(row),
        &file.path,
        file.size,
        files_done,
        bytes_done,
        verdict,
    );
    Ok(verdict)
}

/// `file` is where it was headed already, since a stopped move brought it (`crate::brought_before`):
/// counted as left out, with nothing of it staged. `place` is what it was headed for.
pub(in crate::transfer) fn leave_out_brought(
    totals: LoopTotals<'_>,
    file: &FileInfo,
    place: &Path,
    row: &TreeLeaf,
    files_done: &mut usize,
    bytes_done: &mut u64,
) -> FileVerdict {
    let verdict = FileVerdict::Skipped(NotLanded::LeftOut(LeftOut::BroughtBefore));
    note_clash_skip(totals.state, &file.path, place);
    record_file_done(
        &totals.with_row(row),
        &file.path,
        file.size,
        files_done,
        bytes_done,
        verdict,
    );
    verdict
}

/// A FOLDER on the way to `source`'s destination whose name the destination
/// refuses (`crate::name_rules::DestinationNames`): asks once, as a folder. A
/// Skip leaves the folder out whole (`skipped_subtrees` carries it, so the rest
/// of its files skip without asking) and counts this file as skipped; anything
/// else is the refusal. Nothing of the folder exists yet: the check runs before
/// any of its levels is made.
#[allow(
    clippy::too_many_arguments,
    reason = "The refused folder, the file that reached it, and the per-file accounting a skip updates."
)]
pub(super) fn skip_folder_if_refused(
    error: WriteOperationError,
    source_folder: &Path,
    dest_folder: &Path,
    source: &Path,
    write_weight: u64,
    ctx: &PerFileCtx<'_>,
    files_done: &mut usize,
    bytes_done: &mut u64,
    skipped_subtrees: &mut HashMap<PathBuf, NotLanded>,
) -> Result<FileVerdict, WriteOperationError> {
    // One that carries on past a failure asks nobody: the refusal goes on its list.
    if ctx.state.carry_on.is_on() {
        return Err(error);
    }
    let Some(reason) = refusal_reason(&error) else {
        return Err(error);
    };
    let item = RefusedItem {
        operation_id: ctx.operation_id,
        source_path: crate::wire_paths::engine_text(source_folder),
        dest_path: crate::wire_paths::engine_text(dest_folder),
        source_size: None,
        source_is_directory: true,
        reason,
    };
    match ask_blocking(ctx.state, ctx.events, &item) {
        RefusedNameAnswer::Skip => {
            skipped_subtrees.insert(dest_folder.to_path_buf(), NAME_REFUSED);
            record_file_done(
                ctx,
                source,
                write_weight,
                files_done,
                bytes_done,
                FileVerdict::Skipped(NAME_REFUSED),
            );
            Ok(FileVerdict::Skipped(NAME_REFUSED))
        }
        RefusedNameAnswer::Stop => Err(error),
        RefusedNameAnswer::Cancelled => Err(WriteOperationError::Cancelled {
            message: "Operation cancelled by user".into(),
        }),
    }
}

/// Where a landed file should be RECORDED when the write goes somewhere else
/// first.
///
/// A cross-FS move copies into `.cmdr-staging-<op_id>/` and renames the tree into
/// place only afterwards, so a journal row naming the write path names a
/// directory that is gone moments later: name search points into nothing, and a
/// reversal reads the item as already gone and counts a phantom success. The
/// caller hands over the two roots and the record points rebase.
///
/// Rebasing rather than taking a ready-made final path is deliberate: it keeps a
/// landing that DEVIATED inside `copy_single_item` (a conflict, a `dir_remap`
/// redirect) pointing at the matching final path.
///
/// It records where the file will live if nothing else moves it. Phase 3 of a
/// cross-FS move can still resolve a conflict at the real destination and land
/// the file elsewhere — that operation marks itself not-rollbackable, because no
/// row written here can be corrected after the fact.
#[derive(Clone, Copy)]
pub(in crate::transfer) struct JournalDestUnder<'a> {
    /// The root the bytes are written under (the staging directory).
    pub write_root: &'a Path,
    /// The root the file will live under once the caller renames it into place.
    pub final_root: &'a Path,
}

impl JournalDestUnder<'_> {
    /// The destination to record for a write that landed at `written`.
    fn rebase(&self, written: &Path) -> PathBuf {
        match written.strip_prefix(self.write_root) {
            // allowed-std-join: the local copy engine's native paths
            Ok(rel) => self.final_root.join(rel),
            // Can't happen (every write lands under `write_root`), and recording
            // the written path beats dropping the row.
            Err(_) => written.to_path_buf(),
        }
    }
}

/// The destination `record_local_leaf` should carry for a file that landed at
/// `written`: the rebased path when the caller staged the write, else the path
/// itself.
fn journal_dest(remap: Option<JournalDestUnder<'_>>, written: &Path) -> PathBuf {
    remap.map_or_else(|| written.to_path_buf(), |r| r.rebase(written))
}

/// Settles a leaf (a file, or a symlink carried as-is) that landed at
/// `actual_dest`: journals it, records it in the in-flight ledger, and counts it
/// done.
///
/// Call it only after the item's last write, so the landed node is what stays.
/// It snapshots that node so a reversal (the in-flight one, and an undo from
/// history) can tell it apart from anything that replaced it since: one `lstat`
/// on a path just written, shared by the journal row and the ledger entry. A
/// failed `lstat` leaves both without an identity, and the row on the source's date; it
/// never fails the op.
#[allow(
    clippy::too_many_arguments,
    reason = "The per-file copy's accounting state, passed through from `copy_single_item`"
)]
pub(super) fn settle_landed_leaf(
    ctx: &PerFileCtx<'_>,
    transaction: &mut CopyTransaction,
    journal_dest_under: Option<JournalDestUnder<'_>>,
    source: &Path,
    actual_dest: PathBuf,
    source_mtime: Option<i64>,
    overwrote: bool,
    write_weight: u64,
    files_done: &mut usize,
    bytes_done: &mut u64,
) {
    let landed_meta = fs::symlink_metadata(&actual_dest).ok();
    // What the undo's stat will answer, or it would leave the copy behind. The landed file's
    // OWN date, ❌ never the source's: FAT keeps even seconds, and a copied link is a new one.
    // And no size for a link, which a volume lists none for.
    let landed_mtime = landed_meta
        .as_ref()
        .and_then(crate::journal::mtime_secs)
        .or(source_mtime);
    let landed_size = match &landed_meta {
        Some(meta) if meta.is_symlink() => None,
        _ => Some(write_weight as i64),
    };
    crate::journal::record_local_leaf(
        ctx.state.scope(),
        cmdr_operation_log::types::EntryType::File,
        source,
        Some(&journal_dest(journal_dest_under, &actual_dest)),
        landed_size,
        landed_mtime,
        source_mtime,
        overwrote,
        cmdr_operation_log::types::ItemOutcome::Done,
        crate::journal_landed::landed_node(ctx.state.scope(), &actual_dest, landed_meta.as_ref()),
    );
    ctx.state.placed.note_from(source, &actual_dest);
    transaction.record_file(WrittenFile::local_stat(actual_dest, landed_meta.as_ref()));
    record_file_done(
        ctx,
        source,
        write_weight,
        files_done,
        bytes_done,
        FileVerdict::CarriedOut,
    );
}

/// Leaves out each link back up its own path the scan met: a counted skip, and a verdict of its own
/// for one the person picked, since nothing walks it.
pub(super) fn leave_loops_out(
    events: &dyn OperationEventSink,
    operation_id: &OperationId,
    state: &WriteOperationState,
    sources: &[PathBuf],
    scan: &ScanResult,
) {
    let loops = scan.note_loops_left_out(&state.skips);
    state.settle(NotLanded::because(SkipReason::LinkLoop).ending(0), loops);
    let picked: HashSet<&PathBuf> = sources.iter().collect();
    for link in scan.loops_left_out.iter().filter(|link| picked.contains(link)) {
        // The mount calls it a folder, and so did the selection.
        state.endings.source_left_out(true);
        events.emit_source_item_done(WriteSourceItemDoneEvent {
            operation_id: operation_id.to_string(),
            source_path: crate::wire_paths::engine_text(link),
            source_removed: false,
            outcome: SourceItemOutcome::Skipped,
            skip_reason: Some(SkipReason::LinkLoop),
        });
    }
}

/// Leaves out each folder the scan couldn't open ([`leave_out_unreadable`]): counted as one item, and with
/// a verdict of its own for a picked one no file of which was scanned, since nothing walks it.
pub(super) fn leave_unreadable_out(
    events: &dyn OperationEventSink,
    operation_id: &OperationId,
    state: &WriteOperationState,
    sources: &[PathBuf],
    scan: &ScanResult,
    landings: &Landings,
) -> Result<(), WriteOperationError> {
    if scan.unreadable.is_empty() {
        return Ok(());
    }
    leave_out_unreadable(state, &scan.unreadable, |folder| landings.of(folder))?;
    state.settle(NotLanded::FAILED.ending(0), scan.unreadable.len());
    for source in sources {
        let is_failed = scan.unreadable.iter().any(|folder| folder.path.starts_with(source));
        if !is_failed || scan.files.iter().any(|file| file.path.starts_with(source)) {
            continue;
        }
        if scan.unreadable.iter().any(|folder| folder.path == *source) {
            state.endings.source_left_out(true);
        }
        events.emit_source_item_done(WriteSourceItemDoneEvent {
            operation_id: operation_id.to_string(),
            source_path: crate::wire_paths::engine_text(source),
            source_removed: false,
            outcome: SourceItemOutcome::Failed,
            skip_reason: None,
        });
    }
    Ok(())
}

/// Close out the copy's ledger: journal the destination directories it created,
/// then commit so the `Drop` safety net doesn't remove what the user keeps.
///
/// The dir rows land AFTER the leaf files (which recorded themselves as they
/// landed), so a `seq DESC` reversal removes files before their dirs.
///
/// Every terminal path goes through here, not only the successful one: a
/// canceled copy KEEPS the directories it created, and without their rows a
/// reversal from history puts every file back and leaves the destination's empty
/// skeleton standing. A rollback that was part of the cancel removed some of them
/// again, and what it did goes onto these rows too, once the operation is
/// finalized (`journal::record_own_rollback`).
///
/// Only the finished copy drops a file that a folder took the place of; the stopped and
/// failing twins below keep it beside the folder. Once it's dropped, no undo can bring it
/// back, and no row says so: each names a file in the folder.
pub(super) fn commit_journaling_created_dirs(transaction: CopyTransaction, scope: &OpScope) {
    crate::journal::record_created_dirs(scope, &transaction.created_dirs);
    if transaction.holds_displaced() {
        crate::journal::note_not_rollbackable(scope, NotRollbackableReason::Overwrote);
    }
    transaction.commit();
}

/// The STOPPED terminal path's close-out (a Cancel that keeps what landed): the
/// same journaling, and the folder→file asides are kept the way a failure keeps
/// them. A stop halfway through a folder that's replacing one of the user's files
/// leaves that folder at the name with part of its subtree, so discarding the
/// aside would delete the user's only copy for a folder they stopped. A Rollback
/// ends here too: one the person stopped partway left the same half folder, and one
/// that ran whole may have met an original something else held. Returns
/// each fallback name for the cancellation event the user reads.
pub(super) fn stop_keeping_displaced_aside(
    transaction: CopyTransaction,
    state: &WriteOperationState,
    operation_id: &OperationId,
) -> Vec<RecoveredOriginal> {
    crate::journal::record_created_dirs(state.scope(), &transaction.created_dirs);
    let mut recovered = transaction.commit_keeping_displaced_aside();
    recovered.extend(take_kept_originals(state));
    for kept in &recovered {
        log::warn!(
            "copy_files_with_progress: op={} stopped, so the original at {} is kept at {}",
            operation_id,
            LogPrivate::path(&kept.path),
            LogPrivate::path(&kept.kept_at)
        );
    }
    recovered
}

/// The FAILING terminal path's close-out: same journaling, but the folder→file
/// asides are kept for the user instead of discarded, and whatever failed is
/// re-labelled so the dialog can name where each file went.
///
/// A failure keeps every file that landed, which includes a folder that took one
/// of the user's filenames with only part of its subtree in it
/// (`ledger::CopyTransaction::commit_keeping_displaced_aside`). Ordinary
/// failures displace nothing, and those get their own error back untouched.
pub(super) fn fail_keeping_displaced_aside(
    transaction: CopyTransaction,
    scope: &OpScope,
    operation_id: &OperationId,
    error: WriteOperationError,
) -> WriteOperationError {
    crate::journal::record_created_dirs(scope, &transaction.created_dirs);
    let recovered = transaction.commit_keeping_displaced_aside();
    if recovered.is_empty() {
        return error;
    }
    log::warn!(
        "copy_files_with_progress: op={} kept {} displaced original(s) under a ` (recovered)` name",
        operation_id,
        recovered.len()
    );
    WriteOperationError::OriginalsKeptAside {
        cause: Box::new(error),
        recovered,
    }
}
