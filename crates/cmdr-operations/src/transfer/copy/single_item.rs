//! Per-file copy: `copy_single_item`. How each file settles (its progress
//! milestone, a refused name, the journal row and ledger entry of a landed
//! leaf) is `settle.rs`.
//!
//! Shared by `copy_files_with_progress_inner` (via the sync driver) and
//! `move_op::move_with_staging` (which calls `copy_single_item` directly).

use cmdr_fs::disk as fs;
use cmdr_operation_log::types::OperationId;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

#[cfg(target_os = "macos")]
use super::super::macos_copy::copy_symlink;

use super::super::chunked_copy::ChunkedCopyProgressFn;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::metadata::LandedMetadata;

use super::super::copy_strategy::copy_file_with_strategy;
use super::super::links_left_out::LinksLeftOut;
use super::dest_chain::{incoming_folder_for, leaf_in_the_way};
use super::folder_metadata::{
    DirMapping, create_dir_like_its_source, create_dirs_like_their_sources, narrow_like_its_source,
};
use super::settle::{
    JournalDestUnder, PerFileCtx, record_file_done, settle_landed_leaf, skip_folder_if_refused, skip_if_refused,
};

use super::unreached_landing::skip_if_left_out;

use crate::conflict::{ApplyToAll, ClashOutcome, IncomingItem, Onto, resolve_conflict};
use crate::endings::NotLanded;
use crate::error_classification::IoResultExt;
use crate::event_sinks::OperationEventSink;
use crate::ledger::CopyTransaction;
use crate::overwrite::{NotMade, PostLanding, displace_with_directory, safe_overwrite_dir, stage_and_land_link};
use crate::scan_source_tracker::FileVerdict;
use crate::state::WriteOperationState;
use crate::transfer_tree::TreeLeaf;
use crate::types::{
    WriteOperationConfig, WriteOperationError, WriteOperationPhase, WriteOperationType, WriteProgressEvent,
};
use crate::validation::{file_sameness, is_a_link, path_exists_or_is_symlink, validate_path_length};
use cmdr_fs::file_identity::Sameness;

/// Refuses `dest_path` when a segment of it below `dest_root` is a name the
/// destination refuses: the file's own name asks as a file
/// ([`skip_if_refused`]), a folder's as a folder ([`skip_folder_if_refused`]).
/// `None` when every segment is one the destination takes.
#[allow(
    clippy::too_many_arguments,
    reason = "The item, where it lands, and the per-file accounting a skip updates."
)]
fn refuse_a_refused_segment(
    source: &Path,
    dest_path: &Path,
    dest_root: &Path,
    write_weight: u64,
    ctx: &PerFileCtx<'_>,
    files_done: &mut usize,
    bytes_done: &mut u64,
    skipped_subtrees: &mut HashMap<PathBuf, NotLanded>,
) -> Result<Option<FileVerdict>, WriteOperationError> {
    let Ok(relative) = dest_path.strip_prefix(dest_root) else {
        return Ok(None);
    };
    let Some(refused) = ctx.state.destination_names.first_refused(relative) else {
        return Ok(None);
    };
    let mut refused_at = dest_root.to_path_buf();
    for segment in relative {
        refused_at.push(segment);
        if segment == refused {
            break;
        }
    }
    let error = crate::refused_destination::refused_by_the_rules(crate::wire_paths::engine_text(&refused_at));
    let verdict = if refused_at == dest_path {
        skip_if_refused(error, source, dest_path, write_weight, ctx, files_done, bytes_done)?
    } else {
        let source_folder = incoming_folder_for(source, dest_path, &refused_at);
        skip_folder_if_refused(
            error,
            &source_folder,
            &refused_at,
            source,
            write_weight,
            ctx,
            files_done,
            bytes_done,
            skipped_subtrees,
        )?
    };
    Ok(Some(verdict))
}

/// Where a leaf lands, or how it settled when the clash left it out.
enum Landing {
    At(PathBuf, Onto),
    LeftOut(FileVerdict),
}

