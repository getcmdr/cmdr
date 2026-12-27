//! Remote zip edits: pull the `.zip` local, edit it with the SAME local
//! [`ArchiveMutator`](cmdr_archive::mutator), upload the result under a remote
//! temp name, then swap it into place.
//!
//! ## Why pull-local
//!
//! The `zip` crate's `raw_copy_file` (retained entries copied verbatim, no
//! recompress) needs a `Read + Seek` source, which async ranged reads can't give
//! it. So a remote edit downloads the old archive to a LOCAL temp, runs the
//! ordinary local mutator against it, and uploads the whole rewritten file. The
//! pull is the honest cost (O(archive) network). An edit that only added
//! uploads just its tail over a server-side copy of the original instead of the
//! whole archive (`remote_tail.rs`).
//!
//! ## Data-safety contract (the whole point of this module)
//!
//! The remote ORIGINAL is byte-for-byte untouched until the very last swap:
//!
//! - **Pull** reads the remote `.zip`; it writes nothing remote.
//! - **Apply** rewrites only the LOCAL temp (the mutator's own temp+rename).
//! - **Upload** streams the edited temp to a NEW remote name
//!   (`foo.zip.cmdr-tmp-<uuid>`); the original keeps its name and bytes.
//! - **Swap** is the only step that changes the original. It's a staged
//!   write's swap landing (`StagedWrite::begin_over_original`, the copy
//!   engine's file→file Overwrite): delete the original, then rename the temp
//!   into place, ❌ never a rename onto a live name (MTP would DUPLICATE). From
//!   the delete on, the uploaded temp may be the only copy, so it's recorded as
//!   a landing first and ❌ never thrown away: a failed rename rescues it out of
//!   temp space, and a crash leaves it for the sweep that finishes the landing.
//!
//! **The swap replaces only the zip that was pulled** ([`OriginalLook`]): one
//! somebody saved, moved, or deleted meanwhile stays, and the edit ends with
//! `ArchiveChangedMeanwhile`. `DETAILS.md` § "Another app saves the zip during an
//! edit".
//!
//! **A dropped share is waited for** (`transfer/volume_outage.rs`), at every
//! step: the pull runs again, the upload runs again from the local copy, and a
//! swap step the transport cut off settles what the server did once the share
//! is back (`CutOffLanding`), comparing the archive against the local copy.
//! A wait that gives up says "Lost the connection to {server}".
//!
//! A cancel at ANY point before the swap's delete leaves the remote original
//! intact (the local temp and any partial remote temp are cleaned up). Pinned by
//! `remote_tests` and `remote_outage_tests`.

use cmdr_fs::app_path::{AppName, AppPath, AppPathBuf, PathArithmetic};
use std::ops::ControlFlow;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

#[cfg(not(target_family = "wasm"))]
use tokio::io::AsyncWriteExt;

use super::super::in_flight_temps;
use super::super::journal;
use super::super::scratch_dir::ScratchDir;
use super::super::state::WriteOperationState;
use super::super::transfer::StagedWrite;
use super::super::transfer::original_look::OriginalLook;
use super::super::transfer::retry::WaitBudget;
use super::super::transfer::staged_write::announce_app_on;
use super::super::transfer::staged_write::{LandingError, LandingSource, Resumed};
use super::super::transfer::volume::{ListedName, PathRole, label_of};
use super::super::transfer::volume_outage::{
    OutageEnd, StartedOn, last_look, lost_connection, run_again, wait_to_run_again,
};
use super::super::types::WriteOperationError;
use super::edit_error::{EditError, changed_meanwhile};
use super::outage_wait::{
    Next, StepError, clear_stage, first_or_again, landing_failure, rerun_through_outages, wait_out,
};
use super::remote_tail::{
    RemoteCommit, RemoteCommitProgress, RemoteProgressObserver, TailJob, TailUpload, can_commit_lean, upload_tail,
};
use cmdr_archive::mutator::TailRewrite;
use cmdr_fs::log_error::LogError;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::{Volume, VolumeError, VolumeId};
use cmdr_operation_log::types::NotRollbackableReason;

