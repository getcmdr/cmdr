//! Moving ONE file or link across two volumes, with no conflict resolution and no
//! operation driver above it.
//!
//! The volume move (`r#move.rs`) is an operation-level driver: it scans sources,
//! resolves conflicts, walks trees, and journals. A caller that has already
//! decided about exactly one leaf — the operation-log rollback restoring one
//! journaled file to where it came from — needs the layer under that, and this is
//! it: the same staged, retrying, mid-file-cancelable streaming every cross-volume
//! copy uses, plus the source-side removal that makes it a move.

use cmdr_fs::app_path::AppPath;
use std::ops::ControlFlow;
use std::sync::Arc;

use super::super::super::state::WriteOperationState;
use super::super::transfer_driver::FileProgress;
use super::preflight::SourceFileFacts;
use super::strategy::WriteStaging;
use super::stream_pipe::{land_link, stream_pipe_file};
use cmdr_fs::log_error::LogError;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::{Volume, VolumeError};
use cmdr_operation_log::rollback::HalfMoved;
use cmdr_operation_log::store::FileLook;

/// Move one file from `source_volume` to `dest_volume`, streaming its bytes and
/// then removing the source side. A link is made again as itself.
///
/// ❗ The source goes only once the destination says its bytes are durable, and only while it's
/// provably what was read. Otherwise both stay ([`MoveFileRefusal::SourceStays`]).
///
/// **The order is the data-safety property.** It's [`land_file`], then [`prove_durable`], then
/// [`remove_landed_source`], and a caller with many files may run the middle one once for all of
/// them (the operation log's `rollback/home_group.rs`).
pub(crate) async fn move_file_across_volumes(
    source_volume: &Arc<dyn Volume>,
    source_app: &AppPath,
    dest_volume: &Arc<dyn Volume>,
    dest_app: &AppPath,
    state: &Arc<WriteOperationState>,
    on_file_progress: &(dyn Fn(FileProgress) -> ControlFlow<()> + Sync),
) -> Result<(), MoveFileRefusal> {
    let half = land_file(
        source_volume,
        source_app,
        dest_volume,
        dest_app,
        state,
        on_file_progress,
    )
    .await
    .map_err(MoveFileRefusal::NotMoved)?;
    // ❗ No record of what landed after a refusal: a later try would compare the two and hear from
    // memory that they match.
    if let Err(unproven) = prove_durable(dest_volume).await {
        log::warn!(
            target: "write_durability",
            "undo of a move: {} stays, what came home isn't proven durable: {}",
            LogPrivate::file_path(source_app),
            LogError(&unproven)
        );
        return Err(MoveFileRefusal::SourceStays(Box::new(half)));
    }
    if half.unsynced {
        return Err(MoveFileRefusal::SourceStays(Box::new(half)));
    }
    remove_landed_source(source_volume, source_app, dest_volume, dest_app, &half)
        .await
        .map_err(MoveFileRefusal::SourceStays)
}

/// The first step: brings the file to `dest_app` and leaves the source as it is. The answer says
/// what was read, and nothing of what landed, which isn't proven to be on the drive yet.
///
/// The bytes land whole at the
/// destination (staged on a `.cmdr-tmp-*` sibling and renamed into place), so a stop mid-file
/// leaves the source
/// exactly as it was and no partial at the destination — the caller's `Break` on
/// `on_file_progress` reaches the backend, which drops its own handle, and the
/// staging layer abandons the temp. Whichever side holds the file holds all of
/// it.
///
/// The destination is assumed CLEAR: nothing here merges, resolves, or
/// overwrites. The caller establishes that (the rollback engine's pinned
/// never-overwrite recheck does).
///
/// Cancel and pause both ride the op's `state`: cancel through
/// `on_file_progress`, pause between chunks via the `CheckpointStream` inside
/// [`stream_pipe_file`], so a paused reversal parks mid-file instead of streaming
/// a large file to completion first.
pub(crate) async fn land_file(
    source_volume: &Arc<dyn Volume>,
    source_app: &AppPath,
    dest_volume: &Arc<dyn Volume>,
    dest_app: &AppPath,
    state: &Arc<WriteOperationState>,
    on_file_progress: &(dyn Fn(FileProgress) -> ControlFlow<()> + Sync),
) -> Result<HalfMoved, VolumeError> {
    let file = FileLook::at(source_volume.as_ref(), source_app).await;
    // ❗ A link goes as the link. Its bytes are those of what it leads to, which is no part of the
    // move: streamed, they'd stand in the link's place, and the link would go.
    let link = match source_volume.read_link_target(source_app).await {
        Ok(target) => target,
        // A backend that tells of no links hands over the bytes it has.
        Err(VolumeError::NotSupported) => None,
        Err(e) => return Err(e),
    };
    let source = match &link {
        Some(_) => FileLook::at_link(source_volume.as_ref(), source_app).await,
        None => file,
    };
    let mut unsynced = false;
    if let Some(target) = &link {
        land_link(
            source_volume,
            source_app,
            target,
            dest_volume,
            dest_app,
            state,
            WriteStaging::Stage,
        )
        .await
        .map_err(|f| f.error)?;
    } else {
        let piped = stream_pipe_file(
            source_volume,
            source_app,
            // No size hint: the stream reports the REAL length, so a source whose
            // listed metadata size lies still moves its true bytes. No mode either,
            // so a local destination spends one stat on it after the bytes land —
            // the file this restores is the user's, and it has to come back wearing
            // what it wore.
            SourceFileFacts::default(),
            dest_volume,
            dest_app,
            state,
            on_file_progress,
            // Nothing was pre-staged for us, so the temp-and-land is ours to do.
            WriteStaging::Stage,
        )
        .await
        // `WriteStaging::Stage` means `LandingName::ExpectedFree`, and a landing that
        // expected a free name never clears anything, so it never rescues anything
        // either: `new_data_at` is `None` on every failure this call can produce.
        .map_err(|f| f.error)?;
        unsynced = piped.unsynced;
    }
    Ok(HalfMoved {
        source,
        link,
        landed: FileLook::default(),
        refused: None,
        unsynced,
        arrived: None,
    })
}

