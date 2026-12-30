//! Starting an extract: find the volume that serves the archive, and register the copy out
//! of it. Which copy that is waits for its turn (`plan.rs`).

use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::volume::{Presence, RoutedKind, Volume, VolumeId};
use cmdr_operation_log::types::{Initiator, OperationId};

use super::plan::{Extract, not_an_archive};
use crate::Operations;
use crate::event_sinks::OperationEventSink;
use crate::routed_writes::unanswered_archive;
use crate::routing::{
    ResolvedDestination, RetryRecipe, RetryStart, attach_retry, destination_takes_no_writes, landing_parent,
    refuse_a_filter_here, source_volume_missing,
};
use crate::stopped_moves::Served;
use crate::transfer::volume::{SourcesAtTurn, failed_path_text};
use crate::types::{
    ExtractLanding, ItemKinds, TransferLeaves, VolumeCopyConfig, WriteOperationError, WriteOperationStartResult,
};
use crate::wire_paths::text_without_trailing_separators;

impl Operations {
    /// Extracts the archive file at `archive_path` into the folder `dest_path`: an ordinary
    /// copy whose sources are what the archive holds, landing as `landing` says.
    ///
    /// The archive isn't read here, only found: the operation reads it when its turn comes, and
    /// settles then which folder it lands in. Of `config`, what names or counts sources is
    /// ignored, since no caller knows them yet: a preview, known clashes, and leaves.
    ///
    /// # Errors
    ///
    /// The routed copy's own refusals, and `ReadOnlyDevice` for a destination inside an
    /// archive: the driver that writes into a zip plans its own walk, and has no turn to
    /// settle a folder's name in.
    #[allow(
        clippy::too_many_arguments,
        reason = "both ends with their ids, the landing, the config, and the initiator: the request the transfer dialog sends"
    )]
    pub async fn start_extract(
        &self,
        events: Arc<dyn OperationEventSink>,
        source_volume_id: VolumeId,
        archive_path: AppPathBuf,
        dest_volume_id: VolumeId,
        dest_path: String,
        landing: ExtractLanding,
        config: VolumeCopyConfig,
        initiator: Initiator,
    ) -> Result<WriteOperationStartResult, WriteOperationError> {
        refuse_a_filter_here(&config.only_files, "an extract")?;
        let config = VolumeCopyConfig {
            preview_id: None,
            pre_known_conflicts: Vec::new(),
            leaves: TransferLeaves::default(),
            source_kinds: Some(ItemKinds { files: 1, folders: 0 }),
            ..config.held_to_its_answers()
        };
        let archive_path = self
            .transfer_root(&source_volume_id, &dest_volume_id)
            .await
            .place(archive_path);
        let dest_path = self.serving_root(&dest_volume_id).await.place_text(dest_path);
        let dest_path = text_without_trailing_separators(dest_path);
        // As a copy does, before either end is taken: both may be that share.
        self.host().volumes().connect_share_soon(&dest_volume_id).await;

        let archive = self.archive_to_extract(&source_volume_id, &archive_path).await?;
        let recipe = RetryRecipe {
            start: RetryStart::Extract(landing),
            events: Arc::clone(&events),
            source_volume_id: source_volume_id.clone(),
            source_paths: vec![archive_path],
            dest_volume_id: dest_volume_id.clone(),
            dest_path: dest_path.clone(),
            config: config.clone(),
            initiator,
            stayed: None,
            served: Served::default(),
        };
        let ResolvedDestination {
            volume: dest_volume,
            routed,
            path,
        } = self.resolve_destination(&dest_volume_id, dest_path).await?;
        if routed.is_some() {
            return Err(destination_takes_no_writes(&dest_volume));
        }
        let dest = landing_parent(&dest_volume, &path, false)?;
        let dest = self.landing_beside(&source_volume_id, &dest_volume_id, dest);
        let root = archive.root().to_owned();
        let started = self
            .copy_between_volumes(
                events,
                source_volume_id.clone(),
                archive,
                vec![root],
                dest_volume_id,
                dest_volume,
                dest,
                config,
                initiator,
                SourcesAtTurn::Planned(Box::new(Extract {
                    landing,
                    source_volume_id,
                })),
            )
            .await?;
        attach_retry(self, &OperationId::from_wire(started.operation_id.as_str()), recipe);
        Ok(started)
    }

    /// The volume serving what's inside the archive at `path`.
    async fn archive_to_extract(
        &self,
        volume_id: &VolumeId,
        path: &AppPath,
    ) -> Result<Arc<dyn Volume>, WriteOperationError> {
        let volumes = self.host().volumes();
        // The archive as a FOLDER, so one inside another archive is entered too.
        let resolved = volumes.resolve_folder(volume_id, path).await;
        let Some(volume) = resolved.volume else {
            return Err(source_volume_missing(self.host(), volume_id, &[path.to_owned()]).await);
        };
        if resolved.routed.is_some_and(RoutedKind::is_archive) {
            return Ok(volume);
        }
        // The drive's own volume from here on: it has the file, but no archive in it.
        if volume.presence(path).await == Presence::Absent {
            return Err(WriteOperationError::SourceNotFound {
                path: failed_path_text(path),
            });
        }
        if resolved.unconfirmed.is_some() {
            return Err(unanswered_archive(path));
        }
        Err(not_an_archive(path))
    }
}
