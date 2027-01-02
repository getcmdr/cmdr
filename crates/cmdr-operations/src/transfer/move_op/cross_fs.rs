//! Cross-filesystem move: the staging path.
//!
//! `rename(2)` can't cross a filesystem boundary, so the move becomes a copy the
//! sources only lose once the copy is safely in place. Five phases: scan, copy
//! every file into a `.cmdr-staging-<op>` folder at the destination, rename the
//! staged tree into its final place, delete the originals, remove the staging
//! folder. The ordering IS the data-safety guarantee: nothing is deleted before
//! the destination is durable on disk, and Phase 4 removes a LEDGER of what
//! landed rather than whatever the source tree holds by then (`source_sweep.rs`),
//! so a Skip and a file that arrived mid-move both keep their original.
//!
//! The same-filesystem engine is `move_op::same_fs`; the dispatcher that picks
//! between them, and the conflict-landing and directory-merge helpers both
//! engines share, live in `move_op` itself.

use cmdr_fs::disk as fs;
use cmdr_operation_log::types::OperationId;
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cmdr_fs::log_error::LogError;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::metadata::{LandedMetadata, apply_landed};

use super::super::copy::{
    JournalDestUnder, LoopTotals, apply_created_dirs_metadata, apply_dir_remap, copy_single_item,
    create_scanned_dirs_at_destination, leave_out_failed, leave_out_staged_nothing,
};
use super::super::failed_local::{FailedLocal, Place, leave_out_unreadable};
use super::super::headed_folders;
use super::super::links_left_out::LinksLeftOut;
use super::super::named_destination::Landings;
use super::MoveTransaction;
use super::both_places::InBothPlaces;
use super::merge_sidecars::{holds_an_items_tags, is_dotted, take_overtaken};
use super::move_resolved_into_place;
use super::read_as::stamp_original;
use super::rename_onto_free_name;
use super::source_sweep::{LandedOriginal, SourceSweep, delete_sources_after_move};
use super::{StagedTree, merge_move_directory};

use crate::conflict::{ApplyToAll, ClashOutcome, IncomingItem, Onto, note_clash_skip, resolve_conflict};
use crate::durability::flush_created_destinations;
use crate::endings::{LeftOut, NotLanded};
use crate::error_classification::classify_io_error;
use crate::event_sinks::OperationEventSink;
use crate::in_flight_temps::{self, ItemKind};
use crate::journal;
use crate::ledger::CopyTransaction;
use crate::locked_sources::{LockedPlan, LockedScan, plan_locked_local};
use crate::not_sure::list_local;
use crate::scan::scan_sources;
use crate::scan_source_tracker::{FileVerdict, SourceItemTracker};
use crate::state::WriteOperationState;
use crate::transfer_sides::transfer_stop_event;
use crate::transfer_tree::{TreeLanding, TreeOrder};
use crate::types::{
    WriteCompleteEvent, WriteOperationConfig, WriteOperationError, WriteOperationPhase, WriteOperationType,
    WriteProgressEvent, WriteSourceItemDoneEvent,
};
use crate::validation::{
    is_real_directory, path_exists_or_is_symlink, refuse_if_cant_tell, validate_file_sizes_for_filesystem,
};
use cmdr_fs::staging::StagingTemp;

#[path = "cross_fs_folders.rs"]
mod folders;
use folders::{StagedFolders, journal_made_folders};
#[path = "cross_fs_endings.rs"]
mod endings;
use endings::{LOCKED, left_out_by_the_scan, plan_endings, settle_landed};
#[path = "cross_fs_stop.rs"]
mod stop;
use stop::{
    Reached, StagedMove, StagingFolder, StoppedLanding, discard_staging_tree, leave_failed_source,
    leave_overtaken_original, leave_staged_source, retire_staging_folder, take_back_rows_of_failed,
};

