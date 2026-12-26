//! Which copy an extract is, settled when its turn comes.

use std::borrow::Cow;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use cmdr_archive::ArchiveVolume;
use cmdr_archive::volume::TopLevel;
use cmdr_fs::app_path::{AppName, AppPath, AppPathBuf, PathArithmetic, respelled_text};
use cmdr_fs::archive_format::archive_stem;
use cmdr_fs::entry::FileEntry;
use cmdr_fs::volume::{RoutedKind, Volume, VolumeError, VolumeId};
use cmdr_operation_log::types::SkipReason;

use crate::archive_edit::refuse_landing_on_its_own_archive;
use crate::endings::NotLanded;
use crate::queued_sources::{kept_after_queue_on, volume_source_is_gone};
use crate::transfer::volume::{
    PathRole, PathedVolumeError, Planned, PlansAtTurn, Turn, WriteFailure, failed_path_text, refuses_folder_name,
    wait_for_gone_volumes,
};
use crate::transfer::volume_outage::through_outages;
use crate::twin_names::refuse_twin_transfer;
use crate::types::{
    ExtractLanding, TransferLeaves, VolumeCopyConfig, WriteCompleteEvent, WriteOperationError, WriteOperationPhase,
    WriteOperationType, WriteProgressEvent,
};
use crate::wire_paths::app_child;

/// An extract, waiting for its turn.
pub(super) struct Extract {
    pub(super) landing: ExtractLanding,
    /// The drive holding the archive.
    pub(super) source_volume_id: VolumeId,
}

impl PlansAtTurn for Extract {
    fn plan<'a>(
        self: Box<Self>,
        turn: Turn<'a>,
        config: VolumeCopyConfig,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Planned>, WriteOperationError>> + Send + 'a>> {
        Box::pin(async move { plan_at_turn(turn, &self, config).await })
    }
}

/// Reads the archive and settles what lands where. `None` when there's nothing to copy: the
/// operation is over then, its terminal event out.
///
/// Nothing is written here, and nothing the start saw is trusted: the archive may have
/// changed, gone, or been unlocked while the operation waited.
///
/// # Errors
///
/// How the operation ends without copying anything. `Cancelled` too, which the caller says.
async fn plan_at_turn(
    turn: Turn<'_>,
    extract: &Extract,
    config: VolumeCopyConfig,
) -> Result<Option<Planned>, WriteOperationError> {
    // Reading an archive can take a while (a compressed tar is read whole), so the dialog
    // hears that it's being looked at.
    turn.state.emit_progress_via_sink(
        turn.events,
        WriteProgressEvent::new(
            turn.operation_id,
            WriteOperationType::Copy,
            WriteOperationPhase::Scanning,
            None,
            0,
            0,
            0,
            0,
        ),
    );
    wait_for_gone_volumes(
        turn.events,
        turn.operation_id,
        WriteOperationType::Copy,
        turn.state,
        &[turn.source_volume, turn.dest_volume],
    )
    .await
    .map_err(|failure| failure.error)?;
    let top = match read_top_level(&turn).await {
        Ok(top) => top,
        Err(why @ WriteOperationError::Cancelled { .. }) => return Err(why),
        Err(why) => return turn.over_unread(why, &extract.source_volume_id).await,
    };
    // A pause meant "write nothing yet", and from here on the destination is looked at for good.
    if turn.state.stop_or_park_async().await {
        return Err(cancelled());
    }
    turn.count_what_stays(&top);
    if holds_nothing(&top) {
        turn.events.emit_complete(WriteCompleteEvent {
            unlisted_in_archive: turn.source_volume.unlisted_files(),
            ..turn
                .state
                .endings
                .completion(turn.operation_id, WriteOperationType::Copy)
        });
        return Ok(None);
    }
    match extract.landing {
        ExtractLanding::OwnFolder => turn.as_one_folder(&top, config).await,
        ExtractLanding::Loose => turn.side_by_side(top, &extract.source_volume_id, config).await,
    }
    .map(Some)
}

/// Whether there's nothing at the top that can land.
pub(super) fn holds_nothing(top: &TopLevel) -> bool {
    top.entries.is_empty() && top.links.is_empty()
}

/// What `OwnFolder` lands, before a taken name counts up: the archive's own folder when
/// that's all it holds, else the whole archive under its name without the suffix. A link
/// beside the folder makes it the whole archive: the link needs a place too.
pub(super) fn own_folder<'a>(archive: &'a AppPath, top: &'a TopLevel) -> (&'a AppPath, String, bool) {
    match (top.entries.as_slice(), top.links.as_slice()) {
        ([only], []) if only.is_directory => (&*only.path, only.name.wire().into_owned(), true),
        _ => (archive, folder_named_after(archive), false),
    }
}

/// The archive's name without its suffix.
fn folder_named_after(archive: &AppPath) -> String {
    let name = archive.file_name().map_or(Cow::Borrowed(""), AppName::wire);
    archive_stem(&name).to_string()
}