/// The second step: whether everything that landed on `dest_volume` before this call is on the
/// drive. ❗ Until then the bytes may sit in the drive's own cache, and the source is the only copy
/// a power cut leaves. A drive that has no flush to offer, or only its word to give
/// (`Flushed::ItsWord`), counts as one that did it.
pub(crate) async fn prove_durable(dest_volume: &Arc<dyn Volume>) -> Result<(), VolumeError> {
    match dest_volume.flush_writes().await {
        Err(unproven) if !offers_no_flush(&unproven) => Err(unproven),
        _ => Ok(()),
    }
}

/// The third step: removes the source of what [`land_file`] landed (`half`), ❗ after a
/// [`prove_durable`] that began once it had landed. Both stay unless what landed is there to see
/// (the very file, where a look was taken when it `arrived`) and the source is provably what was
/// read, both looked at right here, and the answer then says what stands at both.
pub(crate) async fn remove_landed_source(
    source_volume: &Arc<dyn Volume>,
    source_app: &AppPath,
    dest_volume: &Arc<dyn Volume>,
    dest_app: &AppPath,
    half: &HalfMoved,
) -> Result<(), Box<HalfMoved>> {
    let HalfMoved { source, link, .. } = half;
    // ❗ Read before the removal, which can take long to be refused: what's there a while
    // later may be somebody else's.
    let now = half.look_at_home(dest_volume.as_ref(), dest_app).await;
    // ❗ Something else than what came home gets no record: no flush was for it.
    let is_home = half.is_still_home(&now);
    let landed = if is_home { now } else { FileLook::default() };
    let stays = |refused| {
        Err(Box::new(HalfMoved {
            source: *source,
            link: link.clone(),
            landed,
            refused,
            unsynced: half.unsynced,
            arrived: half.arrived,
        }))
    };
    if !is_home {
        return stays(None);
    }
    // ❗ An `Ok` flush isn't proof that the drive is still there: the kernel can take writes moments
    // before a cable leaves (`held_sweeps.rs`). So what landed has to be there to see.
    if landed == FileLook::default() && dest_volume.fresh_metadata(dest_app).await.is_err() {
        return stays(None);
    }
    // ❗ Someone may have saved over the source while its bytes were on their way, minutes for a
    // big file. The save isn't in what landed, so the source is the only place it is. A link is
    // known by where it leads, and a file by its look: without a size or a date, or with a look
    // that failed, nothing says it's unchanged, so it stays.
    let unchanged = match &link {
        Some(_) => matches!(source_volume.read_link_target(source_app).await, Ok(now) if now == *link),
        None => source.is_still(&FileLook::at(source_volume.as_ref(), source_app).await),
    };
    if !unchanged {
        // A source that's gone by now is what the removal is for.
        if matches!(
            source_volume.fresh_metadata(source_app).await,
            Err(VolumeError::NotFound(_))
        ) {
            return Ok(());
        }
        return stays(None);
    }
    match source_volume.delete(source_app).await {
        Ok(()) | Err(VolumeError::NotFound(_)) => Ok(()),
        Err(refused) => stays(Some(refused)),
    }
}

/// Whether `refused` says that the drive has no flush to offer, rather than that one failed. Then
/// there's never a better answer to wait for, and the undo would keep both files for good.
fn offers_no_flush(refused: &VolumeError) -> bool {
    matches!(refused, VolumeError::NotSupported)
        || refused
            .os_class()
            .is_some_and(|class| cmdr_fs::durable::SYNC_UNSUPPORTED.contains(&class))
}

/// How far [`move_file_across_volumes`] got.
#[derive(Debug)]
pub(crate) enum MoveFileRefusal {
    /// The destination has nothing, and the source is as it was.
    NotMoved(VolumeError),
    /// The file landed, and its source stays: it couldn't be removed, it may have changed
    /// meanwhile, or the destination couldn't say that the bytes are on the drive.
    SourceStays(Box<HalfMoved>),
}