/// Settles where the leaf `source` lands: `dest_path` when that name is free,
/// else what the conflict's resolution says. One it leaves out is counted done
/// here, as skipped.
///
/// ❌ Never ask `dest_path.exists()`: it follows links, so a dangling one reads
/// as a free name, and the copy then opens the link's target for writing (a
/// silent clobber, or a confusing ENOENT).
#[allow(
    clippy::too_many_arguments,
    reason = "The item, where it lands, how to resolve a clash, and the per-file accounting a skip updates."
)]
fn find_landing(
    source: &Path,
    dest_path: &Path,
    write_weight: u64,
    ctx: &PerFileCtx<'_>,
    config: &WriteOperationConfig,
    apply_to_all_resolution: &mut ApplyToAll,
    files_done: &mut usize,
    bytes_done: &mut u64,
) -> Result<Landing, WriteOperationError> {
    if !path_exists_or_is_symlink(dest_path) {
        return Ok(Landing::At(dest_path.to_path_buf(), Onto::FreeName));
    }
    let outcome = resolve_conflict(
        source,
        dest_path,
        // `copy_single_item` never sees a directory, and a symlink is a leaf
        // whatever it points at.
        IncomingItem::Leaf,
        config,
        ctx.events,
        ctx.operation_id,
        ctx.state,
        apply_to_all_resolution,
    )?;
    Ok(match outcome {
        ClashOutcome::Land(resolved) => Landing::At(resolved.path, resolved.onto),
        ClashOutcome::Leave(why) => {
            // Skip this file but still count it toward progress
            let verdict = FileVerdict::Skipped(NotLanded::LeftOut(why));
            record_file_done(ctx, source, write_weight, files_done, bytes_done, verdict);
            Landing::LeftOut(verdict)
        }
    })
}

/// Whether an operation that lists what it isn't sure of is about to land at a `dest` on a share the OS
/// mounted. One that stops at its first failure keeps no such list, and nothing is asked.
fn lands_where_an_answer_can_get_lost(state: &WriteOperationState, dest: &Path) -> bool {
    state.carry_on.is_on() && dest.parent().is_some_and(crate::mounted_dates::is_on_a_mounted_share)
}

