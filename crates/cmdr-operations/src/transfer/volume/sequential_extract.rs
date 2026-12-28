//! One-pass bulk extraction for SEQUENTIAL archive sources (compressed tar /
//! solid 7z), where a per-entry `open_read_stream` would re-decode the whole
//! prefix and make a subtree extract O(n²).
//!
//! `copy_single_path`'s directory branch routes a source whose
//! `Volume::extraction_is_sequential` is `true` here (a compressed tar or solid
//! 7z); every other directory source keeps the per-entry
//! `copy_directory_streaming` walk, so this is zero-regression for random-access
//! sources. See `volume/DETAILS.md` § "One-pass sequential extract" for the
//! full mechanism.
//!
//! ❗ The one place a transfer doesn't start files in tree order: the plan pass
//! walks the tree sorted like every merge, but the data pass lands members in
//! the ARCHIVE's order, because the stream decodes once and decides. A progress
//! row only ever claims its own state, so the tree stays honest; the rows below
//! the active one just aren't necessarily next. `volume/DETAILS.md` §
//! "Processing order".

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use super::super::super::not_sure::UntilSure;
use super::super::super::state::WriteOperationState;
use super::super::super::transfer_tree::NodeId;
use super::super::retry::WaitBudget;
use super::super::staged_write::{Arrival, Arrived, LandingError, Resumed, StagedWrite, announce_app_on};
use super::super::transfer_driver::SourceProgress;
use super::super::volume_outage::{
    self, OutageEnd, OutageFailure, StartedOn, last_look, lost_connection, run_again, wait_to_run_again,
};
use super::failed_item::{Ends, Failed, until_sure};
use super::folder_metadata::{FolderMetadata, SourceFolderDates};
use super::merge::copy_directory_streaming;
use super::merge_ctx::{CreatedPaths, MergeCtx};
use super::merge_leaves::leave_failed_leaf;
use super::piped_file::{PipedFile, landed_at_final_name, unix_seconds};
use super::stoppable_extract::stoppable_extract;
use super::strategy::{LandingName, Replaces, resolve_staging, staging_for};
use super::transfer_error::{AtPath, PathRole, PathedVolumeError, failed_path_text};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::{ExtractStep, Volume, VolumeError};

/// One resolved file write the planning pass records: where the bytes land, and
/// what that does to a file at the name (for a file→file Overwrite
/// safe-replace, the original to swap the temp over once written).
pub(super) struct PlannedWrite {
    pub(super) dest_path: AppPathBuf,
    pub(super) replaces: Replaces,
    /// Whether a conflict resolution picked `dest_path`, which is what the
    /// landing needs to tell its own placeholder from the user's file
    /// (`staged_write.rs::LandingName`).
    pub(super) landing: LandingName,
    /// The member's row in the transfer tree, found by the plan pass's walk.
    pub(super) row: Option<NodeId>,
}

/// The plan the one-pass extractor builds in its first pass and consumes in its
/// second: source file path → resolved destination write. A file the conflict
/// resolver decided to SKIP is simply absent (the data pass drains and drops it).
/// Keyed by the full source path (`archive_path/inner`), matching what the
/// extractor reports per member, so the data pass looks each member up directly.
/// Interior-mutable (like [`CreatedPaths`]) because `copy_directory_streaming`
/// threads it behind a shared `&`.
// DEFAULT-OK: an empty plan is a first pass that hasn't planned a write yet, and an
// absent entry already carries the meaning "skipped".
#[derive(Default)]
pub(super) struct ExtractPlan {
    /// By source path, which is also what the data pass asks the one-pass extract
    /// for: exactly these, so a file the plan skipped or sent through the
    /// per-file pipe (one of unknown length) is never decoded for it.
    writes: Mutex<HashMap<AppPathBuf, PlannedWrite>>,
    /// The folders the planning pass created, stamped only once the data pass
    /// has landed every member in them.
    folder_metadata: Mutex<FolderMetadata>,
}

impl ExtractPlan {
    pub(super) fn record(&self, source: AppPathBuf, write: PlannedWrite) {
        self.writes.lock_ignore_poison().insert(source, write);
    }

    /// Every planned file's source path, for the one-pass extract to serve.
    fn planned_sources(&self) -> Vec<AppPathBuf> {
        self.writes.lock_ignore_poison().keys().cloned().collect()
    }

