//! Same-filesystem move: the `rename(2)` path.
//!
//! Each top-level source is renamed into the destination, so no bytes travel and
//! a directory arrives whole in one call. That shapes the rest: the status
//! counts ITEMS rather than leaves, the journal writes one rollback unit per
//! top-level item (one rename-back reverses a whole subtree), and a cancel
//! reverses the recorded renames synchronously.
//!
//! The cross-filesystem engine is `move_op::cross_fs`; the dispatcher that picks
//! between them, and the conflict-landing and directory-merge helpers both
//! engines share, live in `move_op` itself.

use cmdr_fs::disk as fs;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::super::super::ledger::WrittenFile;
use super::{MoveSource, MoveTransaction, merge_move_directory, move_resolved_into_place, rename_onto_free_name};

use crate::conflict::{ApplyToAll, IncomingItem, note_clash_skip, resolve_conflict};
use crate::durability::flush_touched_directories;
use crate::error_classification::IoResultExt;
use crate::event_sinks::OperationEventSink;
use crate::locked_sources::{LockedScan, plan_locked_local};
use crate::state::{OperationIntent, WindDown, WriteOperationState};
use crate::transfer_tree::{TreeLanding, TreeOrder, from_sources};
use crate::types::{
    CancelRollback, SourceItemOutcome, TopLevelSkipped, WriteCancelledEvent, WriteCompleteEvent, WriteOperationConfig,
    WriteOperationError, WriteOperationPhase, WriteOperationType, WriteProgressEvent, WriteSourceItemDoneEvent,
};
use crate::validation::{is_real_directory, path_exists_or_is_symlink};
use crate::{journal, journal_search};
use cmdr_operation_log::types::NotRollbackableReason;