/// `foo.zip` uploads as the same-directory sibling `foo.zip.cmdr-tmp-<uuid>`, the
/// app-wide scratch name (shortened when it wouldn't fit), minted by the staged
/// write. The same module names the prefix that matches stale leftovers, so the
/// two can't drift.
use cmdr_fs::staging::temp_sibling_prefix;

/// The minimum age a remote `<archive>.cmdr-tmp-*` leftover must reach before the
/// next edit of the same archive reaps it. Deliberately generous: unlike the LOCAL
/// reap (edits of one archive serialize on the parent lane, so any local leftover
/// is always an abandoned build), a remote share is multi-machine, so a temp with
/// this exact shape may be a LIVE upload from another Cmdr instance mid-flight. The
/// threshold must comfortably exceed the longest plausible single-archive upload
/// (tens of GB over a slow link still finishes in well under a day) plus clock skew
/// between this machine and the remote's mtime clock (SMB reports server mtime, MTP
/// the device's). A leftover is harmless while it waits (the original is intact and
/// the temp holds the fully-uploaded NEW bytes), so erring long costs almost
/// nothing; erring short risks deleting a legitimate in-flight upload. See the
/// module docs and `archive_edit/DETAILS.md` § "Remote edit".
const REMOTE_TEMP_REAP_MIN_AGE: Duration = Duration::from_secs(24 * 60 * 60);

/// Runs a local plan+apply closure against a REMOTE archive by pulling it to a
/// local temp first and uploading+swapping after. `plan_and_apply` is exactly the
/// closure the local path runs (it plans against, and mutates, the path it's
/// given) — here it's handed the LOCAL working copy, so planning reads the pulled
/// bytes and the mutator rewrites the pulled file.
///
/// The closure runs on the blocking pool (it decompresses/compresses/fsyncs); the
/// pull, upload, and swap are async I/O against the parent volume.
///
/// `parent_volume_id` is the parent's registered id: the swap records its temp
/// in that volume's path space (`StagedWrite::begin_over_original`), which is
/// what keeps a swap a crash or an outage cut off finishable by the volume's
/// next sweep.
///
/// `pub(crate)` so the live-SMB and MTP integration suites can drive it directly
/// against a real remote volume.
pub async fn pull_apply_upload_swap<T, F>(
    parent: Arc<dyn Volume>,
    parent_volume_id: &VolumeId,
    archive_path: AppPathBuf,
    state: Arc<WriteOperationState>,
    commit: RemoteCommit,
    plan_and_apply: F,
) -> Result<T, EditError>
where
    F: FnOnce(&Path) -> Result<T, EditError> + Send + 'static,
    T: Send + 'static,
{
    if state.intent().is_cancelled() {
        return Err(EditError::Cancelled);
    }
    // The edit rewrites the archive in place and no undo can reverse that
    // (`ZipEditUnsupported`, noted below at the swap). An operation told it's fully
    // rollbackable refuses here, before it pulls a byte, so it has done nothing beyond undo.
    if state.requires_rollbackable() {
        return Err(EditError::Op(WriteOperationError::DestinationExists {
            path: archive_path.wire().into_owned(),
        }));
    }

    // Reap any stale upload temp left on the remote by a prior crash between an
    // upload and its swap. Mirrors the local mutator's start-of-edit sibling reap,
    // but age-gated (see `reap_remote_temps`). Best-effort and non-blocking: it
    // never fails or delays the edit.
    reap_remote_temps(&state, parent.as_ref(), parent_volume_id, &archive_path).await;

    // A private local scratch dir; its `Drop` removes the working copy however we
    // leave this function (success, error, or cancel).
    let scratch = ScratchDir::new("cmdr-remote-archive-edit").map_err(|e| io_op("scratch dir", &e.to_string()))?;
    // allowed-std-join: the local scratch dir
    let working = scratch.path().join("archive.zip");

    // 1) Pull the remote `.zip` to the local working copy (streamed, cancelable).
    //    A read, so a dropped share is waited for and the pull runs again.
    let pulled = rerun_through_outages(&state, &[&parent], &archive_path, || {
        pull_the_zip_as_it_is(parent.as_ref(), &archive_path, &working, commit.since, &state)
    })
    .await?;

    // 2) Plan + apply on the local working copy. The mutator's temp+rename commits
    //    the edit onto `working`; a cancel/fault leaves `working` as the pulled
    //    original (its own temp abandoned) — nothing remote has changed yet.
    let working_for_blocking = working.clone();
    let applying = state
        .scope()
        .host()
        .runtime()
        .spawn_blocking(move || plan_and_apply(&working_for_blocking));
    let value = match applying.await {
        Ok(result) => result?,
        Err(join) => return Err(io_op(&crate::wire_paths::engine_text(&working), &join.to_string())),
    };

    if state.intent().is_cancelled() {
        return Err(EditError::Cancelled);
    }

    // An edit that changed nothing has nothing to upload: the original stays as it is.
    // Originals that go because the zip has them ask it once more, as a swap would.
    if commit.landed.is_unchanged() {
        if commit.landed.lets_originals_go() {
            rerun_through_outages(&state, &[&parent], &archive_path, || {
                refuse_unless_still(parent.as_ref(), &archive_path, pulled)
            })
            .await?;
        }
        return Ok(value);
    }

    // 3+4) Upload the edited local copy under a remote TEMP name, then swap it into
    //       place — the only step that touches the original. See `place_local_file`.
    //       An edit that only added uploads just its tail over a server-side copy
    //       of the original (`remote_tail.rs`).
    let upload = Upload {
        local_file: &working,
        lean: commit.landed.lean_append(),
        over: pulled,
    };
    place_local_file(
        &parent,
        parent_volume_id,
        upload,
        &archive_path,
        &state,
        commit.progress.as_ref(),
    )
    .await?;

    Ok(value)
}