    /// Hands over the folders the planning pass created, for the data pass to
    /// stamp when it's done.
    pub(super) fn hold_folder_metadata(&self, folders: FolderMetadata) {
        *self.folder_metadata.lock_ignore_poison() = folders;
    }

    /// Removes and returns the planned write for `source_path`, or `None` if the
    /// file was skipped / not part of the subtree. `remove` (not `get`) so a
    /// duplicate archive member with the same path is served once.
    fn take(&self, source_path: &AppPath) -> Option<PlannedWrite> {
        self.writes.lock_ignore_poison().remove(source_path)
    }

    /// Takes every planned file the data pass hasn't got to, by path.
    fn take_the_rest(&self) -> Vec<(AppPathBuf, PlannedWrite)> {
        let mut rest: Vec<_> = self.writes.lock_ignore_poison().drain().collect();
        rest.sort_by_cached_key(|(path, _)| failed_path_text(path));
        rest
    }

    /// The planned file the data pass never got to, first by path so the error
    /// is stable, or `None` once every planned write was taken.
    fn first_undelivered(&self) -> Option<AppPathBuf> {
        let writes = self.writes.lock_ignore_poison();
        writes
            .keys()
            .min_by(|a, b| failed_path_text(a).cmp(&failed_path_text(b)))
            .cloned()
    }
}

/// Extracts a subtree from a SEQUENTIAL source in ONE decode pass, instead of the
/// O(n²) per-file `open_read_stream` re-decode the tree walk would do. Two phases:
///
/// 1. **Plan** — run [`copy_directory_streaming`] in plan mode. This reuses that
///    function's entire merge machinery: it creates the whole destination directory
///    structure (empty dirs included, since it walks the tree), resolves every file
///    conflict (policy, Stop-prompt, apply-to-all latch, type mismatches,
///    safe-replace, Rename reservation), records newly-created dirs in `created`
///    for rollback, and records each surviving file's resolved destination in the
///    plan. It streams no bytes.
/// 2. **Data** — open the one-pass extractor and stream each file the plan kept,
///    in ARCHIVE order, through the destination's `write_from_stream` (safe
///    overwrite, downloads-watcher registration, fsync — all inherited unchanged).
///    Files the plan skipped are let go of. Cancellation is checked between
///    members and between the chunks of a drain.
///
/// Data-safety parity with the per-entry path: dirs and conflicts are resolved by
/// the same `copy_directory_streaming` code, and each byte write goes through the
/// same `write_from_stream` + `StagedWrite` landing as `stream_pipe_file`, so
/// the partial-cleanup, safe-replace, and rollback contracts all carry over.
#[allow(
    clippy::too_many_arguments,
    reason = "Mirrors copy_single_path's argument list; the sequential path needs the same source/dest volumes, paths, state, rollback ledger, progress accounting, and merge context."
)]
pub(super) async fn extract_sequential_subtree(
    source_volume: &Arc<dyn Volume>,
    source_path: &AppPath,
    dest_volume: &Arc<dyn Volume>,
    dest_path: &AppPath,
    state: &Arc<WriteOperationState>,
    created: &CreatedPaths,
    progress: &Arc<SourceProgress>,
    merge: Option<&MergeCtx<'_>>,
    // The source folder's own dates, for `copy_directory_streaming`.
    source_dates: SourceFolderDates,
) -> Result<u64, PathedVolumeError> {
    // Phase 1: build the directory structure + resolve conflicts, recording each
    // file's resolved destination in the plan (no bytes streamed).
    let plan = ExtractPlan::default();
    Box::pin(copy_directory_streaming(
        source_volume,
        source_path,
        dest_volume,
        dest_path,
        state,
        created,
        progress,
        merge,
        Some(&plan),
        source_dates,
    ))
    .await?;

    // Phase 2: one decode pass over exactly the files the plan kept (none left,
    // no pass at all).
    let wanted = plan.planned_sources();
    let mut total_bytes = 0u64;
    if !wanted.is_empty() {
        let opened = source_volume
            .open_sequential_extract(&wanted)
            .await
            .at_source(source_path);
        let landed = match opened {
            Ok(extractor) => {
                land_members(
                    extractor,
                    &plan,
                    source_volume,
                    source_path,
                    dest_volume,
                    state,
                    created,
                    progress,
                    &mut total_bytes,
                )
                .await
            }
            Err(e) => Err(e),
        };
        let ends = Ends {
            state,
            source: source_volume,
            destination: dest_volume,
        };
        // A pass that ended without a file it was asked for ran into damage that read as the archive's end
        // (zeros do, in a tar).
        let landed = landed.and_then(|()| match plan.first_undelivered() {
            Some(missing) if state.carry_on.is_on() => {
                let ended = VolumeError::ArchiveDamaged("The archive ended before this entry".into());
                Err(PathedVolumeError::new(PathRole::Source, &missing, ended))
            }
            _ => Ok(()),
        });
        if let Err(e) = landed
            && !leave_the_rest(ends, &plan, created, progress, &e).await
        {
            return Err(e);
        }
    }

    // ❗ The producer ended cleanly, but a planned file it never delivered would
    // otherwise make this copy "succeed" with that file missing. Fail typed,
    // naming it, so no producer bug (or a member a format can't serve and skips)
    // reads as a finished copy.
    if let Some(missing) = plan.first_undelivered() {
        return Err(VolumeError::NotFound(failed_path_text(&missing))).at_source(&missing);
    }

    // Every member landed, so the folders the planning pass created take their
    // source dates now; a failed or stopped pass returned above and dates none.
    let folders = std::mem::take(&mut *plan.folder_metadata.lock_ignore_poison());
    if created.has_waiting_links() {
        // Making a link bumps its folder's date, so theirs wait for the links.
        created.hold_folders(folders);
    } else {
        folders.stamp(source_volume, dest_volume, state).await;
    }

    Ok(total_bytes)
}