impl Turn<'_> {
    /// One source, landing as a new folder: the driver counts its name up while it's taken
    /// (`transfer/volume/free_folder_name.rs`). An own folder whose name the destination can't
    /// hold takes the archive's.
    async fn as_one_folder(&self, top: &TopLevel, config: VolumeCopyConfig) -> Result<Planned, WriteOperationError> {
        self.state.make_its_root_new();
        let archive = self.source_volume.root();
        let (source, mut name, has_own) = own_folder(archive, top);
        if has_own && self.is_refused(&name).await? {
            name = folder_named_after(archive);
        }
        // In the destination's own alphabet, as a landing spells a name (#1244).
        let name = respelled_text(&name, self.dest_volume.namer()).into_owned();
        Ok(Planned {
            sources: vec![source.to_owned()],
            config: VolumeCopyConfig {
                leaves: TransferLeaves::single(name),
                ..config
            },
        })
    }

    /// Whether the destination can't hold a folder of this name.
    async fn is_refused(&self, name: &str) -> Result<bool, WriteOperationError> {
        let name = respelled_text(name, self.dest_volume.namer());
        match app_child(self.dest_path, &name) {
            Ok(path) => refuses_folder_name(self.state, self.dest_volume, &path).await,
            Err(_) => Ok(true),
        }
    }

    /// Every top-level entry a source of its own, as a copy of all of them from a pane is, so
    /// it's held to what that start is held to.
    async fn side_by_side(
        &self,
        top: TopLevel,
        source_volume_id: &VolumeId,
        config: VolumeCopyConfig,
    ) -> Result<Planned, WriteOperationError> {
        let everything = top.entries.into_iter().chain(top.links);
        let sources: Vec<AppPathBuf> = everything.map(|entry: FileEntry| entry.path).collect();
        let leaves = TransferLeaves::default();
        refuse_twin_transfer(
            self.state.scope().host(),
            source_volume_id,
            &sources,
            Some((self.dest_volume.as_ref(), self.dest_path)),
            &leaves,
        )
        .await?;
        refuse_landing_on_its_own_archive(
            self.source_volume,
            Some(RoutedKind::Archive),
            &sources,
            self.dest_volume,
            self.dest_path,
            &leaves,
        )
        .await?;
        Ok(Planned {
            sources,
            config: VolumeCopyConfig { leaves, ..config },
        })
    }

    /// Counts what stays in the archive though it's right there at its top: the names no
    /// folder takes, which no walk meets.
    fn count_what_stays(&self, top: &TopLevel) {
        let ending = NotLanded::because(SkipReason::NameRefused).ending(0);
        self.state.endings.record(ending, top.unusable);
    }

    /// The end of an extract that couldn't read its archive. One that left while the operation
    /// waited is said as any queued transfer says it, ❌ never as a failure. The folder holding
    /// the archive is asked, since the archive's own volume can't tell a file that's gone from
    /// one that doesn't open.
    async fn over_unread(
        &self,
        why: WriteOperationError,
        source_volume_id: &VolumeId,
    ) -> Result<Option<Planned>, WriteOperationError> {
        let archive = self.source_volume.root();
        let Some(folder) = archive.parent() else {
            return Err(why);
        };
        let volumes = self.state.scope().host().volumes();
        let resolved = volumes.resolve_folder(source_volume_id, folder).await;
        let Some(holder) = resolved.volume else {
            return Err(why);
        };
        if !volume_source_is_gone(holder.as_ref(), archive).await {
            return Err(why);
        }
        let kept = kept_after_queue_on(
            holder.as_ref(),
            self.events,
            self.operation_id,
            WriteOperationType::Copy,
            self.state,
            &[archive.to_owned()],
        )
        .await;
        match kept {
            Err(ended) => ended.outcome().map(|()| None),
            Ok(_) => Err(WriteOperationError::SourceNotFound {
                path: failed_path_text(archive),
            }),
        }
    }
}

/// The archive's top level, read now, waiting out a server that dropped. A stop doesn't wait
/// for the read.
async fn read_top_level(turn: &Turn<'_>) -> Result<TopLevel, WriteOperationError> {
    let volumes = [turn.source_volume];
    let read = through_outages(turn.state, &volumes, || async {
        let archive = Arc::clone(turn.source_volume);
        // ❗ On a task of its own, so a stop that drops this wait leaves the read to finish
        // and close the handle it holds on a server.
        let reading = turn
            .state
            .scope()
            .host()
            .runtime()
            .spawn(async move { ready_to_extract(&archive).await });
        reading
            .await
            .unwrap_or_else(|error| {
                Err(VolumeError::IoError {
                    message: format!("reading the archive didn't finish: {error}").into(),
                    raw_os_error: None,
                })
            })
            .map_err(|error| PathedVolumeError::new(PathRole::Source, turn.source_volume.root(), error))
    });
    let read = tokio::select! {
        biased;
        () = turn.state.stop_work.cancelled() => return Err(cancelled()),
        read = read => read,
    };
    read.map_err(|error| match error.error {
        // It isn't an archive after all, or one in a form Cmdr doesn't read: the file's
        // story, ❌ never a volume that can't do something.
        VolumeError::NotSupported => not_an_archive(turn.source_volume.root()),
        _ => WriteFailure::from(error).error,
    })
}

/// The top level of `archive`, once its password isn't what stops the extract: asked for
/// later, the folder made meanwhile would stay behind, and the next try land beside it.
async fn ready_to_extract(archive: &Arc<dyn Volume>) -> Result<TopLevel, VolumeError> {
    let top = top_level_of(archive).await?;
    if let Some(volume) = archive.as_any().downcast_ref::<ArchiveVolume>() {
        volume.check_password(&top.index).await?;
    }
    Ok(top)
}

/// The top level of `archive`, the volume an archive route serves.
pub(super) async fn top_level_of(archive: &Arc<dyn Volume>) -> Result<TopLevel, VolumeError> {
    match archive.as_any().downcast_ref::<ArchiveVolume>() {
        Some(volume) => volume.top_level(volume.root()).await,
        None => Err(VolumeError::NotSupported),
    }
}

/// The refusal for a file whose bytes aren't an archive's, or one in a form Cmdr can't read.
pub(super) fn not_an_archive(path: &AppPath) -> WriteOperationError {
    WriteOperationError::ArchiveEntryDamaged {
        path: failed_path_text(path),
        message: "not an archive Cmdr can read".into(),
    }
}

fn cancelled() -> WriteOperationError {
    WriteOperationError::Cancelled {
        message: "Operation cancelled by user".into(),
    }
}
