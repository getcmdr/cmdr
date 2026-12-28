//! One item of a same-volume move, once its clash is settled: the rename, or the merge of a
//! folder into the one already there, then its journal rows and its verdict. The move around it
//! (the guards, the hand-off to the copy engine, the clash resolver) is `move_same.rs`'s.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use super::super::super::conflict::ApplyToAll;
use super::super::super::endings::{ItemEnding, NotLanded, Stayed};
use super::super::super::event_sinks::OperationEventSink;
use super::super::super::journal;
use super::super::super::state::WriteOperationState;
use super::super::super::types::{VolumeCopyConfig, WriteOperationError};
use super::super::transfer_driver::{SourceLeaves, SourceVerdict, TransferOutcome, emit_source_outcome};
use super::super::volume_outage::OutageFailure;
use super::cut_off_rename::{moved_source_is_a_folder, name_an_item_already_moved, rename_riding_out_drops};
use super::displaced_destination::DisplacedDestination;
use super::failed_item::{Ends, Failed};
use super::one_step_replace::{FileReplaced, replace_file};
use super::preflight::{SourceHint, entry_kind_through_outages};
use super::rename_merge::{RenameMergeCtx, rename_merge_directory};
use super::transfer_error::PathRole;
use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::{EntryKind, Volume, VolumeError, VolumeId};
use cmdr_operation_log::types::{NotRollbackableReason, OperationId};

/// One item's rename landed: its row is done, and its verdict says whether the
/// source is gone. The caller answers that: a plain rename that returned `Ok`
/// took the item, and a rename-merge asks the volume, because it leaves the
/// source folder standing around any child it skipped (❌ never a probe per
/// plain rename: on an object store it's a billed request).
fn landed_whole(
    state: &WriteOperationState,
    events: &dyn OperationEventSink,
    operation_id: &OperationId,
    source: &AppPath,
    source_removed: bool,
) {
    landed_with(
        state,
        events,
        operation_id,
        source,
        source_removed,
        (1, SourceVerdict::Done),
    );
}

/// [`landed_whole`] for one that counts as `items`, and ended as `verdict`.
fn landed_with(
    state: &WriteOperationState,
    events: &dyn OperationEventSink,
    operation_id: &OperationId,
    source: &AppPath,
    source_removed: bool,
    (items, verdict): (usize, SourceVerdict),
) {
    let tree = state.transfer_tree.reporter();
    tree.complete_whole(tree.source(source));
    landed(state, items);
    emit_source_outcome(events, operation_id, source, verdict, source_removed);
}

/// Records `items` picked items as where they were asked to go. A rename moves no bytes.
fn landed(state: &WriteOperationState, items: usize) {
    let stayed = Stayed::Nothing;
    state.settle(ItemEnding::Landed { bytes: 0, stayed }, items);
}

/// The date of a moved link, for its row: a listing gives it no size, so nothing else there says
/// it's still the link that moved. `None` for anything else, and on a server whose stat answers for
/// what a link leads to.
async fn moved_link_date(volume: &dyn Volume, link: &AppPath) -> Option<i64> {
    let entry = volume.get_metadata(link).await.ok().filter(|entry| entry.is_symlink)?;
    entry.modified_at.and_then(|secs| i64::try_from(secs).ok())
}