/// Durably places a LOCAL file at a REMOTE path via the SAME upload-to-temp + swap
/// discipline a remote edit commits with: stream the local file to a
/// `.cmdr-tmp-<uuid>` sibling, then swap it into place. The remote target keeps its
/// old bytes until the swap, so a cancel/fault before the swap leaves it untouched
/// with no torn file. This is `pull_apply_upload_swap`'s commit.
///
/// A dropped share is waited for: an upload it cut off runs again from the local
/// file, and a swap step it cut off is settled against the local file once the
/// share is back ([`swap_into_place`]). One outage cap covers both, as for one
/// file of a copy.
async fn place_local_file(
    parent: &Arc<dyn Volume>,
    parent_volume_id: &VolumeId,
    upload: Upload<'_>,
    remote_path: &AppPath,
    state: &Arc<WriteOperationState>,
    progress: Option<&RemoteProgressObserver>,
) -> Result<(), EditError> {
    let local_file = upload.local_file;
    // Tried once, on the first attempt: a decline, a cut-off swap, or an
    // outage uploads the whole archive, with its outage waits.
    let mut lean = upload.lean.filter(|_| can_commit_lean(parent.as_ref()));
    let size = cmdr_fs::disk::metadata(local_file)
        .map_err(|e| io_op(&crate::wire_paths::engine_text(local_file), &e.to_string()))?
        .len();
    // The working copy as the local volume below addresses it: its native path, read at
    // the native row door (the OS spelled it, so its text is kept as given).
    let local_app = crate::wire_paths::os_reported(local_file).ok_or_else(|| {
        io_op(
            &crate::wire_paths::engine_text(local_file),
            "the working copy has no path the local disk reads",
        )
    })?;
    // A `LocalVolume` gives us a streaming reader over the local working file
    // (the same primitive the cross-volume copy engine uses for a local source),
    // and is what a settled swap compares the remote archive against.
    let local: Arc<dyn Volume> =
        crate::local_disk::folder_volume("archive-upload", "/", state.scope().host().volume_host().clone());
    let volumes = [parent];
    let budget = WaitBudget::new();
    loop {
        if state.intent().is_cancelled() {
            return Err(EditError::Cancelled);
        }
        // A fresh uuid each attempt, so a leftover from a crashed prior edit (an
        // abandoned upload; the original is intact) is never mistaken for this one.
        let target = announce_app_on(state.scope().host(), parent.as_ref(), remote_path);
        let staged =
            StagedWrite::begin_over_original(state, parent.as_ref(), target, parent_volume_id).only_over(upload.over);
        let started_on = StartedOn::now(&volumes);
        if let Some(rewrite) = lean.take() {
            let job = TailJob {
                parent,
                staged: &staged,
                archive_path: remote_path,
                working: local_file,
                rewrite,
                state,
                progress,
            };
            match upload_tail(&job).await {
                TailUpload::Uploaded => {}
                TailUpload::Cancelled => {
                    staged.abandon(parent).await;
                    return Err(EditError::Cancelled);
                }
                TailUpload::Declined => {
                    staged.abandon(parent).await;
                    // Asked before a whole archive uploads for nothing. A stat that fails
                    // says nothing yet: the swap asks again.
                    let now = parent.get_metadata(remote_path).await;
                    if now.is_ok_and(|now| !upload.over.is_still(&now)) {
                        return Err(changed_meanwhile(remote_path));
                    }
                    continue;
                }
            }
        } else if let Err(failed) = first_or_again(
            state,
            &budget,
            upload_archive(
                parent,
                &local,
                (local_file, &local_app),
                size,
                &staged,
                remote_path,
                state,
                progress,
            ),
        )
        .await?
        {
            let next = wait_out(state, failed, &volumes, &started_on, &budget, remote_path).await;
            // The partial upload goes once the share can take the delete, so
            // after the wait; one it can't take stays recorded for the sweep.
            clear_stage(state, staged, parent, &next).await;
            match next {
                Next::Again => continue,
                Next::Stop(ended) => return Err(ended),
            }
        }
        // A user can cancel while the backend closes the completed upload, after
        // its final progress callback but before publication. The temp is ours;
        // remove it and leave the target untouched instead of turning that cancel
        // into a successful swap.
        if state.intent().is_cancelled() {
            staged.abandon(parent).await;
            return Err(EditError::Cancelled);
        }
        // An archive edit is never rollbackable, for its own reason. Noted
        // first, it's the one the journal keeps: the swap's delete of the
        // original notes `Overwrote`, which would word the refusal as a copy's.
        journal::note_not_rollbackable(state.scope(), NotRollbackableReason::ZipEditUnsupported);
        let source = LandingSource {
            volume: &local,
            path: &local_app,
        };
        match swap_into_place(parent, staged, size, source, remote_path, state, &budget).await {
            Swapped::Landed => return Ok(()),
            Swapped::UploadAgain => continue,
            Swapped::Ended(ended) => return Err(ended),
        }
    }
}

