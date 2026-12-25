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
use cmdr_fs::volume::{Volume, VolumeError};
use cmdr_operation_log::rollback::HalfMoved;
use cmdr_operation_log::store::FileLook;

/// Move one file from `source_volume` to `dest_volume`, streaming its bytes and
/// then removing the source side. A link is made again as itself.
///
/// **The order is the data-safety property.** The bytes land whole at the
/// destination (staged on a `.cmdr-tmp-*` sibling and renamed into place) before
/// anything is removed from the source, so a stop mid-file leaves the source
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
pub(crate) async fn move_file_across_volumes(
    source_volume: &Arc<dyn Volume>,
    source_app: &AppPath,
    dest_volume: &Arc<dyn Volume>,
    dest_app: &AppPath,
    state: &Arc<WriteOperationState>,
    on_file_progress: &(dyn Fn(FileProgress) -> ControlFlow<()> + Sync),
) -> Result<(), MoveFileRefusal> {
    let source = FileLook::at(source_volume.as_ref(), source_app).await;
    // ❗ A link goes as the link. Its bytes are those of what it leads to, which is no part of the
    // move: streamed, they'd stand in the link's place, and the link would go.
    let link = match source_volume.read_link_target(source_app).await {
        Ok(target) => target,
        // A backend that tells of no links hands over the bytes it has.
        Err(VolumeError::NotSupported) => None,
        Err(e) => return Err(MoveFileRefusal::NotMoved(e)),
    };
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
        .map_err(|f| MoveFileRefusal::NotMoved(f.error))?;
    } else {
        stream_pipe_file(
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
        .map_err(|f| MoveFileRefusal::NotMoved(f.error))?;
    }
    // ❗ Read before the removal, which can take long to be refused: what's there a while
    // later may be somebody else's.
    let landed = FileLook::at(dest_volume.as_ref(), dest_app).await;
    let stays = |refused| {
        Err(MoveFileRefusal::SourceStays(Box::new(HalfMoved {
            source,
            landed,
            refused,
        })))
    };
    // ❗ Someone may have saved over the source while its bytes were on their way, minutes for a
    // big file. The save isn't in what landed, so the source is the only place it is.
    let dated = source.size.is_some() && source.modified_at.is_some();
    if dated && FileLook::at(source_volume.as_ref(), source_app).await != source {
        // A source that's gone by now is what the removal is for.
        if matches!(
            source_volume.get_metadata(source_app).await,
            Err(VolumeError::NotFound(_))
        ) {
            return Ok(());
        }
        return stays(None);
    }
    // Nor is what replaced a link in what landed.
    if link.is_some() && !matches!(source_volume.read_link_target(source_app).await, Ok(now) if now == link) {
        return stays(None);
    }
    match source_volume.delete(source_app).await {
        Ok(()) | Err(VolumeError::NotFound(_)) => Ok(()),
        Err(refused) => stays(Some(refused)),
    }
}

/// How far [`move_file_across_volumes`] got.
#[derive(Debug)]
pub(crate) enum MoveFileRefusal {
    /// The destination has nothing, and the source is as it was.
    NotMoved(VolumeError),
    /// The file landed whole, and its source couldn't be removed, or changed meanwhile.
    SourceStays(Box<HalfMoved>),
}