/// The one stream broke with `error`, so every file still in `plan` can't be read: each goes on the
/// list of an operation that carries on past a failure (`../../carry_on.rs`), which then ends as this
/// one. `false`: the failure stands, damage in the archive being the only one this is about.
async fn leave_the_rest(
    ends: Ends<'_>,
    plan: &ExtractPlan,
    created: &CreatedPaths,
    progress: &Arc<SourceProgress>,
    error: &PathedVolumeError,
) -> bool {
    if !ends.state.carry_on.is_on() || !matches!(error.error, VolumeError::ArchiveDamaged(_)) {
        return false;
    }
    for (member, planned) in plan.take_the_rest() {
        // Named by the member, ❌ not by the one the stream broke in.
        let its_own = PathedVolumeError::new(PathRole::Source, &member, error.error.clone());
        if !leaves_member_out(ends, created, progress, &member, &planned, &its_own).await {
            return false;
        }
    }
    let stopped = error.clone().into_write_error();
    ends.state.carry_on.note_broken_archive(stopped);
    true
}

/// The data pass: lands each member `extractor` yields that `plan` kept, in
/// ARCHIVE order, through the destination's `write_from_stream`, draining the
/// rest. Adds the bytes landed to `total_bytes`, whatever it answers.
///
/// A member that fails on its own goes on the list of an operation that carries on past a failure, and
/// the pass goes on. One whose bytes didn't decode ends as that failure once the pass is through, since
/// the reader has nothing to yield after it ([`leave_the_rest`] takes it from there).
#[allow(
    clippy::too_many_arguments,
    reason = "The data pass needs the extractor, the plan, both volumes, the op state, the rollback ledger, and the progress accounting; a struct would only rename them."
)]
pub(super) async fn land_members(
    extractor: Box<dyn cmdr_fs::volume::SequentialExtract>,
    plan: &ExtractPlan,
    source_volume: &Arc<dyn Volume>,
    source_path: &AppPath,
    dest_volume: &Arc<dyn Volume>,
    state: &Arc<WriteOperationState>,
    created: &CreatedPaths,
    progress: &Arc<SourceProgress>,
    total_bytes: &mut u64,
) -> Result<(), PathedVolumeError> {
    let ends = Ends {
        state,
        source: source_volume,
        destination: dest_volume,
    };
    let mut damage = None;
    let mut extractor = stoppable_extract(extractor, &state.stop_work);
    loop {
        let step = extractor.step().await.at_source(source_path)?;
        if step == ExtractStep::Done {
            break;
        }
        // The cooperative boundary: between members, and between the chunks of
        // a drain (a solid prefix nobody wants), so a pause lands within a chunk
        // there too. A stop ends the wait for one (`stoppable_extract.rs`). One
        // decode pass can't be re-entered, so this is the only place the extract
        // can stop.
        if state.stop_or_park_async().await {
            return Err(VolumeError::Cancelled("Operation cancelled by user".into())).at_source(source_path);
        }
        let ExtractStep::File(file) = step else {
            continue;
        };
        // Not in the plan ⇒ the file was skipped by conflict resolution (or isn't
        // wanted). Moving on lets it go; the next step skips its bytes.
        // The member's path as the plan and the read watch key it, crossed once.
        let member_path = &file.source_path;
        let Some(planned) = plan.take(&file.source_path) else {
            continue;
        };

        // Stage the write on a `.cmdr-tmp-*` sibling unless the destination
        // publishes every write whole (`resolve_staging`), so a killed extract
        // leaves nothing at a final name; an overwrite's lands delete-first
        // (`Replaces::Swap`). Same contract as `stream_pipe_file`; unlike it, a sequential
        // source can't be re-read, so a destination that can't land a staged write
        // fails the extract instead of falling back.
        let length = cmdr_fs::volume::StreamLength::Known(file.size);
        let in_one_request = dest_volume.write_is_single_shot(length).await;
        let staging = resolve_staging(
            staging_for(&planned.replaces, planned.landing),
            dest_volume.publishes_writes_whole(),
        );
        // Register the destination before the write, exactly as `stream_pipe_file`
        // does (covers a Downloads-landing local dest; a no-op for MTP/SMB).
        let announced_dest = announce_app_on(state.scope().host(), &**dest_volume, &planned.dest_path);
        let dest_path = &planned.dest_path;
        let until_sure = until_sure(state, member_path, dest_path);
        let staged = StagedWrite::begin(state, &**dest_volume, announced_dest, staging);
        // The member reports its own mode off the archive's index; an extract
        // adds the archive's quarantine to its xattrs (`extract_quarantine.rs`).
        // A member that fails to decode comes back as the WRITE's error; the
        // watch is what still names the archive for it.
        let (stream, source_reads) = super::source_reads::watch(
            extractor.current_stream(),
            member_path,
            length,
            state.byte_budget(),
            Some(&state.stop_work),
        );
        let stream = super::extract_quarantine::quarantine_stream(state, source_volume, stream);
        let source_modified = unix_seconds(stream.modified_at());
        let lost = super::super::super::metadata_losses::file_losses(&**source_volume, &**dest_volume, &*stream);
        // One decode pass means one member at a time, but this member still
        // takes a leaf handle of its own: it is what carries its bytes on the
        // bar while it writes, and what takes them back off if the write fails.
        let leaf = progress.begin_leaf(planned.row);
        let on_chunk = |progress: cmdr_fs::volume::StreamWriteProgress| leaf.on_chunk(progress.bytes_written);
        let arrived = staged
            .write(&**dest_volume, in_one_request, length, stream, &on_chunk)
            .await;
        let arrived = match arrived {
            Ok(arrived) => arrived,
            Err(failure) => {
                staged.abandon(dest_volume).await;
                let error = source_reads.label(failure.error, member_path, dest_path);
                if !leaves_member_out(ends, created, progress, member_path, &planned, &error).await {
                    return Err(error);
                }
                if matches!(error.error, VolumeError::ArchiveDamaged(_)) {
                    damage.get_or_insert(error);
                }
                continue;
            }
        };
        let wrote_to = match arrived.is_landed() {
            true => dest_path,
            false => staged.target_app(),
        };
        let landed = landed_at_final_name(&arrived.written, wrote_to, dest_path);
        let Arrived {
            written,
            arrival,
            restamp,
        } = arrived;
        let settled_later = match land_member(state, dest_volume, staged, (arrival, written.bytes), dest_path).await {
            Ok(settled_later) => settled_later,
            Err(error) if leaves_member_out(ends, created, progress, member_path, &planned, &error).await => continue,
            Err(error) => return Err(error),
        };
        // A landing settled after a cut may have come before the file's dates.
        let lost = match restamp.filter(|_| settled_later) {
            Some(stamp) => lost.union(stamp.put_on(&**dest_volume, dest_path).await),
            None => lost,
        };
        state.placed.note_app(&planned.dest_path);
        until_sure.map(UntilSure::landed);
        // Landed, so the ` (N)` placeholder the plan pass reserved here is filled.
        // Every one this pass never reaches (a failure, a cancel between members)
        // stays on the op's ledger for the post-loop to take back
        // (`naming.rs::take_back_unfilled_reservations`).
        state.claimed_names.release_placeholder(&planned.dest_path);
        // What the destination refused on the way joins what its caps couldn't
        // hold.
        state.metadata_losses.note_file(lost.union(written.refused()));
        let bytes = written.bytes;

        // A landed overwrite is recorded the way `merge_leaves.rs::copy_leaf` records
        // it: an op that overwrote isn't rollbackable, and the journal can only
        // say so if it's told.
        if planned.replaces.overwrites() {
            created.record_overwrite();
        }
        created.record_landing(member_path, &planned.dest_path);
        created.record_file(
            planned.dest_path,
            PipedFile {
                bytes,
                landed,
                source_modified,
                unsynced: written.is_unsynced(),
            },
        );
        *total_bytes += bytes;
        leaf.complete(bytes);
    }
    damage.map_or(Ok(()), Err)
}