/// What [`place_local_file`] uploads: the edited local copy, and, when the
/// edit was a lean append, what it kept of the original, so only the tail
/// crosses the network.
struct Upload<'a> {
    local_file: &'a Path,
    lean: Option<TailRewrite>,
    /// The archive it was made from, the only one it may replace.
    over: OriginalLook,
}

/// Pulls the archive, with how it looked: before the first byte and after the
/// last, so a copy half old and half new is never edited. `since`: how it looked
/// to a step before this edit that the edit relies on.
async fn pull_the_zip_as_it_is(
    parent: &dyn Volume,
    remote_path: &AppPath,
    local_working: &Path,
    since: Option<OriginalLook>,
    state: &WriteOperationState,
) -> Result<OriginalLook, StepError> {
    let before = parent.get_metadata(remote_path).await;
    let before = before.map_err(|e| StepError::at(remote_path, PathRole::Source, e))?;
    let look = OriginalLook::of(&before);
    if since.is_some_and(|since| !since.is_still(&before)) {
        return Err(StepError::Ended(changed_meanwhile(remote_path)));
    }
    pull_archive(parent, remote_path, local_working, state).await?;
    refuse_unless_still(parent, remote_path, look).await?;
    Ok(look)
}

/// One stat of the archive: refuses when it isn't provably the one `look` describes.
async fn refuse_unless_still(parent: &dyn Volume, remote_path: &AppPath, look: OriginalLook) -> Result<(), StepError> {
    match parent.get_metadata(remote_path).await {
        Ok(now) if look.is_still(&now) => Ok(()),
        Ok(_) | Err(VolumeError::NotFound(_)) => Err(StepError::Ended(changed_meanwhile(remote_path))),
        Err(e) => Err(StepError::at(remote_path, PathRole::Source, e)),
    }
}