/// Journal one moved top-level item of a same-volume move: the `rollback_unit`
/// row (one rename-back reverses the whole subtree) plus the buffered `search_only`
/// leaves. `overwrote` is the OR of the top-level file→file overwrite (recorded in
/// `overwritten_sources` by the resolver) and any deep-merge overwrite (via
/// `merge_overwrote`) — either makes the move `not_rollbackable`. No-ops without a
/// journal target.
#[allow(clippy::too_many_arguments, reason = "the fields of one journaled moved item")]
fn journal_same_volume_moved_item(
    scope: &crate::scope::OpScope,
    journal_volumes: Option<&(VolumeId, VolumeId)>,
    overwritten_sources: &std::sync::Mutex<HashSet<AppPathBuf>>,
    merge_overwrote: &std::sync::atomic::AtomicBool,
    entry_type: cmdr_operation_log::types::EntryType,
    source: &AppPath,
    dest: &AppPath,
    (size, date): (Option<i64>, Option<i64>),
    buffered: Option<&super::super::super::journal_search::BufferedLeaves>,
) {
    let Some((src_vol, dst_vol)) = journal_volumes else {
        return;
    };
    let overwrote = merge_overwrote.load(std::sync::atomic::Ordering::Relaxed)
        || overwritten_sources.lock_ignore_poison().contains(source);
    // Split by the app path, so a POSIX server's `a\b.txt` journals as the one name it
    // is on Windows too (#1381).
    journal::record_volume_leaf(
        scope,
        entry_type,
        src_vol,
        source,
        Some((dst_vol, dest)),
        size,
        date,
        overwrote,
        cmdr_operation_log::types::ItemOutcome::Done,
    );
    if let Some(buf) = buffered {
        super::super::super::journal_search::persist_and_note_at(scope, src_vol, source, dst_vol, Some(dest), buf);
    }
}

/// What one item's move reads and records into: the item itself, and the cells it shares with
/// the clash resolver that ran before it and with the items after it.
pub(super) struct SameVolumeItem {
    pub(super) volume: Arc<dyn Volume>,
    pub(super) source_hints: Arc<HashMap<AppPathBuf, SourceHint>>,
    pub(super) state: Arc<WriteOperationState>,
    pub(super) events: Arc<dyn OperationEventSink>,
    pub(super) apply_to_all: Arc<std::sync::Mutex<ApplyToAll>>,
    pub(super) config: VolumeCopyConfig,
    pub(super) operation_id: OperationId,
    pub(super) journal_volumes: Option<(VolumeId, VolumeId)>,
    /// The sources whose clash the resolver answered by replacing what was there.
    pub(super) overwritten_sources: Arc<std::sync::Mutex<HashSet<AppPathBuf>>>,
    /// What the resolver renamed aside, by source, waiting for the rename that replaces it.
    pub(super) displaced_dests: Arc<std::sync::Mutex<BTreeMap<AppPathBuf, DisplacedDestination>>>,
    /// The sources that replace a file, which this does whole (`one_step_replace.rs`).
    pub(super) replacing_files: Arc<std::sync::Mutex<HashSet<AppPathBuf>>>,
    pub(super) source_app: AppPathBuf,
    pub(super) dest_item_app: AppPathBuf,
    pub(super) dest_name_refused: bool,
}

/// Moves one item by rename, a folder that meets a folder by merging into it. The driver calls it
/// once per source, after the clash resolver.
///
/// One that fails whole stays where it is, listed, when the move carries on past a failure
/// (`failed_item.rs`). ❗ A merge that stopped partway isn't one: what it moved, moved.
pub(super) async fn move_same_volume_item(item: SameVolumeItem) -> Result<TransferOutcome, WriteOperationError> {
    let state = Arc::clone(&item.state);
    let volume = Arc::clone(&item.volume);
    let (source, dest) = (item.source_app.clone(), item.dest_item_app.clone());
    let hint = item.source_hints.get(&source).copied();
    let replaces = item.overwritten_sources.lock_ignore_poison().contains(&source);
    let seen = Seen::default();
    let error = match move_or_fail(item, &seen).await {
        Err(error) if !seen.moved_some.load(std::sync::atomic::Ordering::Relaxed) => error,
        moved => return moved,
    };
    let ends = Ends {
        state: &state,
        source: &volume,
        destination: &volume,
    };
    let failed = Failed {
        source: &source,
        dest: &dest,
        is_folder: ends.is_a_folder(&source, seen.is_folder.get().copied()).await,
        // The unit of a rename is the item, whatever it holds.
        files: 1,
        is_uncounted: true,
        replaces,
    };
    if ends.leaves_out_as(failed, &error).await {
        return Ok(TransferOutcome::Skipped {
            leaves: SourceHint::leaves_of(hint),
            why: NotLanded::FAILED,
        });
    }
    Err(error)
}