/// Copies a single file or symlink to its destination.
/// Ensures parent directories exist before copying.
/// Used by both copy and cross-filesystem move operations.
///
/// Note: The parent-directory-creation and conflict-resolution pattern here is similar to
/// `merge_move_directory` in `move_op.rs`. The duplication is intentional: copy has progress
/// tracking, symlink handling, byte counting, strategy selection, and transaction recording
/// that don't apply to same-FS move's simple rename. A shared abstraction would be forced.
#[allow(
    clippy::too_many_arguments,
    reason = "File copy requires passing state through multiple levels"
)]
pub(in crate::transfer) fn copy_single_item(
    source: &Path,
    dest_path: PathBuf,
    // The folder this operation writes under: the destination the person
    // picked, or the staging directory. `dest_path` lies below it, and every
    // level in between must be a real directory (`dest_chain.rs`); the root
    // itself and what's above it may be links.
    dest_root: &Path,
    // `Some` when the write is staged and the caller renames it into place
    // afterwards, so the journal records the final path instead of the staging
    // one. `None` for a plain copy, which writes where it records.
    journal_dest_under: Option<JournalDestUnder<'_>>,
    is_symlink: bool,
    // `write_weight` = the bytes this file contributes to copy's `bytes_total`
    // denominator, which is the write footprint: the file's full `size`, even
    // for a hardlink dupe (a cross-volume copy writes every link in full).
    // Threaded from `FileInfo::size`. Delete dedupes via `progress_bytes`
    // instead; copy never does. See `ScanResult::total_bytes` vs `dedup_bytes`.
    write_weight: u64,
    files_done: &mut usize,
    bytes_done: &mut u64,
    files_total: usize,
    bytes_total: u64,
    state: &Arc<WriteOperationState>,
    events: &dyn OperationEventSink,
    operation_id: &OperationId,
    operation_type: WriteOperationType,
    progress_interval: &Duration,
    config: &WriteOperationConfig,
    transaction: &mut CopyTransaction,
    apply_to_all_resolution: &mut ApplyToAll,
    created_dirs: &mut HashSet<PathBuf>,
    // Maps an intended dest-subtree root to the path it was actually landed at.
    // Populated when a folder→file Rename redirects the incoming folder from
    // `<dest>/name` (a file is there) to `<dest>/name (1)`; every subsequent
    // child of that subtree must follow the redirect. Empty in the common case.
    dir_remap: &mut HashMap<PathBuf, PathBuf>,
    // Dest-subtree roots left out whole, and why. A folder→file clash answered with Skip: the file there
    // stays, and every later child of the incoming folder is skipped without
    // asking again. The person answered for the folder, not for the one child
    // that happened to reach the clash first. Empty in the common case.
    skipped_subtrees: &mut HashMap<PathBuf, NotLanded>,
    // Destinations whose sync `state.barriers` carries (chunked copy's
    // `note_written`) or for which a flush is moot (APFS clonefile / reflink).
    // The end-of-op flush pass skips these so a long chunked batch isn't
    // synced twice. See `durability::flush_created_destinations`.
    data_covered: &mut HashSet<PathBuf>,
    // `Some` when the caller renames what lands here AGAIN (a cross-FS move's
    // staging tree): each file's rename-blocking set (ACL, Locked) goes in here
    // under the path it landed at, for the caller to apply once it's in its
    // final place. Only files that have one get an entry. `None` applies it on
    // landing.
    deferred_landed: Option<&mut HashMap<PathBuf, LandedMetadata>>,
    // What the destination said about links, and the ones left out for it.
    links: &mut LinksLeftOut,
    // The file's row in the transfer tree, opened by the caller. Settled here
    // with the per-file milestone; its byte counter moves per chunk. An `Err`
    // leaves it unsettled, and the caller's drop puts it back to waiting.
    row: &TreeLeaf,
) -> Result<FileVerdict, WriteOperationError> {
    let progress_ctx = PerFileCtx {
        events,
        state,
        operation_id,
        operation_type,
        files_total,
        bytes_total,
        row,
    };

    // Check cancellation
    if state.intent().is_cancelled() {
        log::debug!(
            "copy: cancellation detected op={} files_done={}",
            operation_id,
            *files_done
        );
        return Err(WriteOperationError::Cancelled {
            message: "Operation cancelled by user".into(),
        });
    }

    // Apply any active subtree redirect (folder→file Rename) so the rest of
    // this function — parent creation, conflict resolution, the copy itself —
    // operates on the remapped path. `apply_dir_remap` is a no-op when no
    // ancestor of `dest_path` was redirected (the overwhelmingly common case).
    let mut dest_path = super::apply_dir_remap(&dest_path, dir_remap);

    if let Some(&why) = skipped_subtrees
        .iter()
        .find_map(|(root, why)| dest_path.starts_with(root).then_some(why))
    {
        let _ = fs::symlink_metadata(source).with_path(source)?;
        record_file_done(
            &progress_ctx,
            source,
            write_weight,
            files_done,
            bytes_done,
            FileVerdict::Skipped(why),
        );
        return Ok(FileVerdict::Skipped(why));
    }

    // A name the destination refuses is refused here, before its folders, its
    // conflict check, or its write: a driver that strips it (vfat's trailing
    // period) would otherwise land it on a sibling, or merge a folder into one
    // (`crate::name_rules::DestinationNames`).
    if let Some(verdict) = refuse_a_refused_segment(
        source,
        &dest_path,
        dest_root,
        write_weight,
        &progress_ctx,
        files_done,
        bytes_done,
        skipped_subtrees,
    )? {
        return Ok(verdict);
    }

    if let Some(verdict) = skip_if_left_out(
        source,
        &dest_path,
        dest_root,
        created_dirs,
        write_weight,
        &progress_ctx,
        files_done,
        bytes_done,
        skipped_subtrees,
    )? {
        return Ok(verdict);
    }

    // Ensure parent directories exist
    if let Some(parent) = dest_path.parent().map(Path::to_path_buf)
        && !created_dirs.contains(&parent)
    {
        let parent = parent.as_path();
        // Every level from `dest_root` down to `parent` that exists must be a
        // directory in its own right. ❌ Never `parent.is_dir()`: it follows
        // links, so a LINK standing where an incoming folder lands reads as
        // that folder and the file below is written into the link's target, a
        // folder the user never picked. A real `parent` joins `created_dirs`
        // here, which is what skips this walk for its next file.
        if let Some(blocking) = leaf_in_the_way(dest_root, parent, created_dirs)? {
            // A leaf (a file, or a link whatever it points at) stands where
            // we need a directory: a folder→leaf clash, so resolve it. The
            // pair handed over is the source FOLDER that maps onto
            // `blocking` and the blocking entry itself, so the prompt asks
            // "replace this with this whole folder?" rather than describing
            // the child file that happened to reach the clash first.
            //
            // `apply_resolution` distinguishes the two non-skip outcomes by
            // path: Overwrite returns `path == blocking` (replace in place),
            // Rename returns `path == hold_unique_name(blocking)` (land the
            // incoming folder aside, keep the existing file). We branch on
            // that difference.
            match resolve_conflict(
                &incoming_folder_for(source, &dest_path, &blocking),
                &blocking,
                IncomingItem::Directory,
                config,
                events,
                operation_id,
                state,
                apply_to_all_resolution,
            )? {
                ClashOutcome::Land(resolved) if resolved.path == blocking => {
                    // Folder→leaf OVERWRITE: the dest tree wants a directory at
                    // `blocking` but a file is there (or a link, renamed as the
                    // link). It is renamed aside and a directory stands in its
                    // place, and the TRANSACTION takes
                    // both — the aside, so a rollback or a failure can put the
                    // user's file back, and the directory, so the same reversal can
                    // take it away first. The subtree lands lazily over the
                    // iterations that follow, which is exactly why the aside can't
                    // be dropped here: for most of this operation the directory is
                    // empty and the file is the only thing anybody has.
                    //
                    // Only `blocking` itself is created. Any deeper level `parent`
                    // needs falls to the ordinary create-and-record walk below, so
                    // every directory this copy makes reaches the ledger.
                    let displaced = displace_with_directory(state, &blocking)?;
                    state.carry_on.note_replaced(crate::wire_paths::engine_text(&blocking));
                    narrow_like_its_source(&blocking, &incoming_folder_for(source, &dest_path, &blocking));
                    transaction.record_dir(blocking.clone());
                    state.placed.note(&blocking);
                    created_dirs.insert(blocking.clone());
                    transaction.record_displaced(displaced);
                    log::debug!(
                        "copy: replaced file with directory at {} (type mismatch overwrite)",
                        LogPrivate::dir_path(&blocking)
                    );
                }
                ClashOutcome::Land(resolved) => {
                    // Folder→file RENAME: keep the existing file at `blocking`,
                    // land the incoming folder (and its whole subtree) at the
                    // reserved unique name. `resolved.path` is a 0-byte placeholder
                    // file that `hold_unique_name` reserved; consume it by clearing
                    // it (`removal/placeholder.rs`: only while it's still that) and
                    // creating the directory in its place, which refuses a taken
                    // name. Record the redirect so every later child of this
                    // subtree follows it.
                    let renamed_root = resolved.path;
                    state.scope().host().announce(&renamed_root);
                    resolved.onto.make_way(&renamed_root);
                    let incoming = incoming_folder_for(source, &dest_path, &blocking);
                    create_dir_like_its_source(&renamed_root, &incoming).map_err(|e| WriteOperationError::IoError {
                        path: crate::wire_paths::engine_text(&renamed_root),
                        message: format!("Failed to create renamed directory: {}", e).into(),
                    })?;
                    transaction.record_dir(renamed_root.clone());
                    state.placed.note(&renamed_root);
                    created_dirs.insert(renamed_root.clone());
                    log::debug!(
                        "copy: landing incoming folder at {} (type mismatch rename; existing file {} kept)",
                        LogPrivate::dir_path(&renamed_root),
                        LogPrivate::file_path(&blocking)
                    );
                    dir_remap.insert(blocking.clone(), renamed_root.clone());
                    // Redirect the current item and recompute its parent.
                    dest_path = super::apply_dir_remap(&dest_path, dir_remap);
                }
                ClashOutcome::Leave(why) => {
                    let why = NotLanded::LeftOut(why);
                    // Skip: don't copy this file, nor anything else the
                    // incoming folder holds. Use `write_weight`
                    // (not `metadata.len()`) so the dedup decision baked
                    // in by scan stays consistent across skip paths.
                    let _ = fs::symlink_metadata(source).with_path(source)?;
                    skipped_subtrees.insert(blocking, why);
                    record_file_done(
                        &progress_ctx,
                        source,
                        write_weight,
                        files_done,
                        bytes_done,
                        FileVerdict::Skipped(why),
                    );
                    return Ok(FileVerdict::Skipped(why));
                }
            }
        }

        // Honor any redirect applied above: the child's effective parent may
        // now be the renamed subtree root (folder→file Rename) instead of the
        // original `parent` (which still holds the kept dest file).
        let effective_parent = dest_path.parent().map(Path::to_path_buf);
        let parent = effective_parent.as_deref().unwrap_or(parent);

        if !fs::exists(parent) {
            // Collect directories that don't exist BEFORE creating them
            // (so we know exactly which ones we're creating for rollback)
            let mut dirs_to_create: Vec<PathBuf> = Vec::new();
            let mut dir = parent.to_path_buf();
            while !fs::exists(&dir) && !created_dirs.contains(&dir) {
                dirs_to_create.push(dir.clone());
                match dir.parent() {
                    Some(p) => dir = p.to_path_buf(),
                    None => break,
                }
            }

            // Create them outermost first, each born no wider than the source
            // folder it copies (`folder_metadata.rs`).
            dirs_to_create.reverse();
            let mapping = DirMapping {
                dest_root,
                dest_leaf: &dest_path,
                source_leaf: source,
            };
            create_dirs_like_their_sources(&dirs_to_create, &mapping).map_err(|e| WriteOperationError::IoError {
                path: crate::wire_paths::engine_text(parent),
                message: format!("Failed to create directory: {}", e).into(),
            })?;

            // Record only the directories we actually created, in creation order.
            for created_dir in dirs_to_create {
                transaction.record_dir(created_dir.clone());
                state.placed.note(&created_dir);
                created_dirs.insert(created_dir);
            }
        } else {
            // Standing, and the walk above proved every level below
            // `dest_root`, so this only adds the root itself (the walk never
            // looks at it). Without it every file landing directly in the root
            // re-enters this block and stats the same folder again.
            created_dirs.insert(parent.to_path_buf());
        }
    }

    // Validate the source still exists (and isn't a vanished symlink target).
    // Byte accounting uses `write_weight` (the scan-time size), not a fresh
    // stat, so we only need the existence check here — but the metadata's mtime
    // is the free snapshot the journal records (no extra syscall).
    let source_meta = fs::symlink_metadata(source).with_path(source)?;
    let source_mtime = crate::journal::mtime_secs(&source_meta);

    let file_name = source.file_name().unwrap_or_default();

    if is_symlink {
        // Materializer closure: create the symlink at the target path. A drive
        // that holds no links refuses HERE, typed (`LinksNotSupported`), before
        // anything standing at the destination was touched.
        let source_for_symlink = source.to_path_buf();
        let create_symlink = |target: &Path| -> Result<(), WriteOperationError> {
            // Register the symlink destination with the downloads watcher's
            // ignore set before issuing the syscall; no-ops outside ~/Downloads.
            state.scope().host().announce(target);
            #[cfg(test)]
            if let Some(refusal) = state.scope().link_refusal() {
                return Err(crate::error_classification::classify_link_creation_error(
                    &refusal, target,
                ));
            }
            #[cfg(target_os = "macos")]
            {
                copy_symlink(&source_for_symlink, target)?;
            }
            #[cfg(any(target_os = "linux", target_os = "windows", target_family = "wasm"))]
            {
                use crate::local_disk::platform::{LinkCopyFailure, copy_link};
                copy_link(&source_for_symlink, target).map_err(|failure| match failure {
                    LinkCopyFailure::Read(e) => WriteOperationError::IoError {
                        path: crate::wire_paths::engine_text(&source_for_symlink),
                        message: format!("Failed to read symlink: {}", e).into(),
                    },
                    LinkCopyFailure::Make(e) => crate::error_classification::classify_link_creation_error(&e, target),
                })?;
            }
            Ok(())
        };

        // A drive that can't hold links leaves this one out, and the rest carries
        // on (`links_left_out.rs`), settled before the person is asked about the name.
        if links.refused_at(state, &dest_path, create_symlink) {
            let why = links.leave_out(state, source, &dest_path)?;
            record_file_done(
                &progress_ctx,
                source,
                write_weight,
                files_done,
                bytes_done,
                FileVerdict::Skipped(why),
            );
            return Ok(FileVerdict::Skipped(why));
        }

        let (actual_dest, onto) = match find_landing(
            source,
            &dest_path,
            write_weight,
            &progress_ctx,
            config,
            apply_to_all_resolution,
            files_done,
            bytes_done,
        )? {
            Landing::At(path, onto) => (path, onto),
            Landing::LeftOut(verdict) => return Ok(verdict),
        };

        // Validate destination path length limits
        validate_path_length(&actual_dest).inspect_err(|_| onto.make_way(&actual_dest))?;

        let made = if onto == Onto::Replaced && fs::is_dir(&actual_dest) {
            // File→folder overwrite for the symlink branch: route the existing
            // dest folder through `safe_overwrite_dir`, which puts the folder
            // back when the link is refused and keeps it findable across a crash. The
            // link is made beside the name too, so nothing there is ever cleared for it.
            safe_overwrite_dir(state, &actual_dest, |target| {
                let landing = state.scope().host().announce(target);
                stage_and_land_link(state, landing, Onto::FreeName, create_symlink).map_err(NotMade::Refused)
            })
        } else if onto != Onto::FreeName || lands_where_an_answer_can_get_lost(state, &actual_dest) {
            // Over a file or a link, or on a held name: made beside it, then renamed
            // onto it, so a refused link leaves the person's file as it was. On a mounted share
            // the rename is also what says that nobody knows whether it landed (`not_sure.rs`).
            stage_and_land_link(state, state.scope().host().announce(&actual_dest), onto, create_symlink)
        } else {
            // Nothing there: a link is made in one step, so it can't be partial.
            create_symlink(&actual_dest)
        };
        links.note_answer(&made);
        if let Err(refusal) = made {
            if !matches!(refusal, WriteOperationError::LinksNotSupported { .. }) {
                return Err(refusal);
            }
            let why = links.leave_out(state, source, &dest_path)?;
            record_file_done(
                &progress_ctx,
                source,
                write_weight,
                files_done,
                bytes_done,
                FileVerdict::Skipped(why),
            );
            return Ok(FileVerdict::Skipped(why));
        }

        settle_landed_leaf(
            &progress_ctx,
            transaction,
            journal_dest_under,
            source,
            actual_dest,
            source_mtime,
            onto != Onto::FreeName,
            write_weight,
            files_done,
            bytes_done,
        );
    } else {
        // Handle regular file
        let (actual_dest, onto) = match find_landing(
            source,
            &dest_path,
            write_weight,
            &progress_ctx,
            config,
            apply_to_all_resolution,
            files_done,
            bytes_done,
        )? {
            Landing::At(path, onto) => (path, onto),
            Landing::LeftOut(verdict) => return Ok(verdict),
        };

        // Validate destination path length limits. A name the destination
        // can't hold is one item the person decides about, ❌ never the end of
        // the batch.
        if let Err(e) = validate_path_length(&actual_dest) {
            onto.make_way(&actual_dest);
            return skip_if_refused(
                e,
                source,
                &actual_dest,
                write_weight,
                &progress_ctx,
                files_done,
                bytes_done,
            );
        }

        // Prevent copying a file over itself via symlinks (same node). Only an
        // existing destination can be the source, which is an overwrite: one the
        // OS can't tell apart from the source REFUSES (it might be the source,
        // and the overwrite would truncate it), ❌ never a silent skip that
        // reports the person's Overwrite as done (#1291). `cmdr_fs::file_identity`
        // module docs hold the rule. A Keep-both landing is the free name this
        // copy just reserved (its placeholder), never the source, so only the
        // name that was taken is asked: on a filesystem with no ids, asking the
        // placeholder answered `Unknown` and refused every Keep both. Nor is a
        // link there the source, wherever it leads: the link goes, its target stays.
        let sameness = (actual_dest == dest_path && !is_a_link(&actual_dest))
            .then(|| file_sameness(source, &actual_dest))
            .flatten();
        if sameness == Some(Sameness::Unknown) {
            return Err(WriteOperationError::CantTellIfSameFile {
                path: crate::wire_paths::engine_text(&actual_dest),
            });
        }
        if sameness == Some(Sameness::Same) {
            log::warn!(
                "copy: skipping {}: source and destination resolve to the same file",
                LogPrivate::file_path(source)
            );
            let why = NotLanded::ALREADY_THERE;
            record_file_done(
                &progress_ctx,
                source,
                write_weight,
                files_done,
                bytes_done,
                FileVerdict::Skipped(why),
            );
            return Ok(FileVerdict::Skipped(why));
        }

        // Check cancellation before copy
        if state.intent().is_cancelled() {
            onto.make_way(&actual_dest);
            return Err(WriteOperationError::Cancelled {
                message: "Operation cancelled by user".into(),
            });
        }

        // Register the destination with the downloads watcher's ignore set
        // before issuing the syscall; no-ops outside ~/Downloads. Placed
        // after the cancellation check so a cancel-just-before-write doesn't
        // leak an entry — the 5 s TTL would clean it up anyway, but this
        // keeps the map tighter under cancel-heavy workloads.
        //
        // `stage_and_land_file` registers this path AND its staging temp again
        // (the create lands on the temp, the rename on this name, and the
        // watcher keys on exact paths). Re-registering is a no-op bump, and
        // keeping the call here means the habit survives a strategy that
        // someday doesn't stage.
        let announced_dest = state.scope().host().announce(&actual_dest);

        // Copy file using appropriate strategy (network, safe overwrite, or native)
        // Create progress callback for intra-file progress reporting on network filesystems
        let base_bytes_done = *bytes_done;
        let current_file_name = file_name.to_string_lossy().to_string();
        let last_emit_time = std::cell::Cell::new(crate::rt::now());

        // Mid-file progress credits raw chunk bytes against the write-footprint
        // denominator: a copy writes every byte (including hardlink dupes), so
        // no dedup scaling — the bar tracks actual bytes hitting the disk.
        let progress_cb: ChunkedCopyProgressFn = &|chunk_bytes: u64, _total: u64| {
            // The row's live bytes: one atomic store, ❌ never the tree's lock.
            row.bytes().store(chunk_bytes, std::sync::atomic::Ordering::Relaxed);
            if crate::rt::since(last_emit_time.get()) >= *progress_interval {
                let effective_bytes_done = base_bytes_done + chunk_bytes;
                log::debug!(
                    "copy: emitting chunked progress op={} files={}/{} bytes={}/{}",
                    operation_id,
                    *files_done,
                    files_total,
                    effective_bytes_done,
                    bytes_total
                );
                state.emit_progress_via_sink(
                    events,
                    WriteProgressEvent::new(
                        operation_id,
                        operation_type,
                        WriteOperationPhase::Copying,
                        Some(current_file_name.clone()),
                        *files_done,
                        files_total,
                        effective_bytes_done,
                        bytes_total,
                    ),
                );
                state.scope().status().update(
                    operation_id,
                    WriteOperationPhase::Copying,
                    Some(current_file_name.clone()),
                    *files_done,
                    files_total,
                    effective_bytes_done,
                    bytes_total,
                );
                last_emit_time.set(crate::rt::now());
            }
        };

        let post_landing = if deferred_landed.is_some() {
            PostLanding::HandBack
        } else {
            PostLanding::Apply
        };
        let outcome =
            match copy_file_with_strategy(state, source, announced_dest, onto, post_landing, Some(progress_cb)) {
                Ok(outcome) => outcome,
                // The landing refused the name (`ENAMETOOLONG` from a FAT stick or
                // a mounted share). `stage_and_land_file` took its temp back, so
                // nothing of the file is there. An overwrite never meets one: the
                // name it replaces is one the destination already holds.
                Err(e) => {
                    return skip_if_refused(
                        e,
                        source,
                        &actual_dest,
                        write_weight,
                        &progress_ctx,
                        files_done,
                        bytes_done,
                    );
                }
            };
        if let Some(deferred) = deferred_landed
            && !outcome.handed_back.is_empty()
        {
            deferred.insert(actual_dest.clone(), outcome.handed_back);
        }
        // Byte accounting uses `write_weight` below (matches the scan's
        // `total_bytes` even when a clonefile reports 0 copied bytes), so the
        // strategy's own byte count is intentionally unused here.
        let _ = outcome.bytes;

        // If the strategy already flushed this file (chunked copy) or a flush
        // is moot (APFS clonefile / reflink), record it so the end-of-op flush
        // pass skips it. Strategies that leave bytes in the page cache
        // (Linux `copy_file_range`, the std fallback) are NOT recorded, so the
        // pass `fdatasync`s them before we report complete.
        if outcome.data_covered {
            data_covered.insert(actual_dest.clone());
        }

        // Final accounting credits the full write weight (the file's size).
        // We use `write_weight` rather than the strategy's returned byte count
        // so the per-file milestone matches the scan's `total_bytes` exactly
        // even when a clonefile reports 0 copied bytes.
        settle_landed_leaf(
            &progress_ctx,
            transaction,
            journal_dest_under,
            source,
            actual_dest,
            source_mtime,
            onto != Onto::FreeName,
            write_weight,
            files_done,
            bytes_done,
        );
    }

    Ok(FileVerdict::CarriedOut)
}