/// Performs cross-filesystem move using atomic staging pattern.
/// This ensures source files remain intact if the operation fails.
/// `already_in_place`: see `move_with_rename`.
pub(in crate::transfer) fn move_with_staging(
    events: &dyn OperationEventSink,
    operation_id: &OperationId,
    state: &Arc<WriteOperationState>,
    sources: &[PathBuf],
    destination: &Path,
    config: &WriteOperationConfig,
    already_in_place: usize,
) -> Result<(), WriteOperationError> {
    // A source that is or holds a mount point would have the drive's files
    // copied off it and then deleted there. Refused before Phase 1, so neither
    // a fresh scan nor a cached preview's file list gets the chance.
    crate::mount_boundary::refuse_moving_a_mount(sources)?;
    crate::share_links::still_as_asked_on_disk(state, sources)?;
    // Phase 1: Scan (or reuse cached preview results)
    let mut scan_result = if let Some(preview_id) = &config.preview_id {
        // Volume scans cache aggregate stats with an empty `files` list; the
        // per-file move loop needs the file list, so treat an empty-files
        // cache hit the same as a miss and fall through to a fresh local scan.
        let previews = state.scope().stores().previews();
        if let Some(cached) = previews
            .take_cached_transfer_scan(preview_id, sources, state.os_junk, &|| false)
            .filter(|c| !c.files.is_empty())
        {
            log::debug!(
                "move_with_staging: reusing cached scan for operation_id={}, preview_id={}, files={}, bytes={}",
                operation_id,
                preview_id,
                cached.file_count,
                cached.total_bytes
            );
            cached
        } else {
            log::warn!(
                "preview_id={} cache miss despite frontend coordination, starting fresh scan for operation_id={}",
                preview_id,
                operation_id
            );
            scan_sources(
                sources,
                Some(destination),
                state,
                events,
                operation_id,
                WriteOperationType::Move,
            )?
        }
    } else {
        scan_sources(
            sources,
            Some(destination),
            state,
            events,
            operation_id,
            WriteOperationType::Move,
        )?
    };

    // Before anything is staged. ❗ What wouldn't open stays, with every folder above it: it's in no list
    // that Phase 4 removes, and Phase 4 hears of it (`skipped_source_paths`).
    let final_landings = Landings::new(sources, destination, &config.leaves);
    leave_out_unreadable(state, &scan_result.unreadable, |folder| final_landings.of(folder))?;

    // What no path reaches stays, with its folder: Phase 4 removes only what landed.
    crate::out_of_reach::note_unreached_paths(state, &scan_result.out_of_reach);

    // Where the copy phase stages everything before Phase 3 renames it out.
    // allowed-std-join: the local move's native paths
    let staging_dir = destination.join(format!("{}{}", cmdr_fs::staging::STAGING_DIR_PREFIX, operation_id));
    state.transfer_tree.install(
        scan_result.order_by_transfer_tree(sources, &TreeOrder::active(state.scope().host())),
        TreeLanding::under_native(destination, &config.leaves).and_first_under_native(staging_dir.clone()),
    );
    let tree = state.transfer_tree.reporter();
    plan_endings(state, &scan_result, already_in_place);
    scan_result.note_left_out(&state.skips);

    // Pre-flight filesystem-limit check: a cross-FS move stages a full copy, so
    // the destination's per-file cap (FAT32's 4 GiB) applies. Block before
    // creating the staging dir or writing a byte. No-op for filesystems with no
    // known limit. (Same-FS moves rename in place and never reach here.)
    validate_file_sizes_for_filesystem(destination, &scan_result.files)?;
    // The staged copy lands under the destination's own filesystem, so its
    // rules hold every item before its write (`copy_single_item`).
    state
        .destination_names
        .resolve_local(destination, sources, &config.leaves);

    // Asked before the first byte is staged: Phase 4 has to delete every
    // original, and Locked ones refuse, so the person decides now whether to
    // unlock them for it (`locked_sources.rs`). Nothing else would stop a move
    // that copied everything and then couldn't remove the originals.
    let Some(locked) = plan_locked_local(events, operation_id, state, LockedScan::of_scan(sources, &scan_result))
    else {
        return Err(WriteOperationError::cancelled());
    };

    // Create staging directory
    fs::create_dir(&staging_dir).map_err(|e| WriteOperationError::IoError {
        path: crate::wire_paths::engine_text(&staging_dir),
        message: format!("Failed to create staging directory: {}", e).into(),
    })?;
    // Hidden from the pane while this move owns it, and recorded so an ending
    // that never reaches Phase 5 leaves something that knows what it is. ❗ It
    // can hold the whole staged tree: a destination that left the mount table
    // returns before Phase 3 ever ran, and the sweep's `remove_dir` is what
    // keeps the user's only copy of those files where it is.
    let _staging_guard = StagingTemp::adopt(staging_dir.clone(), state.liveness_token());
    let staging_record = in_flight_temps::track(state, ItemKind::StagingDir, &staging_dir);
    // Each source stages under its own staged root, keyed on the source: a later
    // one whose leaf an earlier one takes gets an apart folder (#1692).
    let (staged_at, apart_folders) = Landings::apart(sources, &staging_dir, &config.leaves);
    // What a Retry stages in a folder below goes on into one that's there.
    let folders_between = staged_at.folders_between();
    for folder in apart_folders.iter().chain(folders_between.iter().rev()) {
        match fs::create_dir(folder) {
            // Two spellings of one folder, on a disk that takes them for one.
            Err(_) if is_real_directory(folder) => {}
            made => made.map_err(|e| WriteOperationError::IoError {
                path: crate::wire_paths::engine_text(folder),
                message: format!("Failed to create staging directory: {}", e).into(),
            })?,
        }
    }

    // How a stop ends the move until Phase 4, which has its own say (`source_sweep.rs`).
    let staged_move = StagedMove {
        events,
        operation_id,
        state,
        sources,
        scan: &scan_result,
        staged_at: &staged_at,
        destination,
    };

    // Phase 2: Copy files to staging directory (using scan results, same as copy operation)
    journal::hold_rows(state.scope());
    let mut transaction = CopyTransaction::new();
    let mut files_done = 0;
    let mut bytes_done = 0u64;
    let mut apply_to_all_resolution = ApplyToAll::default();
    let mut created_dirs: HashSet<PathBuf> = HashSet::new();
    // Only the redirects decided along the way.
    let mut dir_remap: HashMap<PathBuf, PathBuf> = HashMap::new();
    // A Locked item the person said to leave stays out of the copy whole, the
    // way a folder→file Skip keeps a subtree out (`copy_single_item`).
    let mut skipped_subtrees: HashMap<PathBuf, NotLanded> = locked
        .skipped()
        .filter_map(|skipped| Some((staged_at.of(skipped)?, LOCKED)))
        .collect();
    // Durability bookkeeping. The Phase-2 copy records each file's STAGING dest
    // in `transaction.created_files` (and in `data_covered` when the
    // operation's barriers carry its sync) and each directory it makes in
    // `transaction.created_dirs`. Phase 3 moves the staged tree out, so before
    // the flush every one of them is mapped to where it landed (`landed_at`).
    let mut data_covered: HashSet<PathBuf> = HashSet::new();
    // The ACL and Locked flag of each staged file that has one, keyed by STAGED
    // path. Either would refuse Phase 3's rename (and a failed move's staging
    // cleanup), so they go on only once Phase 3 has put the item in its final
    // place. Sparse: a move of ordinary files holds an empty map.
    let mut deferred_landed: HashMap<PathBuf, LandedMetadata> = HashMap::new();

    // Emit initial copying phase event
    state.emit_progress_via_sink(
        events,
        WriteProgressEvent::new(
            operation_id,
            WriteOperationType::Move,
            WriteOperationPhase::Copying,
            None,
            0,
            scan_result.file_count,
            0,
            scan_result.total_bytes,
        ),
    );
    state.scope().status().update(
        operation_id,
        WriteOperationPhase::Copying,
        None,
        0,
        scan_result.file_count,
        0,
        scan_result.total_bytes,
    );

    log::debug!(
        "move_with_staging: starting copy loop for operation_id={}, {} files",
        operation_id,
        scan_result.files.len()
    );

    let mut tracker = SourceItemTracker::new(&scan_result.files);
    tracker.note_unreadable(sources, &scan_result.unreadable);
    let mut links = LinksLeftOut::new(sources, &scan_result.files);

    // The originals Phase 2 actually staged. Phase 4 removes THIS list, so a
    // file that appears in the source after the scan is never in the delete set
    // and a leaf the staging copy skipped keeps its original. ❌ Never rebuild
    // it from the source tree: by Phase 4 the tree can hold anything.
    let mut landed_files: Vec<LandedOriginal> = Vec::with_capacity(scan_result.files.len());
    // Original source paths whose copy never reached the destination, and why. Phase 4
    // consults this for what it SAYS about a source (the ledger above already
    // decides what it removes). Holds whole top-level sources (a single-file /
    // type-mismatch Skip) and per-child paths inside a directory merge.
    let mut skipped_source_paths: HashMap<PathBuf, NotLanded> = scan_result
        .unreadable
        .iter()
        .map(|folder| (folder.path.clone(), NotLanded::FAILED))
        .collect();

    // What a stopped move left in both places: not staged again, and finished by Phase 4.
    let in_both = InBothPlaces::default();

    let copy_result: Result<(), WriteOperationError> = (|| {
        for file_info in &scan_result.files {
            // Pause gate at the file boundary. This is the phase that actually
            // moves bytes, so it's the one a user who hits Pause means: the
            // per-file cancel checks live inside `copy_single_item`, and this
            // park returns immediately once one of them is due to fire.
            state.pause_gate.wait_while_paused_sync(state.intent());

            log::debug!(
                "move_with_staging: copying file {} ({} bytes) to staging",
                LogPrivate::file_path(&file_info.path),
                file_info.size
            );
            // What the original looks like BEFORE the copy reads it, so a save during the copy counts
            // as a change too. Phase 4 keeps any original that no longer matches.
            let read_as = stamp_original(&file_info.path, &state.mounted_dates);
            // Copy to staging directory instead of final destination
            let staged_before = transaction.created_files().len();
            // The tree tracks this COPY phase; the source sweep after it is a
            // phase of the header, and the rows stay as the copy left them.
            let row = tree.leaf(file_info.tree_node);
            let write_root = staged_at.folder_of(&file_info.path).unwrap_or(&staging_dir);
            let place = Place::before(state, || {
                apply_dir_remap(&staged_at.file(file_info, &staging_dir), &dir_remap)
            })
            .ending_up_at(|| {
                let staged = staged_at.file(file_info, &staging_dir);
                staged
                    .strip_prefix(write_root)
                    .ok()
                    // allowed-std-join: the local move's native paths
                    .map(|under| destination.join(under))
            });
            let brought_to = (final_landings.of(&file_info.path))
                .filter(|final_place| in_both.note(state, &file_info.path, final_place))
                .map(|final_place| (final_place, LeftOut::BroughtBefore));
            // A `._name` of the Mac's whose place the staged `name`'s own tags took: its original stays.
            let left_out = brought_to.or_else(|| {
                let staged = apply_dir_remap(&staged_at.file(file_info, &staging_dir), &dir_remap);
                holds_an_items_tags(&staged).then_some((staged, LeftOut::AlreadyThere))
            });
            let copied = if let Some((place, why)) = left_out {
                let totals = LoopTotals {
                    events,
                    state,
                    operation_id,
                    operation_type: WriteOperationType::Move,
                    files_total: scan_result.file_count,
                    bytes_total: scan_result.total_bytes,
                };
                Ok(leave_out_staged_nothing(
                    totals,
                    file_info,
                    &place,
                    why,
                    &row,
                    &mut files_done,
                    &mut bytes_done,
                ))
            } else {
                copy_single_item(
                    &file_info.path,
                    staged_at.file(file_info, &staging_dir),
                    write_root,
                    // Phase 3 renames the staging tree into place, so the journal
                    // records where each file will live, not where it's written.
                    Some(JournalDestUnder {
                        write_root,
                        final_root: destination,
                    }),
                    file_info.is_symlink,
                    // Write footprint: a cross-FS move stages a full copy of every
                    // file (including hardlink dupes) before deleting the sources.
                    file_info.size,
                    &mut files_done,
                    &mut bytes_done,
                    scan_result.file_count,
                    scan_result.total_bytes,
                    state,
                    events,
                    operation_id,
                    WriteOperationType::Move,
                    &state.progress_interval,
                    config,
                    &mut transaction,
                    &mut apply_to_all_resolution,
                    &mut created_dirs,
                    &mut dir_remap,
                    &mut skipped_subtrees,
                    &mut data_covered,
                    Some(&mut deferred_landed),
                    &mut links,
                    &row,
                )
            };
            let verdict = copied
                // ❗ Only with nothing of it in the ledger, which is what Phase 4 deletes by.
                .or_else(|error| match transaction.created_files().len() == staged_before {
                    true => {
                        let totals = LoopTotals {
                            events,
                            state,
                            operation_id,
                            operation_type: WriteOperationType::Move,
                            files_total: scan_result.file_count,
                            bytes_total: scan_result.total_bytes,
                        };
                        leave_out_failed(totals, file_info, &place, &row, &mut files_done, &mut bytes_done, error)
                    }
                    false => Err(error),
                })?;

            // ❗ The LEDGER is the witness here, ❌ never `verdict`. Deleting an
            // original is destructive, so what authorizes it is what actually
            // landed on disk, not what the policy decided: `copy_single_item`
            // records a file it wrote and records nothing at all for one it
            // walked past (a Skip on a clash inside the staging area, a
            // type-mismatch parent Skip, a same-file no-op). An original nothing
            // was written for must stay. `verdict` speaks only to REPORTING
            // below, where being wrong costs a wrong label rather than a file.
            if transaction.created_files().len() > staged_before {
                landed_files.push(LandedOriginal {
                    path: file_info.path.clone(),
                    staged: transaction.created_files()[staged_before].path.clone(),
                    read_as,
                    gone: Cell::new(false),
                });
            } else {
                let why = match verdict {
                    FileVerdict::Skipped(why) => why,
                    // Said carried out, with nothing in the ledger: a file that's its own copy.
                    FileVerdict::CarriedOut => NotLanded::ALREADY_THERE,
                };
                skipped_source_paths.insert(file_info.path.clone(), why);
            }

            if let Some(finished) = tracker.record(file_info, verdict) {
                events.emit_source_item_done(WriteSourceItemDoneEvent {
                    operation_id: operation_id.to_string(),
                    source_path: crate::wire_paths::engine_text(&finished.source_path),
                    // Staging only: the source is still on disk, and a Skip in
                    // the rename phase can mean it stays for good. Phase 4 emits
                    // again with `source_removed: true` for the ones it deletes.
                    source_removed: false,
                    outcome: finished.outcome,
                    skip_reason: finished.reason,
                });
            }
        }
        Ok(())
    })();

    if let Err(e) = copy_result {
        let e = staged_move.end(e, &Reached::Staging { staged: &landed_files });
        discard_staging_tree(transaction, staging_dir);
        return Err(e);
    }

    // Stage the scanned directories the per-file loop didn't create: an empty
    // dir has no files, so it never staged, Phase 3's rename never moved it,
    // and Phase 4's source delete then DESTROYED it — gone from the source
    // without ever arriving at the destination. Staging it here lets it ride
    // the normal rename + cleanup machinery.
    // The folders to stage: every scanned one, less what a Locked skip keeps out.
    let staged_dirs: std::borrow::Cow<'_, [PathBuf]> = if locked.skips_any() {
        scan_result
            .dirs
            .iter()
            .filter(|dir| !locked.skips_under(dir))
            .cloned()
            .collect::<Vec<_>>()
            .into()
    } else {
        std::borrow::Cow::Borrowed(&scan_result.dirs)
    };
    if let Err(e) = create_scanned_dirs_at_destination(
        &staged_dirs,
        &staged_at,
        &staging_dir,
        state,
        &mut transaction,
        &mut created_dirs,
        &dir_remap,
    ) {
        let e = staged_move.end(e, &Reached::Staging { staged: &landed_files });
        discard_staging_tree(transaction, staging_dir);
        return Err(e);
    }
    tree.empty_folders_in_place();

    // Everything is staged, so the staged folders take their source's xattrs
    // and dates now, and Phase 3's rename carries them to the destination.
    // What would refuse that rename (a mode without owner write, the ACL, the
    // flags) joins the deferred set, keyed by staged path like the files'.
    apply_created_dirs_metadata(
        &staged_dirs,
        &staged_at,
        state,
        &transaction.created_dirs,
        &dir_remap,
        Some(&mut deferred_landed),
    );

    // Where Phase 3 put a staged item under a name other than the one it staged
    // with, or with its own rename inside a merge: staged path → landed path. And
    // the staged items a Skip discarded, which never landed at all. The flush
    // reads both to reach the directories entries actually landed in.
    let mut landings: HashMap<PathBuf, PathBuf> = HashMap::new();
    let mut discarded_staged: HashSet<PathBuf> = HashSet::new();
    // Staged top-level folders a merge folded into the user's folder of the same
    // name: their children landed, they didn't, so the user's folder keeps its
    // own metadata.
    let mut merged_staged: HashSet<PathBuf> = HashSet::new();

    // Every staged file still waiting for its sync gets it now, under its
    // staged name: Phase 3's renames move whole subtrees the barriers never
    // hear about, and a merge's Overwrite lands a staged file over the user's,
    // which must never rename unsynced bytes. A failure here is the closing
    // flush's answer (`MoveNotConfirmed`, every source kept).
    state.barriers.hand_over_written();

    // The other way around: `name`'s own tags went over the staged copy of a `._name`, or took it away.
    for original in take_overtaken(&mut landed_files, &staging_dir) {
        leave_overtaken_original(state, &original, destination);
        discarded_staged.insert(original.staged);
        skipped_source_paths.insert(original.path, NotLanded::ALREADY_THERE);
    }
    // The staged `._name` files that copy an original, which Phase 4 may only remove once it landed.
    // What else a merge meets of them is the drive's own (`merge_sidecars.rs`).
    let copied_sidecars: HashSet<PathBuf> = (landed_files.iter().map(|original| &original.staged))
        .filter(|staged| is_dotted(staged))
        .cloned()
        .collect();

    // Phase 3: Atomic rename from staging to final destination
    let mut taken_up = 0;
    let unwalked: HashMap<&PathBuf, NotLanded> = left_out_by_the_scan(&scan_result).collect();
    let rename_result: Result<(), WriteOperationError> = (|| {
        for source in sources {
            taken_up += 1;
            let staged_root = staged_at.root_of(source).map(Path::to_path_buf);
            let place = Place::before(state, || {
                let leaf = config.leaves.leaf_of(source).unwrap_or_default();
                destination.join(leaf) // allowed-std-join: the local move's native paths
            });
            // Why a resolved clash that lands ends the undo.
            let voids_the_undo = Cell::new(None);
            let mut land = || -> Result<(), WriteOperationError> {
                // Pause gate at the item boundary, so every loop in the engine parks
                // on the same promise. The recursive merge below carries its own.
                state.pause_gate.wait_while_paused_sync(state.intent());

                let leaf = config
                    .leaves
                    .leaf_of(source)
                    .ok_or_else(|| WriteOperationError::IoError {
                        path: crate::wire_paths::engine_text(source),
                        message: "Invalid source path".into(),
                    })?;
                // Where the copy staged it (`Landings::apart`).
                let staged_path = staged_at
                    .root_of(source)
                    .map_or_else(|| staging_dir.join(leaf), Path::to_path_buf); // allowed-std-join: the local move's native paths
                let final_path = destination.join(leaf); // allowed-std-join: the local move's native paths

                // Kept out of the copy, on a Locked skip, as a link back up its own path that a
                // mounted share calls a folder, or as a pipe: nothing was staged to land.
                if locked.skips(source) {
                    skipped_source_paths.insert(source.clone(), LOCKED);
                    return Ok(());
                }
                if let Some(&why) = unwalked.get(source) {
                    skipped_source_paths.insert(source.clone(), why);
                    return Ok(());
                }
                // Or left out of it on its own: a link this drive can't hold, a name it refused.
                // Nothing of it is staged, so there's nothing to rename, and its original stays.
                if skipped_source_paths.contains_key(source) {
                    return Ok(());
                }
                headed_folders::still_there(&config.leaves, source, destination)?;

                // When both staged and final are real directories, merge
                // recursively. No MoveTransaction needed here: staging cleanup
                // handles rollback. A staged symlink is still a symlink, so it stays
                // a leaf and takes the conflict branch as a type mismatch.
                let mut staging_move_tx = MoveTransaction::new();
                // An agent's move skips a folder that meets a folder instead of merging it (a merge
                // ends the undo, `DirectoryMerge`), and one that must stay rollbackable skips ANY
                // clash it meets here instead of resolving it: a rename-aside or an overwrite lands
                // the staged copy somewhere phase 2's rows don't name.
                let skips_clash = if is_real_directory(&staged_path) && is_real_directory(&final_path) {
                    state.skips_folder_merges()
                } else {
                    state.requires_rollbackable() && path_exists_or_is_symlink(&final_path)
                };
                if skips_clash {
                    note_clash_skip(state, source, &final_path);
                    leave_staged_source(state, source, &staged_path, &final_path);
                    skipped_source_paths.insert(source.clone(), NotLanded::ALREADY_THERE);
                    discarded_staged.insert(staged_path.clone());
                    return Ok(());
                }
                if is_real_directory(&staged_path) && is_real_directory(&final_path) {
                    // Collect skipped children as STAGED paths, then remap each from
                    // the staging prefix back to its original source path so Phase 4
                    // preserves the originals that never landed.
                    let mut staged_skips: HashMap<PathBuf, NotLanded> = HashMap::new();
                    merged_staged.insert(staged_path.clone());
                    let merged = merge_move_directory(
                        &staged_path,
                        &final_path,
                        config,
                        events,
                        operation_id,
                        state,
                        &mut apply_to_all_resolution,
                        &mut staging_move_tx,
                        // `staged_skips` names them, which `count_left_behind` counts.
                        &mut 0,
                        &mut Some(&mut staged_skips),
                        Some(StagedTree {
                            original: source,
                            copied_sidecars: &copied_sidecars,
                        }),
                        // The staged tree is this move's own: nothing in it is Locked.
                        &LockedPlan::none(),
                    );
                    // What it got to, however it ended: a stop reads which children landed from these.
                    landings.extend(
                        staging_move_tx
                            .renamed_items()
                            .map(|item| (item.original_source.clone(), item.landed.path.clone())),
                    );
                    merged?;
                    for (staged_skip, &why) in &staged_skips {
                        if let Ok(rel) = staged_skip.strip_prefix(&staged_path) {
                            let original = source.join(rel); // allowed-std-join: the local move's native paths
                            if why == NotLanded::FAILED {
                                take_back_rows_of_failed(state, &original, &final_path);
                            }
                            skipped_source_paths.insert(original, why);
                        }
                    }
                    discarded_staged.extend(staged_skips.into_keys());
                    // Same rule as the same-FS merge: the destination folder also
                    // holds files this operation never touched.
                    journal::note_not_rollbackable(
                        state.scope(),
                        cmdr_operation_log::types::NotRollbackableReason::DirectoryMerge,
                    );
                } else if path_exists_or_is_symlink(&final_path) {
                    // File conflict (or type mismatch). The symlink-aware gate, like
                    // the other two engine branches: `exists()` alone reads a
                    // dangling link at the destination as free.
                    match resolve_conflict(
                        source,
                        &final_path,
                        IncomingItem::of_local_source(source),
                        config,
                        events,
                        operation_id,
                        state,
                        &mut apply_to_all_resolution,
                    )? {
                        ClashOutcome::Land(resolved) => {
                            // Phase 4 deletes the source, so an Overwrite onto what might BE it refuses.
                            if resolved.onto == Onto::Replaced {
                                refuse_if_cant_tell(source, &final_path)?;
                            }
                            // Lands at the final name; registered so the Downloads watcher suppresses it.
                            let landing = state.scope().host().announce(&resolved.path);
                            // The same-FS Rename / Overwrite / type-mismatch logic, on the staged
                            // copy (which mirrors the source's type). Its tx is throwaway: staging
                            // cleanup handles rollback.
                            let (onto, mut unused) = (resolved.onto, MoveTransaction::new());
                            // Phase 2 already journaled this item against the staging
                            // area, rebased onto the CONFLICT-FREE final path. This
                            // resolution moves it somewhere else (a fresh `name (N)`)
                            // or over a file whose bytes are now gone, and rows can't
                            // be amended after the fact — so the operation says
                            // honestly that it can't be reversed.
                            // ❗ One that fails says so too when it ends the move (below): nobody
                            // can tell then how far it got. One the move goes on without replaced nothing.
                            // One that took a name gone free meanwhile is where its rows say.
                            let why = match onto {
                                Onto::FreeName => None,
                                Onto::Replaced => Some(cmdr_operation_log::types::NotRollbackableReason::Overwrote),
                                Onto::HeldName { .. } => {
                                    Some(cmdr_operation_log::types::NotRollbackableReason::StagedConflictResolved)
                                }
                            };
                            voids_the_undo.set(why);
                            move_resolved_into_place(state, &staged_path, landing, onto, None, &mut unused)?;
                            if let Some(why) = why {
                                journal::note_not_rollbackable(state.scope(), why);
                            }
                            landings.insert(staged_path.clone(), resolved.path);
                        }
                        ClashOutcome::Leave(why) => {
                            // Skip: discard the staged copy and remember the original
                            // so Phase 4 doesn't delete it (it never landed).
                            leave_staged_source(state, source, &staged_path, &final_path);
                            skipped_source_paths.insert(source.clone(), NotLanded::LeftOut(why));
                            discarded_staged.insert(staged_path.clone());
                            return Ok(());
                        }
                    }
                } else {
                    // No conflict, just rename from staging to final
                    let landing = state.scope().host().announce(&final_path);
                    rename_onto_free_name(state, &staged_path, landing).map_err(|e| match state.carry_on.is_on() {
                        true => classify_io_error(&e, crate::wire_paths::engine_text(&final_path)),
                        false => WriteOperationError::IoError {
                            path: crate::wire_paths::engine_text(&staged_path),
                            message: format!("Failed to move from staging: {}", e).into(),
                        },
                    })?;
                    state.placed.note_from(source, &final_path);
                }
                Ok(())
            };
            if let Err(error) = land() {
                list_local(&state.carry_on.not_sure, source, is_real_directory(source));
                // ❗ A merge that stopped partway isn't a source that failed: some of it landed.
                let staged_root = staged_root.filter(|root| !merged_staged.contains(root));
                let Some(staged_root) = staged_root else {
                    return Err(error);
                };
                let staged = landed_files.iter().filter(|original| original.path.starts_with(source));
                let failed = FailedLocal {
                    original: source,
                    is_folder: is_real_directory(source),
                    files: staged.count(),
                    is_uncounted: false,
                    place: &place,
                };
                if !failed.is_left_out(state, &error) {
                    if let Some(why) = voids_the_undo.get() {
                        journal::note_not_rollbackable(state.scope(), why);
                    }
                    return Err(error);
                }
                // Phase 4 keeps what's in here, and everything under it.
                leave_failed_source(state, source, &staged_root, destination);
                skipped_source_paths.insert(source.clone(), NotLanded::FAILED);
                discarded_staged.insert(staged_root);
            }
        }
        Ok(())
    })();

    // Map each staged path to where Phase 3 put it: the nearest ancestor a
    // conflict resolution or merge renamed decides (a `name (N)` included), one a
    // Skip discarded drops the path (nothing of it landed), and otherwise the
    // name carried over from `staging_dir` to `destination`.
    let apart: HashSet<PathBuf> = apart_folders.iter().cloned().collect();
    let remap = |p: &Path| -> PathBuf {
        // An apart folder (`Landings::apart`) stands in for the destination too.
        let under = p
            .ancestors()
            .find(|above| apart.contains(*above))
            .unwrap_or(&staging_dir);
        match p.strip_prefix(under) {
            Ok(rel) => destination.join(rel), // allowed-std-join: the local move's native paths
            // Shouldn't happen (every staging dest is under staging_dir), but
            // fall back to the original path rather than dropping it.
            Err(_) => p.to_path_buf(),
        }
    };
    let landed_at = |p: &Path| -> Option<PathBuf> {
        for ancestor in p.ancestors().take_while(|a| *a != staging_dir.as_path()) {
            if discarded_staged.contains(ancestor) {
                return None;
            }
            if let Some(landed) = landings.get(ancestor) {
                return Some(match p.strip_prefix(ancestor) {
                    Ok(rest) if !rest.as_os_str().is_empty() => landed.join(rest), // allowed-std-join: the local move's native paths
                    _ => landed.clone(),
                });
            }
        }
        Some(remap(p))
    };
    // Where each file is now, for a run that takes the rest: Phase 2 only knew where it was staged.
    let note_landings = |stays: &dyn Fn(&Path) -> bool| {
        for original in landed_files.iter().filter(|original| !stays(&original.path)) {
            if let Some(landed) = landed_at(&original.staged) {
                state.placed.note_from(&original.path, &landed);
            }
        }
    };

    // What would have refused a staged item's rename goes on once it's in its final place: a folder's
    // mode, the ACL, then the flags (`apply_landed`). Deepest first, so a folder's own mode can't refuse
    // the lookups its children's need. Best effort: a refusal costs the item those classes, never the move.
    //
    // ❗ Only to an item that landed as ITSELF. A staged folder a merge folded
    // into the user's folder never landed: what `landed_at` maps it to is the
    // user's folder, which keeps its own metadata.
    let landed_as_itself = |staged: &Path| -> Option<PathBuf> {
        for ancestor in staged.ancestors().take_while(|a| *a != staging_dir.as_path()) {
            if landings.contains_key(ancestor) || discarded_staged.contains(ancestor) {
                break;
            }
            if merged_staged.contains(ancestor) {
                return None;
            }
        }
        landed_at(staged)
    };
    let put_on_landed = |landed: &dyn Fn(&Path) -> bool| {
        let mut deferred: Vec<(PathBuf, &LandedMetadata)> = deferred_landed
            .iter()
            .filter(|(staged, _)| landed(staged))
            .filter_map(|(staged, set)| landed_as_itself(staged).map(|landed| (landed, set)))
            .collect();
        deferred.sort_by_key(|(landed, _)| std::cmp::Reverse(landed.components().count()));
        for (landed, set) in deferred {
            let report = apply_landed(&landed, set);
            if report.any_refused() {
                log::warn!(
                    target: "copy",
                    "move_with_staging: op={} {} landed without some of its metadata: {report:?}",
                    operation_id,
                    LogPrivate::path(&landed)
                );
            }
        }
    };

    if let Err(e) = rename_result {
        // "Move the rest" may take these originals (`both_places.rs`), and only they wear it all until now.
        // ❗ What still stands in the staging folder never landed: at its place is someone else's.
        put_on_landed(&|staged| !path_exists_or_is_symlink(staged));
        let unlanded = staged_move.unlanded(StoppedLanding {
            taken_up,
            staged: &landed_files,
            merged: &merged_staged,
            landings: &landings,
            skipped: skipped_source_paths,
        });
        note_landings(&|original| unlanded.holds(original));
        let e = staged_move.end(e, &Reached::Landing(unlanded));
        discard_staging_tree(transaction, staging_dir);
        return Err(e);
    }

    // Everything is where it stays, so this is how each item ended, however the originals fare.
    settle_landed(state, sources, &scan_result, &locked, &mut skipped_source_paths);
    headed_folders::look_again(state);
    note_landings(&|original| {
        original
            .ancestors()
            .any(|above| skipped_source_paths.contains_key(above))
    });

    // Durability MUST run BEFORE Phase 4's source delete, and Phases 4 and 5 run
    // only once it answers `Ok`. The originals are the only other copy of the
    // data: on power loss or a pulled drive before the new directory entries are
    // on disk, the moved files can be missing from the destination, and FAT/exFAT
    // keep no journal to replay them. So the flush syncs the data the copy didn't
    // already sync AND fsyncs every final directory that gained an entry, Phase
    // 3's renames included, whether or not its files' data was already synced.
    // A failure keeps every source and everything that landed. Emits a
    // `Flushing`-phase event first so the FE shows "Writing the last piece…".
    //
    // Before the flush, which then makes it durable with everything else.
    put_on_landed(&|_| true);
    let final_dests: Vec<PathBuf> = transaction
        .created_file_paths()
        .iter()
        .filter_map(|p| landed_at(p))
        .collect();
    let final_data_covered: HashSet<PathBuf> = data_covered.iter().filter_map(|p| landed_at(p)).collect();
    let final_created_dirs: Vec<PathBuf> = transaction.created_dirs.iter().filter_map(|p| landed_at(p)).collect();
    // Journal the destination directories this move created, under the paths they
    // LIVE at — the same staging→final rebase the leaf rows already got, since
    // phase 3 renamed the tree out of `.cmdr-staging-<op>/` moments ago. Without
    // these rows a reversal puts every file back and leaves the moved folder's
    // empty skeleton at the destination. They land after every leaf row (phase 2
    // wrote those), so a `seq DESC` reversal still removes files before dirs. Where each LANDED,
    // so the staged folder of a source phase 3 skipped gets no row naming the destination's own.
    let staged = StagedFolders {
        scan: &scan_result,
        staged_at: &staged_at,
        dir_remap: &dir_remap,
        made: &transaction.created_dirs,
    };
    journal_made_folders(state.scope(), &staged, landed_as_itself, &final_created_dirs);
    // Everything is where its row says, and no original is gone yet.
    journal::release_rows(state.scope());
    // The staging tree is renamed into place, so nothing this transaction recorded
    // is still a partial to clean up: commit, or the `Drop` net runs a pointless
    // rollback over paths that moved.
    transaction.commit();
    // Phase 3 emptied it, so from here every way out takes it along.
    let inner_folders = [folders_between, apart_folders].concat();
    let staging = StagingFolder {
        dir: &staging_dir,
        inner_folders: &inner_folders,
        record: staging_record,
    };
    // What Phase 4 may remove: exactly what this move landed. A Skip in either phase takes its
    // original out of the ledger, so the sweep never reaches it.
    let sweep = SourceSweep::plan(
        sources,
        landed_files
            .into_iter()
            .filter(|original| {
                !original
                    .path
                    .ancestors()
                    .any(|above| skipped_source_paths.contains_key(above))
            })
            .collect(),
        &scan_result,
        skipped_source_paths,
    )
    .finishing(in_both);
    // Nobody saw the dialog's line about the extra data this drive can't store.
    let sweep = if config.warned_of_lost_streams {
        sweep
    } else {
        sweep.sparing_streams(destination)
    };
    if let Err(failure) = flush_created_destinations(
        events,
        operation_id,
        WriteOperationType::Move,
        state,
        files_done,
        scan_result.file_count,
        bytes_done,
        scan_result.total_bytes,
        &final_dests,
        &final_created_dirs,
        &final_data_covered,
    ) {
        log::warn!(
            target: "write_durability",
            "move_with_staging: op={} keeps every source, the destination isn't provably durable ({failure})",
            operation_id, failure = LogError(&failure)
        );
        retire_staging_folder(state, operation_id, staging);
        journal::record_originals_left(state.scope(), destination, sweep.left_standing());
        state.endings.only_went(0);
        // Typed, so the user reads "Cmdr kept your originals" rather than a
        // generic failure: the errno and the path come straight from the flush,
        // and the destination's name from the sides captured at start.
        let e = WriteOperationError::MoveNotConfirmed {
            path: crate::wire_paths::engine_text(&failure.path),
            errno: failure.errno,
            volume_name: state.sides.as_ref().map(|sides| sides.destination.volume_name.clone()),
        };
        let event = transfer_stop_event(operation_id, WriteOperationType::Move, state, e, None);
        let e = event.error.clone();
        events.emit_error(event);
        return Err(e);
    }

    // Phase 4 also needs the destination to STILL BE THERE. A flush can answer
    // `Ok` for writes the kernel accepted moments before the drive left, and a
    // sweep that ran then would delete the only copies of files that never
    // reached the disk. So the mount table is asked once more, right here,
    // between the flush and the first delete. An unreadable table is not
    // evidence of leaving, so it lets the sweep run.
    if let Some(sides) = state.sides.as_ref()
        && sides.destination.has_left()
    {
        log::warn!(
            "move_with_staging: op={} keeps every source, the destination volume '{}' left the mount table",
            operation_id,
            LogPrivate::volume(&sides.destination.volume_name)
        );
        retire_staging_folder(state, operation_id, staging);
        journal::record_originals_left(state.scope(), destination, sweep.left_standing());
        state.endings.only_went(0);
        let e = WriteOperationError::DeviceDisconnected {
            path: crate::wire_paths::engine_text(&sides.destination.root),
            side: None,
        };
        let event = transfer_stop_event(operation_id, WriteOperationType::Move, state, e, None);
        let e = event.error.clone();
        events.emit_error(event);
        return Err(e);
    }

    // Phase 4: Delete source files (only after the destination is durable on disk).
    state.endings.an_original_went();
    let delete_result = delete_sources_after_move(events, operation_id, state, sources, &sweep, &locked);
    journal::record_originals_left(state.scope(), destination, sweep.left_standing());

    // Phase 5: the staging folder goes, on EVERY path out of Phase 4: Phase 3 renamed the staged
    // tree away, so it's an empty shell whichever way Phase 4 ended.
    retire_staging_folder(state, operation_id, staging);
    let leftovers = match delete_result {
        Ok(leftovers) => leftovers,
        Err(stopped) => {
            let event = transfer_stop_event(
                operation_id,
                WriteOperationType::Move,
                state,
                *stopped.error,
                stopped.counts,
            );
            let e = event.error.clone();
            // A cancel has already emitted `write-cancelled`; a second terminal
            // event for one operation would race the first on the way out.
            if !matches!(e, WriteOperationError::Cancelled { .. }) {
                events.emit_error(event);
            }
            return Err(e);
        }
    };

    state.endings.originals_stayed(leftovers.originals_kept());
    state.settle_unreached();
    if !config.warned_of_lost_streams {
        state.metadata_losses.streams_stayed_with_their_originals();
    }
    // Emit completion. The move succeeded; anything the sweep left behind rides
    // along as typed data, so the toast can say what stayed and where.
    events.emit_complete(WriteCompleteEvent {
        appeared_during_move: leftovers.appeared_during_move(),
        metadata_left_behind: state.metadata_losses.left_behind(operation_id),
        locked_kept: locked.kept(),
        out_of_reach: state.out_of_reach(sources.iter().map(|source| crate::wire_paths::engine_text(source))),
        not_transferred: state.left_behind(),
        ..state.endings.completion(operation_id, WriteOperationType::Move)
    });

    Ok(())
}