/// Streams the remote `.zip` to a local file, checking cancel between chunks.
/// Nothing remote is written. `fsync`s the local copy so the subsequent parse
/// sees complete bytes even under memory pressure. Truncates the local file
/// first, so a pull that runs again after an outage starts clean.
#[cfg(not(target_family = "wasm"))]
async fn pull_archive(
    parent: &dyn Volume,
    remote_path: &AppPath,
    local_working: &Path,
    state: &WriteOperationState,
) -> Result<(), StepError> {
    let local_error =
        |e: std::io::Error| StepError::Ended(io_op(&crate::wire_paths::engine_text(local_working), &e.to_string()));
    let remote_error = |e: VolumeError| StepError::at(remote_path, PathRole::Source, e);
    let mut stream = parent.open_read_stream(remote_path).await.map_err(remote_error)?;
    let mut file = tokio::fs::File::create(local_working).await.map_err(local_error)?;

    while let Some(chunk) = stream.next_chunk().await {
        if state.intent().is_cancelled() {
            return Err(StepError::Ended(EditError::Cancelled));
        }
        let chunk = chunk.map_err(remote_error)?;
        file.write_all(&chunk).await.map_err(local_error)?;
    }
    file.flush().await.map_err(local_error)?;
    file.sync_all().await.map_err(local_error)?;
    Ok(())
}

/// The browser build has no local disk to pull a working copy onto (and archive
/// edits refuse before they get here on a host without one).
#[cfg(target_family = "wasm")]
async fn pull_archive(
    _parent: &dyn Volume,
    _remote_path: &AppPath,
    local_working: &Path,
    _state: &WriteOperationState,
) -> Result<(), StepError> {
    Err(StepError::Ended(io_op(
        &crate::wire_paths::engine_text(&local_working),
        "no local disk",
    )))
}