/// `already_in_place` counts the top-level sources the caller dropped as already
/// living at the destination. They wrote nothing, but the user asked for them,
/// so they belong in the completion tally.
#[allow(
    clippy::too_many_arguments,
    reason = "the start's clock beside the engine's own inputs; a struct would only shuffle them"
)]
pub(super) fn move_with_rename(
    mut clock: crate::StartClock,
    events: &dyn OperationEventSink,
    operation_id: &str,
    state: &Arc<WriteOperationState>,
    // As the pre-flight read them, none already in place (`move_gathered`).
    moving: &[MoveSource],
    destination: &Path,
    config: &WriteOperationConfig,
    already_in_place: usize,
) -> Result<(), WriteOperationError> {
    // A picked link its mount gives away: a rename there takes what it leads to.
    let picked = moving.iter().map(|source| source.entry.path.as_path());
    crate::share_links::refuse_links_given_away_on_disk(state, picked)?;
    let mut files_done = 0;
    let mut files_skipped = 0usize;
    // The TOP-LEVEL half of that count, for the summary's phrase. A merge's
    // nested skips land in `files_skipped` only, unless every child stayed: a
    // folder that took one along isn't a skipped selection item.
    let mut top_level_skipped = TopLevelSkipped { files: 0, folders: 0 };
    let mut apply_to_all_resolution = ApplyToAll::default();
    let mut move_tx = MoveTransaction::new();
    // An agent's rename carries every folder whole, so it walks them first and refuses on a
    // protected entry, before anything moves (`crate::carried_protected`).
    if let Some((protected, agreed)) = state.rename_must_not_carry() {
        let sources: Vec<PathBuf> = moving.iter().map(|source| source.entry.path.clone()).collect();
        let cancelled = || state.intent().is_cancelled();
        let walking = crate::carried_protected::Walking::Against(agreed);
        let carried =
            crate::carried_protected::carried_local(protected, walking, &sources, Some(destination), &cancelled)?;
        if let Some(carried) = carried.into_iter().next() {
            return Err(carried.refusal());
        }
        clock.lap("the walk for protected entries");
    }
    // What a merge that couldn't take its whole folder did move, beyond the one item each counts as:
    // that folder isn't moved, so its items are what the completion says.
    let mut from_kept_folders = 0usize;
    let mut kept_folders = 0usize;
    // Asked before the first rename: what `rename(2)` would refuse, and whether
    // the person wants it unlocked for the move (`locked_sources.rs`).
    let Some(locked) = plan_locked_local(
        events,
        operation_id,
        WriteOperationType::Move,
        state,
        LockedScan::of_rename_sources(
            moving.iter().map(|source| (&source.entry, source.lock)),
            destination,
            &config.leaves,
        ),
    ) else {
        return Err(WriteOperationError::Cancelled {
            message: "Operation cancelled by user".into(),
        });
    };
    clock.lap("the Locked check");
    // A same-FS move is journaled and reversed at TOP-LEVEL granularity (one
    // rename-back takes a whole subtree), so its status counts ITEMS, not leaves.
    // There's no scan to seed it from and the renames are instant, so the totals
    // are known up front. Without this the status row stays at zeros, the queue
    // row shows no progress, and — because `finalize_op` reads its header
    // aggregates from this cache — a finished move journals `items_done = 0`,
    // which then seeds the inverse operation's `item_count` with a zero.
    let total_items = moving.len() + already_in_place;
    let sources: Vec<PathBuf> = moving.iter().map(|source| source.entry.path.clone()).collect();
    // The tree is the items themselves, the same unit the status counts: a
    // rename takes a folder whole and walks nothing (`from_sources`). Each item's
    // kind comes off its pre-flight read.
    let folders: HashSet<&Path> = moving
        .iter()
        .filter(|source| source.entry.is_real_directory())
        .map(|source| source.entry.path.as_path())
        .collect();
    state.transfer_tree.install(
        from_sources(
            &sources,
            |source: &Path| folders.contains(source),
            &TreeOrder::active(state.scope().host()),
        ),
        TreeLanding::under_native(destination, &config.leaves),
    );
    clock.lap("the transfer tree");
    let tree = state.transfer_tree.reporter();
    state.scope().status().update(
        operation_id,
        WriteOperationPhase::Copying,
        None,
        already_in_place,
        total_items,
        0,
        0,
    );

    let mut last_progress = crate::rt::now();
    let result: Result<(), WriteOperationError> = (|| {
        for source in &sources {
            // The cooperative boundary, between items. This is the whole pause
            // story for a rename engine: a `rename(2)` is one syscall, so the
            // item boundary is the only place to park.
            if state.stop_or_park_sync() {
                return Err(WriteOperationError::Cancelled {
                    message: "Operation cancelled by user".into(),
                });
            }

            let file_name = source.file_name().ok_or_else(|| WriteOperationError::IoError {
                path: crate::wire_paths::engine_text(source),
                message: "Invalid source path".into(),
            })?;
            let leaf = config.leaves.chosen_for(source).unwrap_or(file_name);
            // allowed-std-join: the local move engine's native paths
            let dest_path = destination.join(leaf);

            // Locked, and the person said to leave it (or the system locked it):
            // it stays exactly where it is, the way a Skip on a clash leaves it.
            if locked.skips(source) {
                tree.skip_whole(tree.native_source(source));
                files_skipped += 1;
                if is_real_directory(source) {
                    top_level_skipped.folders += 1;
                } else {
                    top_level_skipped.files += 1;
                }
                events.emit_source_item_done(WriteSourceItemDoneEvent {
                    operation_id: operation_id.to_string(),
                    source_path: crate::wire_paths::engine_text(source),
                    source_removed: false,
                    outcome: SourceItemOutcome::Skipped,
                    skip_reason: None,
                });
                continue;
            }

            // Snapshot the source (kind + mtime) BEFORE the rename for the
            // journal's top-level `rollback_unit` row; `item_overwrote` records
            // whether we replaced an existing dest (⇒ not rollbackable).
            let source_meta = fs::symlink_metadata(source).ok();
            let source_is_dir = source_meta.as_ref().map(|m| m.is_dir()).unwrap_or(false);
            let source_mtime = source_meta.as_ref().and_then(journal::mtime_secs);
            // No size for a link: a volume lists none, so an undo would read one as a change. Its
            // date and its node still say that it's this link.
            let source_size = source_meta.as_ref().filter(|m| !m.is_symlink()).map(|m| m.len() as i64);
            let mut item_overwrote = false;
            // Where the item ends up, which is `dest_path` unless a conflict sends
            // it aside to a fresh `name (N)`. The journal records THIS, not the
            // name that was taken: a row naming the pre-existing file aims the
            // reversal at a file this operation never touched, and a duplicate
            // (same size, same mtime) passes the snapshot recheck.
            let mut landed_path = dest_path.clone();
            // Whether the source's own node is what sits at `landed_path` once this
            // item is done. A rename carries the node across, so the source's `lstat`
            // above names it; a merge leaves the destination's folder there instead.
            let mut source_node_landed = true;

            // Enumerate the subtree's `search_only` leaves from the drive index
            // BEFORE the rename — the reconciler prunes the moved subtree on its
            // FSEvent, so a later read would miss them (search-leaf enumeration). Persisted only after
            // this item's move succeeds (below the top-level row).
            let buffered_leaves = if source_is_dir {
                Some(journal_search::enumerate_subtree_for_search(
                    state.scope().host().index(),
                    "root",
                    source,
                    journal_search::SEARCH_LEAF_CAP,
                ))
            } else {
                None
            };

            // The rename goes FIRST, with no probe of the destination: it refuses an
            // occupied name in the same syscall (`rename_onto_free_name`), so the
            // common case, a free name, costs no `lstat` of `dest_path` (at 200,000
            // items that probe was ~4% of the loop, #1968). A refusal with something
            // at `dest_path` is a clash, settled below exactly as a probe that found
            // it would have; any other refusal fails the item, as it always did. An
            // occupant that appears between a probe and the rename now meets the
            // clash prompt instead of failing the operation.
            state.scope().host().announce(source);
            let free_landing = state.scope().host().announce(&dest_path);
            let unlocked = locked.unlock(source);
            let clashed = match rename_onto_free_name(source, free_landing) {
                Ok(()) => {
                    state.placed.note(&dest_path);
                    unlocked.landed_at(&dest_path);
                    move_tx.record(
                        source.clone(),
                        WrittenFile::local_stat(dest_path.clone(), source_meta.as_ref()),
                    );
                    false
                }
                // Back on where it was: the clash branch unlocks it again for its own act.
                Err(_) if path_exists_or_is_symlink(&dest_path) => {
                    drop(unlocked);
                    true
                }
                // A locked source is the one refusal `rename(2)`'s errno can't side on its own.
                Err(e) => {
                    return Err(e).with_path(source).map_err(|e| e.sided_by_locked_source(source));
                }
            };

            // When both source and dest are real directories, merge recursively
            // instead of replacing (which would destroy dest-only files). A
            // symlink on either side is a leaf and takes the conflict branch.
            // `source_is_dir` is this item's fresh `lstat`, the one the ledger keeps.
            // The second look is for a share the OS mounted, where that `lstat` calls a link a folder.
            let merges = clashed && source_is_dir && is_real_directory(source) && is_real_directory(&dest_path);
            if merges && state.skips_folder_merges() {
                // An agent's move leaves the folder where it is: a merge would end the undo
                // (`DirectoryMerge`), and nothing has moved yet to take back. Skipped as the
                // clash it is, so the outcome names it with the folder that stayed.
                note_clash_skip(state, source, &dest_path);
                tree.skip_whole(tree.native_source(source));
                files_skipped += 1;
                top_level_skipped.folders += 1;
                continue;
            } else if merges {
                // Same-FS merge operates on the original tree directly, so a
                // skipped child just leaves the source non-empty; no skip-set
                // bookkeeping is needed (there's no later source-delete phase).
                let (steps_before, skipped_before) = (move_tx.steps.len(), files_skipped);
                let out_of_reach_before = state.out_of_reach_count();
                let merged = merge_move_directory(
                    source,
                    &dest_path,
                    config,
                    events,
                    operation_id,
                    state,
                    &mut apply_to_all_resolution,
                    &mut move_tx,
                    &mut files_skipped,
                    &mut None,
                    None,
                    &locked,
                );
                // A merge that stopped partway moved children no row names, so the history has to
                // say that it can't bring them back. One that moved nothing has nothing to say.
                if merged.is_err() && move_tx.steps.len() > steps_before {
                    journal::note_not_rollbackable(state.scope(), NotRollbackableReason::DirectoryMerge);
                }
                merged?;
                let out_of_reach = state.out_of_reach_count() > out_of_reach_before;
                // Every child stayed, so the folder moved nothing: it's skipped, like one refused whole.
                if move_tx.steps.len() == steps_before && (files_skipped > skipped_before || out_of_reach) {
                    tree.skip_whole(tree.native_source(source));
                    // One kept over an item out of reach is `OutOfReach::folders_kept`'s to count.
                    top_level_skipped.folders += usize::from(!out_of_reach);
                    events.emit_source_item_done(WriteSourceItemDoneEvent {
                        operation_id: operation_id.to_string(),
                        source_path: crate::wire_paths::engine_text(source),
                        source_removed: false,
                        outcome: SourceItemOutcome::Skipped,
                        skip_reason: None,
                    });
                    continue;
                }
                if out_of_reach {
                    kept_folders += 1;
                    from_kept_folders += move_tx.renamed_since(steps_before);
                }
                // The one row this item journals names the PRE-EXISTING
                // destination folder, which also holds files this operation never
                // touched — renaming it back would carry them off to the source.
                // The disqualifying condition is "merged", not "overwrote
                // something": a merge that overwrote nothing has the same row and
                // the same failure. Per-child rows would make it reversible;
                // `crates/cmdr-operation-log/DETAILS.md` § "Why a directory merge isn't
                // reversible" holds that decision.
                journal::note_not_rollbackable(state.scope(), NotRollbackableReason::DirectoryMerge);
                source_node_landed = false;
            } else if clashed {
                // File-to-file (or type mismatch) conflict
                match resolve_conflict(
                    source,
                    &dest_path,
                    IncomingItem::of_local_source(source),
                    config,
                    events,
                    operation_id,
                    state,
                    &mut apply_to_all_resolution,
                )? {
                    Some(resolved) => {
                        // Register both halves with the downloads watcher's
                        // ignore set: destination so rename-arrival is
                        // suppressed, source so a Cmdr move OUT of Downloads
                        // is also suppressed. No-ops outside ~/Downloads.
                        state.scope().host().announce(source);
                        let landing = state.scope().host().announce(&resolved.path);
                        // Landing on the original dest name replaced a pre-existing
                        // file; a rename-aside (different name) did not.
                        item_overwrote = resolved.path == dest_path;
                        landed_path = resolved.path.clone();
                        let unlocked = locked.unlock(source);
                        move_resolved_into_place(
                            state,
                            source,
                            &dest_path,
                            landing,
                            resolved.holds_placeholder,
                            source_meta.as_ref(),
                            &mut move_tx,
                        )?;
                        unlocked.landed_at(&landed_path);
                    }
                    None => {
                        // Skip this file
                        tree.skip_whole(tree.native_source(source));
                        files_skipped += 1;
                        if source_is_dir {
                            top_level_skipped.folders += 1;
                        } else {
                            top_level_skipped.files += 1;
                        }
                        continue;
                    }
                }
            }

            // Journal the top-level moved item as the rollback unit: one
            // rename-back reverses the whole subtree. The
            // subtree's `search_only` leaves are enumerated from the drive index
            // (search-leaf enumeration).
            let entry_type = if source_is_dir {
                cmdr_operation_log::types::EntryType::Dir
            } else {
                cmdr_operation_log::types::EntryType::File
            };
            journal::record_local_leaf(
                state.scope(),
                entry_type,
                source,
                Some(&landed_path),
                source_size,
                source_mtime,
                None,
                item_overwrote,
                cmdr_operation_log::types::ItemOutcome::Done,
                source_node_landed
                    .then(|| crate::journal_landed::landed_node(state.scope(), &landed_path, source_meta.as_ref()))
                    .flatten(),
            );

            // Persist the buffered `search_only` leaves now that the move
            // succeeded; their dest is rebased onto the moved-to path.
            if let Some(buffered) = &buffered_leaves {
                journal_search::persist_and_note(
                    state.scope(),
                    state.scope().local_ids_for(source, Some(&landed_path)).0,
                    source,
                    state.scope().local_ids_for(source, Some(&landed_path)).1,
                    Some(&landed_path),
                    buffered,
                );
            }

            files_done += 1;
            tree.complete_whole(tree.native_source(source));
            state.scope().status().update(
                operation_id,
                WriteOperationPhase::Copying,
                Some(file_name.to_string_lossy().into_owned()),
                files_done + already_in_place,
                total_items,
                0,
                0,
            );
            // The dialog's count, on the progress interval: 200,000 renames take a while too.
            if crate::rt::since(last_progress) >= state.progress_interval {
                state.emit_progress_via_sink(
                    events,
                    WriteProgressEvent::new(
                        operation_id.to_string(),
                        WriteOperationType::Move,
                        WriteOperationPhase::Copying,
                        Some(file_name.to_string_lossy().into_owned()),
                        files_done + already_in_place,
                        total_items,
                        0,
                        0,
                    ),
                );
                last_progress = crate::rt::now();
            }

            events.emit_source_item_done(WriteSourceItemDoneEvent {
                operation_id: operation_id.to_string(),
                source_path: crate::wire_paths::engine_text(source),
                // A rename took the whole item, so its source is gone. Only a
                // directory MERGE whose children were partly skipped leaves the
                // source dir standing, so only a merge asks the disk (an `lstat`
                // per item was ~2.5% of a 200,000-item loop, #1968).
                source_removed: source_node_landed || !path_exists_or_is_symlink(source),
                outcome: SourceItemOutcome::Done,
                skip_reason: None,
            });
        }
        Ok(())
    })();
    clock.lap("the renames");

    // A move back is instant and reports nothing, except while an item is in use: then it
    // says which one, from the count the renames stopped at.
    let put_back = |move_tx: &mut MoveTransaction, files_done: usize| {
        let wind_down = WindDown::of(state);
        let stands = || {
            WriteProgressEvent::new(
                operation_id.to_string(),
                WriteOperationType::Move,
                WriteOperationPhase::RollingBack,
                None,
                files_done + already_in_place,
                total_items,
                0,
                0,
            )
        };
        let mut tally = move_tx.rollback(&wind_down, |in_use| {
            wind_down.report_waiting(events, in_use, Some(stands()));
        });
        journal::record_own_rollback(state.scope(), tally.outcome(), tally.take_decided());
        tally.into_cancel_rollback()
    };

    // Handle cancellation: emit write-cancelled so the frontend can close the dialog.
    // The outer start_write_operation wrapper treats Cancelled as "already handled",
    // so we must emit the event here.
    if let Err(WriteOperationError::Cancelled { .. }) = &result {
        let rollback = match state.intent().load() {
            OperationIntent::RollingBack => put_back(&mut move_tx, files_done),
            _ => CancelRollback::none(),
        };

        events.emit_cancelled(WriteCancelledEvent {
            operation_id: operation_id.to_string(),
            operation_type: WriteOperationType::Move,
            files_processed: files_done,
            rollback,
        });
        return result;
    }

    result?;

    // The loop drained, but the user may have clicked Rollback between the last
    // item's `is_cancelled` check and the loop's exit — a rename takes a whole
    // subtree in one call, so on a small move the entire loop fits inside that
    // window. Read the intent once more before reporting anything: without this
    // the operation goes on to flush and emit `write-complete`, and the person
    // who asked for "put it back" is told "everything's where you sent it"
    // instead. `copy/mod.rs`'s `PostLoopIntent::Completed` arm is the same guard
    // on the copy side; the reversal itself is `MoveTransaction::rollback`,
    // which rechecks each item and never overwrites an occupied source.
    if state.intent().load() == OperationIntent::RollingBack {
        log::info!(
            "move_with_rename: rollback requested after loop completion op={}, {} items",
            operation_id,
            move_tx.renamed_items().count()
        );
        let rollback = put_back(&mut move_tx, files_done);
        events.emit_cancelled(WriteCancelledEvent {
            operation_id: operation_id.to_string(),
            operation_type: WriteOperationType::Move,
            files_processed: files_done,
            rollback,
        });
        // Cancelled, like the in-loop arm above: the wrapper reads it as
        // "already emitted its terminal event", and journals the op as canceled
        // rather than done — which is what a reversed move is.
        return Err(WriteOperationError::Cancelled {
            message: "Operation cancelled by user".into(),
        });
    }

    // Durability: a same-FS rename moves directory ENTRIES, so the directories
    // on both sides of each rename are exactly what needs flushing — the moved
    // files' data blocks and inodes were already durable before the move, and
    // syncing them would cost an `fcntl(F_FULLFSYNC)` per file on macOS (a
    // device-level barrier) for a write that never happened.
    // `flush_touched_directories` emits the `Flushing` event too, so the FE
    // shows "Writing the last piece…" for both move kinds.
    let touched_dirs = move_tx.touched_directories();
    flush_touched_directories(
        events,
        operation_id,
        WriteOperationType::Move,
        state,
        files_done,
        files_done,
        0,
        0,
        &touched_dirs,
    );

    // Emit completion (instant, no progress needed)
    // On both sides, like every skip: a name taken out of reach is in `files_skipped` already.
    let unreached = state.unreached_as_skipped();
    events.emit_complete(WriteCompleteEvent {
        operation_id: operation_id.to_string(),
        operation_type: WriteOperationType::Move,
        files_processed: files_done + already_in_place + from_kept_folders - kept_folders + files_skipped + unreached,
        files_skipped: files_skipped + unreached,
        bytes_processed: 0, // Rename doesn't track bytes
        appeared_during_move: None,
        top_level_skipped: Some(top_level_skipped),
        refused: None,
        may_be_deleted: None,
        metadata_left_behind: None,
        durability_unconfirmed: None,
        locked_kept: locked.kept(),
        already_gone: None,
        attribute_skips: None,
        left_out: None,
        skip_reasons: state.skip_counts.take_reasons(),
        out_of_reach: state.out_of_reach(sources.iter().map(|source| crate::wire_paths::engine_text(source))),
        asked_about_archive: None,
        kept_aside: Vec::new(),
        unlisted_in_archive: 0,
    });

    Ok(())
}