/// Whether the pass goes on without one member that failed (`failed_item.rs`).
async fn leaves_member_out(
    ends: Ends<'_>,
    created: &CreatedPaths,
    progress: &Arc<SourceProgress>,
    member: &AppPath,
    planned: &PlannedWrite,
    error: &PathedVolumeError,
) -> bool {
    let failed = Failed {
        source: member,
        dest: &planned.dest_path,
        is_folder: false,
        files: 1,
        is_uncounted: false,
        replaces: planned.replaces.overwrites(),
    };
    if !ends.leaves_out(failed, error).await {
        return false;
    }
    leave_failed_leaf(created, progress, member.to_owned(), 0, planned.row);
    true
}

/// Gives one member's written temp its name, riding out an outage the landing
/// meets the way `stream_pipe_file` does: a step the transport cut off waits
/// for the destination (or, on a phone or a disk, gets two quick tries), then settles what it did and lands what's left
/// (`staged_write::CutOffLanding`).
///
/// ❗ A one-pass decode can't run the member again, so whatever would run the
/// file again fails it here instead, and with no source to compare a gone temp
/// against, a cleared-way landing whose temp is gone ❌ never counts as landed.
///
/// Answers whether the landing was cut off and settled later.
async fn land_member(
    state: &Arc<WriteOperationState>,
    dest_volume: &Arc<dyn Volume>,
    staged: StagedWrite,
    (arrival, bytes): (Arrival, u64),
    dest_path: &AppPath,
) -> Result<bool, PathedVolumeError> {
    let volumes = [dest_volume];
    let mut started_on = StartedOn::now(&volumes);
    let mut cut_off = match staged.arrive(arrival, dest_volume, bytes).await {
        Ok(()) => return Ok(false),
        Err(LandingError::Failed(failure)) => return Err(PathedVolumeError::from_landing(failure, dest_path)),
        Err(LandingError::CutOff(cut_off)) => cut_off,
    };
    let budget = WaitBudget::new();
    loop {
        let ended = match cut_off.can_be_settled_now() {
            true => OutageEnd::Back,
            false => wait_to_run_again(state, &volumes, cut_off.error(), &volumes, &started_on, &budget).await,
        };
        if ended != OutageEnd::Back {
            let lost = lost_connection(ended, cut_off.error(), &volumes);
            // Dropped, what's in the balance stays recorded for the volume's next arrival.
            let unanswered = cut_off.error().clone();
            let given_up = last_look(state, ended, cut_off.give_up(dest_volume)).await;
            return match given_up.unwrap_or_else(|| Err(unanswered.into())) {
                Ok(()) => Ok(true),
                Err(_) if ended == OutageEnd::Cancelled => Err(volume_outage::cancelled()).at_destination(dest_path),
                Err(failure) => Err(PathedVolumeError::from_landing(failure, dest_path).with_lost_connection(lost)),
            };
        }
        started_on = StartedOn::now(&volumes);
        let resumed = run_again(state, cut_off.resume(dest_volume, None)).await;
        match resumed.unwrap_or(Resumed::Stopped) {
            Resumed::Landed => return Ok(true),
            Resumed::RunAgain(error) => return Err(error).at_destination(dest_path),
            Resumed::Failed(failure) => return Err(PathedVolumeError::from_landing(failure, dest_path)),
            Resumed::Stopped => return Err(volume_outage::cancelled()).at_destination(dest_path),
            Resumed::CutOff(again) => cut_off = again,
        }
    }
}