/// Uploads the edited local copy to the staged write's temp via
/// `write_from_stream` (streamed, never whole-buffered). The caller abandons
/// the staged write on any failure, which removes the partial.
#[allow(
    clippy::too_many_arguments,
    reason = "one upload: both ends, the staged write, its size, the path it reports, and its progress"
)]
async fn upload_archive(
    parent: &Arc<dyn Volume>,
    local: &Arc<dyn Volume>,
    (local_working, local_app): (&Path, &AppPath),
    size: u64,
    staged: &StagedWrite,
    remote_path: &AppPath,
    state: &WriteOperationState,
    progress_observer: Option<&RemoteProgressObserver>,
) -> Result<(), StepError> {
    let stream = local
        .open_read_stream(local_app)
        .await
        .map_err(|e| StepError::Ended(io_op(&crate::wire_paths::engine_text(local_working), &e.to_string())))?;

    if let Some(observer) = progress_observer {
        observer(RemoteCommitProgress::Transferring {
            bytes_done: 0,
            bytes_total: size,
        });
    }
    let progress = |progress: cmdr_fs::volume::StreamWriteProgress| {
        let written = progress.bytes_written;
        let total = size;
        if let Some(observer) = progress_observer {
            if written >= total {
                observer(RemoteCommitProgress::Finishing);
            } else {
                observer(RemoteCommitProgress::Transferring {
                    bytes_done: written,
                    bytes_total: total,
                });
            }
        }
        if state.intent().is_cancelled() {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    };

    let written = match parent
        .write_from_stream(
            staged.target_app(),
            staged.write_mode(),
            cmdr_fs::volume::StreamLength::Known(size),
            stream,
            &progress,
        )
        .await
    {
        // The upload's device barrier before the swap trusts it
        // (`Volume::flush_writes`; nothing on a remote backend).
        Ok(written) => parent.flush_writes().await.map(|_| written),
        Err(err) => Err(err),
    };
    match written {
        Ok(_) => {
            if let Some(observer) = progress_observer {
                observer(RemoteCommitProgress::Finishing);
            }
            Ok(())
        }
        Err(_) if state.intent().is_cancelled() => Err(StepError::Ended(EditError::Cancelled)),
        Err(err) => Err(StepError::at(remote_path, PathRole::Destination, err)),
    }
}

/// What the swap came to.
enum Swapped {
    /// The edited archive is at its name.
    Landed,
    /// Nothing proves the swap landed and no whole temp is left to land: upload
    /// the local copy again.
    UploadAgain,
    Ended(EditError),
}

/// Swaps the uploaded temp into the original's place, the ONLY step that
/// changes the remote original: the staged write's swap landing (delete the
/// original, then rename the temp onto its name; see the module docs).
///
/// A step the transport cut off waits for the share, then settles what the
/// server did (`CutOffLanding::resume`, the bytes compared against the local
/// copy, `source`) and lands what's left. A wait that ends without the share
/// gives the landing up under the refusal rules: from the delete on, the temp
/// is rescued out of temp space or kept recorded as a landing, ❌ never thrown
/// away.
async fn swap_into_place(
    parent: &Arc<dyn Volume>,
    staged: StagedWrite,
    size: u64,
    source: LandingSource<'_>,
    archive_path: &AppPath,
    state: &Arc<WriteOperationState>,
    budget: &WaitBudget,
) -> Swapped {
    let volumes = [parent];
    let mut started_on = StartedOn::now(&volumes);
    let mut cut_off = match staged.commit(parent, size).await {
        Ok(()) => return Swapped::Landed,
        Err(LandingError::Failed(failure)) => return Swapped::Ended(landing_failure(archive_path, failure, None)),
        Err(LandingError::CutOff(cut_off)) => cut_off,
    };
    loop {
        let ended = wait_to_run_again(state, &volumes, cut_off.error(), &volumes, &started_on, budget).await;
        if ended != OutageEnd::Back {
            let lost = lost_connection(ended, cut_off.error(), &volumes);
            // Dropped, what's in the balance stays recorded for the share's next arrival.
            let unanswered = cut_off.error().clone();
            let given_up = last_look(state, ended, cut_off.give_up(parent)).await;
            return match given_up.unwrap_or_else(|| Err(unanswered.into())) {
                Ok(()) => Swapped::Landed,
                Err(_) if ended == OutageEnd::Cancelled => Swapped::Ended(EditError::Cancelled),
                Err(failure) => Swapped::Ended(landing_failure(archive_path, failure, lost)),
            };
        }
        started_on = StartedOn::now(&volumes);
        let resumed = run_again(state, cut_off.resume(parent, Some(source))).await;
        match resumed.unwrap_or(Resumed::Stopped) {
            Resumed::Landed => return Swapped::Landed,
            Resumed::RunAgain(_) => return Swapped::UploadAgain,
            Resumed::Failed(failure) => return Swapped::Ended(landing_failure(archive_path, failure, None)),
            Resumed::Stopped => return Swapped::Ended(EditError::Cancelled),
            Resumed::CutOff(again) => cut_off = again,
        }
    }
}

/// Reaps stale upload temps left on the remote by a crash between a prior upload
/// and its swap (a `<archive>.cmdr-tmp-*` sibling holding the fully-uploaded new
/// bytes under a temp name — harmless, but untidy). Runs at the start of the next
/// edit of the SAME remote archive, the mirror of the local mutator's
/// `reap_sibling_temps`, but with three remote-specific guards:
///
/// - **One round-trip.** A single `list_directory` of the archive's parent, then a
///   `delete` per stale match. Nothing on the read path, no polling.
/// - **Age-gated.** Only leftovers older than [`REMOTE_TEMP_REAP_MIN_AGE`] are
///   removed, so a live upload from another Cmdr instance (same temp-name shape, a
///   fresh mtime) is never deleted mid-flight. An entry with no reported mtime is
///   treated as fresh and spared.
/// - **❌ Never a temp the in-flight ledger records** for this volume: a
///   recorded temp is a live upload of ours, or a swap a crash or an outage cut
///   off after the original's delete, whose temp is the archive's ONLY copy
///   until the volume's sweep lands it.
///
/// Matches ONLY this archive's own temp shape (`<archive-name>.cmdr-tmp-…`, files
/// only), so a sibling archive's temps and unrelated files are untouched.
///
/// Best-effort throughout: a listing or delete failure is logged at debug and
/// never fails or delays the user's edit.
async fn reap_remote_temps(
    state: &WriteOperationState,
    parent: &dyn Volume,
    parent_volume_id: &VolumeId,
    archive_path: &AppPath,
) {
    // Split by the app path: on Windows `Path` read a POSIX server's `a\b.zip` as `b.zip`
    // in `a`, so the reap listed that other folder and swept another archive's temps.
    let (Some(dir_app), Some(file_name)) = (archive_path.parent(), label_of(archive_path)) else {
        return;
    };
    // The mint's own prefix, so a temp shortened to fit is matched too.
    let prefix = temp_sibling_prefix(&file_name);

    let entries = match parent.list_directory(dir_app, None).await {
        Ok(entries) => entries,
        Err(err) => {
            log::debug!(target: "archive_remote_edit", "skipping remote temp reap ({}): {err}", LogPrivate::dir_path(dir_app), err = LogError(&err));
            return;
        }
    };

    let now_secs = crate::rt::wall_now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let min_age_secs = REMOTE_TEMP_REAP_MIN_AGE.as_secs();

    for entry in entries {
        if entry.is_directory || !entry.name.wire().starts_with(&prefix) {
            continue;
        }
        // ❗ A listed name is the server's word: one that isn't one plain name
        // (`<temp>/../../x`) joins onto a path outside `dir`, so it's never reaped.
        // It joins as a listed name (the typed join): `Path::join` put a `\` between
        // the remote folder and the name on Windows, so a real temp was never reaped.
        let temp_app = match AppName::from_app_spelling(&entry.name.wire()) {
            Ok(_) => ListedName::new(&entry.name.wire())
                .ok()
                .and_then(|name| name.under(dir_app).ok()),
            Err(_) => None,
        };
        let Some(temp_app) = temp_app else {
            log::debug!(target: "archive_remote_edit", "leaving a listed temp that isn't one plain name: {}", LogPrivate::name(&entry.name));
            continue;
        };
        // Spare anything without a confirmably-old mtime: an unknown mtime, or one
        // younger than the threshold (a possible live upload), is left alone.
        let old_enough = entry
            .modified_at
            .is_some_and(|modified| now_secs.saturating_sub(modified) >= min_age_secs);
        if !old_enough || in_flight_temps::is_recorded_on(state, parent_volume_id, parent.root(), &temp_app) {
            continue;
        }
        if let Err(err) = parent.delete(&temp_app).await {
            log::debug!(target: "archive_remote_edit", "couldn't reap remote temp {}: {err}", LogPrivate::file_path(&temp_app), err = LogError(&err));
        }
    }
}

fn io_op(path: &str, message: &str) -> EditError {
    EditError::Op(WriteOperationError::IoError {
        path: path.to_string(),
        message: message.to_string().into(),
    })
}

#[cfg(test)]
#[path = "remote_changed_meanwhile_tests.rs"]
mod remote_changed_meanwhile_tests;
#[cfg(test)]
#[path = "remote_outage_tests.rs"]
mod remote_outage_tests;
#[cfg(test)]
#[path = "remote_reap_tests.rs"]
mod remote_reap_tests;
#[cfg(test)]
#[path = "remote_test_support.rs"]
mod remote_test_support;
#[cfg(test)]
#[path = "remote_tests.rs"]
mod remote_tests;