/// What [`move_or_fail`] had seen of its item by the time it failed.
// DEFAULT-OK: it hasn't looked yet, and nothing has moved.
#[derive(Default)]
struct Seen {
    /// Something in a folder it merged had moved.
    moved_some: std::sync::atomic::AtomicBool,
    /// Whether the item is a folder, once it knew.
    is_folder: std::sync::OnceLock<bool>,
}

async fn move_or_fail(item: SameVolumeItem, seen: &Seen) -> Result<TransferOutcome, WriteOperationError> {
    let SameVolumeItem {
        volume,
        source_hints,
        state,
        events,
        apply_to_all,
        config,
        operation_id,
        journal_volumes,
        overwritten_sources,
        displaced_dests,
        replacing_files,
        source_app,
        dest_item_app,
        dest_name_refused,
    } = item;
    if dest_name_refused {
        return Err(super::refused_item::name_refused_at(&dest_item_app).into_write_error());
    }
    // Source type from the top-level hint; falls back to the
    // volume's `entry_kind` only when no hint reached us (a
    // source missing from its parent listing). A rename moves zero
    // bytes, so the byte axis stays at 0 throughout — no size
    // lookup needed. ❌ Not `.unwrap_or(false)`: a guessed `false`
    // sends a folder-onto-folder collision through
    // `resolve_volume_conflict` instead of `rename_merge_directory`
    // and mislabels the journal row's entry type. And ❌ not
    // `resolve_source_is_directory` either: its probe follows a
    // link on some backends, and a link here moves as the link.
    let hint = source_hints.get(&source_app).copied();
    let source_is_dir = moved_source_is_a_folder(&state, &volume, &source_app, &dest_item_app, hint).await?;
    // allowed-discarded-outcome: this is the one place that says it.
    let _ = seen.is_folder.set(source_is_dir);

    // Operation-log: a same-volume move is a same-FS-style move, so
    // the top-level item is the `rollback_unit` row and the subtree's
    // descendants are `search_only` leaves. Enumerate them from the
    // drive index BEFORE the rename (the reconciler prunes the moved
    // subtree on its FSEvent); persist only after the item succeeds.
    // A volume with no index downgrades to `index_absent`. `None`
    // journal target (tests) skips all of this.
    let entry_type = if source_is_dir {
        cmdr_operation_log::types::EntryType::Dir
    } else {
        cmdr_operation_log::types::EntryType::File
    };
    let row_size = hint.and_then(|h| h.size).and_then(|size| i64::try_from(size).ok());
    let buffered_leaves = journal_volumes.as_ref().filter(|_| source_is_dir).map(|(src_vol, _)| {
        super::super::super::journal_search::enumerate_subtree_for_search_at(
            state.scope().host().index(),
            src_vol,
            &source_app,
            super::super::super::journal_search::SEARCH_LEAF_CAP,
        )
    });
    // Deep-merge overwrites cross to this record point through the
    // merge ctx's flag; a top-level file→file overwrite through the
    // resolver's `overwritten_sources` set.
    let merge_overwrote = std::sync::atomic::AtomicBool::new(false);

    // Dir-vs-dir collision: the resolver short-circuited to a
    // merge (no prompt for the folder), handing back the existing
    // dest dir as the target. A flat `rename` would fail
    // `AlreadyExists`, so walk the source level by level and
    // rename each child into the merged destination instead.
    // Files / cross-type clashes inside follow the file policy.
    // Same rule for the destination: the guard on the whole
    // rename-merge branch can't be decided on a guess either.
    // "It isn't there" IS an answer (no collision, so a plain
    // rename); anything else fails the item. A LINK at the
    // destination is a leaf like any other, ❌ never merged
    // through: the files would land in its target.
    let dest_item_is_dir =
        match entry_kind_through_outages(&state, &volume, &dest_item_app, PathRole::Destination).await {
            Ok(kind) => kind == EntryKind::Directory,
            Err(e) if matches!(e.volume_error(), VolumeError::NotFound(_)) => false,
            Err(e) => return Err(e.into_write_error()),
        };
    if source_is_dir && dest_item_is_dir && state.skips_folder_merges() {
        // An agent's move leaves the folder where it is: the merge below
        // would end the undo (`DirectoryMerge`), and the resolver can't have
        // seen a folder born after its look. Skipped as the clash it is.
        super::conflict::note_folder_clash_skip(&state, &source_app);
        return Ok(TransferOutcome::Skipped {
            leaves: SourceLeaves::scanned(true, 1, 0),
            why: NotLanded::ALREADY_THERE,
        });
    }
    if source_is_dir && dest_item_is_dir {
        let moved_any = std::sync::atomic::AtomicBool::new(false);
        let renamed = std::sync::atomic::AtomicUsize::new(0);
        let left_any = std::sync::atomic::AtomicBool::new(false);
        let failed_any = std::sync::atomic::AtomicBool::new(false);
        let merge_ctx = RenameMergeCtx {
            volume: &volume,
            events: &*events,
            operation_id: &operation_id,
            config: &config,
            state: &state,
            apply_to_all: &apply_to_all,
            overwrote: &merge_overwrote,
            moved_any: &moved_any,
            renamed: &renamed,
            left_any: &left_any,
            failed_any: &failed_any,
        };
        // Register both halves of every deep child rename with
        // the downloads watcher's ignore set. No-ops on
        // non-local volumes.
        let note = |from: &AppPath, to: &AppPath| {
            state.scope().host().announce_app_on(&*volume, from);
            state.scope().host().announce_app_on(&*volume, to);
        };
        let explained_before = state.endings.left_for_a_reason();
        let merged = rename_merge_directory(&merge_ctx, &source_app, &dest_item_app, &note).await;
        // One that stopped partway moved children no row names. As the local
        // twin in `move_op/same_fs.rs`.
        if merged.is_err() && moved_any.load(std::sync::atomic::Ordering::Relaxed) {
            journal::note_not_rollbackable(state.scope(), NotRollbackableReason::DirectoryMerge);
            seen.moved_some.store(true, std::sync::atomic::Ordering::Relaxed);
            let renamed = renamed.load(std::sync::atomic::Ordering::Relaxed);
            state.endings.merge_broke_off(renamed);
        }
        merged?;
        // Every child stayed, so the folder moved nothing: it's skipped, like one
        // refused whole. The merge counted each child.
        if left_any.load(std::sync::atomic::Ordering::Relaxed) && !moved_any.load(std::sync::atomic::Ordering::Relaxed)
        {
            let tree = state.transfer_tree.reporter();
            tree.skip_whole(tree.source(&source_app));
            state.endings.source_left_out(true);
            let verdict = match failed_any.load(std::sync::atomic::Ordering::Relaxed) {
                true => SourceVerdict::Failed,
                false => SourceVerdict::Skipped(None),
            };
            emit_source_outcome(&*events, &operation_id, &source_app, verdict, false);
            return Ok(TransferOutcome::Transferred { bytes: 0 });
        }
        // The row below names the PRE-EXISTING destination folder,
        // which also holds files this operation never touched, so
        // renaming it back would carry them off to the source. The
        // disqualifying condition is "merged", not "overwrote
        // something" — a merge that overwrote nothing fails the
        // same way. Mirrors the local path in `move_op.rs`;
        // rationale in `crates/cmdr-operation-log/DETAILS.md` § "Why a
        // directory merge isn't reversible".
        let failed_inside = failed_any.load(std::sync::atomic::Ordering::Relaxed);
        let buffered_leaves = match buffered_leaves {
            Some(_) if failed_inside => {
                super::super::super::journal_search::note_leaves_left_out(state.scope());
                None
            }
            buffered => buffered,
        };
        journal::note_not_rollbackable(state.scope(), NotRollbackableReason::DirectoryMerge);
        journal_same_volume_moved_item(
            state.scope(),
            journal_volumes.as_ref(),
            &overwritten_sources,
            &merge_overwrote,
            entry_type,
            &source_app,
            &dest_item_app,
            (row_size, None),
            buffered_leaves.as_ref(),
        );
        // Only a NotFound says it's gone: `exists` reads any
        // failure as "gone" on most backends, and "we couldn't
        // look" is no evidence (`../../DETAILS.md` §
        // "Per-source outcomes").
        let source_removed = matches!(
            entry_kind_through_outages(&state, &volume, &source_app, PathRole::Source).await,
            Err(e) if matches!(e.volume_error(), VolumeError::NotFound(_))
        );
        // A folder that still stands for a reason of its own isn't one that moved, so
        // what counts is the items of it that did.
        let kept = !source_removed && state.endings.left_for_a_reason() > explained_before;
        let items = if kept {
            state.endings.folder_kept();
            let items = renamed.load(std::sync::atomic::Ordering::Relaxed);
            state.endings.came_apart(items);
            items
        } else {
            1
        };
        let verdict = match failed_inside {
            true => SourceVerdict::Failed,
            false => SourceVerdict::Done,
        };
        landed_with(
            &state,
            &*events,
            &operation_id,
            &source_app,
            source_removed,
            (items, verdict),
        );
        // A rename moves no bytes: the item counts 1 (driver's
        // milestone), the byte axis stays at 0.
        return Ok(TransferOutcome::Transferred { bytes: 0 });
    }

    // Register both halves with the downloads watcher's
    // ignore set when the volume is local-FS-backed.
    // No-ops otherwise. Same rationale as `commands/rename.rs`:
    // suppress both the arrival and the move-out.
    state.scope().host().announce_app_on(&*volume, &source_app);
    state.scope().host().announce_app_on(&*volume, &dest_item_app);

    // The entry this rename is replacing, if any, is sitting
    // under its `.cmdr-temp-<uuid>` aside waiting to hear whether
    // the rename landed. A file goes there only when one rename
    // can't replace it. ❗ A folder that took the file's name since
    // the resolver looked was never agreed to, so nothing moves it
    // and the rename below refuses the name.
    let replaces_a_file =
        replacing_files.lock_ignore_poison().remove(&source_app) && !source_is_dir && !dest_item_is_dir;
    let mut landed_in_one_step = false;
    let displaced = if replaces_a_file {
        match replace_file(&state, &volume, &source_app, &dest_item_app).await? {
            FileReplaced::Landed => {
                landed_in_one_step = true;
                None
            }
            FileReplaced::SetAside(displaced) => displaced,
        }
    } else {
        displaced_dests.lock_ignore_poison().remove(&source_app)
    };
    // A rename whose reply a dropped session swallowed is
    // settled from both ends once the share is back
    // (`cut_off_rename.rs`, ERR-QYM6X), ❌ never failed blind.
    if !landed_in_one_step
        && let Err(e) = rename_riding_out_drops(&state, &volume, &source_app, &dest_item_app, source_is_dir).await
    {
        let cause = name_an_item_already_moved(&*volume, &source_app, &dest_item_app, e.into_write_error()).await;
        let Some(displaced) = displaced else { return Err(cause) };
        return Err(match displaced.restore(&volume).await {
            // Home, and the move simply failed.
            None => cause,
            // It couldn't go home, so the failure has to say
            // where their file actually is.
            Some(kept) => WriteOperationError::OriginalsKeptAside {
                cause: Box::new(cause),
                recovered: vec![kept.of(&*dest_item_app)],
            },
        });
    }
    if let Some(displaced) = displaced {
        displaced.discard(&volume).await;
    }

    let row_date = match row_size {
        None if !source_is_dir && journal_volumes.is_some() => moved_link_date(&*volume, &dest_item_app).await,
        _ => None,
    };
    journal_same_volume_moved_item(
        state.scope(),
        journal_volumes.as_ref(),
        &overwritten_sources,
        &merge_overwrote,
        entry_type,
        &source_app,
        &dest_item_app,
        (row_size, row_date),
        buffered_leaves.as_ref(),
    );

    // The rename returned `Ok`: the item left its source whole.
    landed_whole(&state, &*events, &operation_id, &source_app, true);
    // Per-file milestone emit (bumped `files_done`) lives in the
    // driver's `Transferred` arm. A rename moves no bytes, so the
    // byte axis stays at 0.
    Ok(TransferOutcome::Transferred { bytes: 0 })
}
