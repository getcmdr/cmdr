//! Renames that run as a move, for an entry whose rename isn't one call
//! (`Volume::rename_work`): the start a single one takes, and a batch's, which keeps a folder
//! apart from one that took its new name. `DETAILS.md` § "Renames that run as moves".

use cmdr_fs::volume::VolumeId;
use std::sync::Arc;

use super::destination::no_such_destination;
use super::move_links;
use super::{resolve_dest_path, source_volume_missing};
use crate::event_sinks::OperationEventSink;
use crate::routed_writes::first_routed;
use crate::share_links::{WayIn, may_hide_links, way_into};
use crate::source_binding::ExpectedSources;
use crate::target_names::{FolderClash, NotAName, TargetNames};
use crate::twin_names::{refuse_shared_source_names, refuse_unreachable_look_alikes};
use crate::types::{HomeFolderAction, ReadOnlySide, VolumeCopyConfig, WriteOperationError, WriteOperationStartResult};
use crate::wire_paths::{start_key, text_without_trailing_separators};
use cmdr_fs::app_path::AppPathBuf;
use cmdr_operation_log::types::Initiator;

impl crate::Operations {
    /// Starts renames that run as a move on one volume: each source moves into
    /// `dest_path` under its new NAME. The route for an entry whose rename isn't
    /// one call (`Volume::rename_work`): F2's background move and its Move dialog,
    /// the MCP rename, and a bulk rename on an object store all start here, so
    /// each one gets the transfer engine's progress, pause, cancel, conflicts, and
    /// journaling.
    ///
    /// A name that isn't one plain component is refused before anything starts.
    #[allow(
        clippy::too_many_arguments,
        reason = "the move's whole request: its sink, volume, renames, destination folder, config, initiator, and source binding"
    )]
    pub async fn start_rename_by_move(
        &self,
        events: Arc<dyn OperationEventSink>,
        volume_id: VolumeId,
        renames: Vec<(AppPathBuf, String)>,
        dest_path: String,
        config: VolumeCopyConfig,
        initiator: Initiator,
        expected_sources: Option<ExpectedSources>,
    ) -> Result<WriteOperationStartResult, WriteOperationError> {
        self.start_renames_by_move(
            events,
            volume_id,
            renames,
            dest_path,
            config,
            FolderClash::Merge,
            initiator,
            expected_sources,
        )
        .await
    }

    /// [`Self::start_rename_by_move`], saying what a folder does when a folder already has its
    /// new name: a batch keeps the two apart (`rename/bulk/by_move.rs`).
    #[allow(
        clippy::too_many_arguments,
        reason = "`start_rename_by_move`'s arguments plus the folder rule"
    )]
    pub(crate) async fn start_renames_by_move(
        &self,
        events: Arc<dyn OperationEventSink>,
        volume_id: VolumeId,
        renames: Vec<(AppPathBuf, String)>,
        dest_path: String,
        config: VolumeCopyConfig,
        folder_clash: FolderClash,
        initiator: Initiator,
        expected_sources: Option<ExpectedSources>,
    ) -> Result<WriteOperationStartResult, WriteOperationError> {
        let (typed_sources, names): (Vec<AppPathBuf>, Vec<String>) = renames.into_iter().unzip();
        // Each path at the root its share answers at now (`serving_root.rs`).
        let root = self.transfer_root(&volume_id, &volume_id).await;
        let typed_sources = root.places(typed_sources);
        let expected_sources = root.bound(expected_sources);
        let dest_path = text_without_trailing_separators(root.place_text(dest_path));
        // Keyed by the source as the drivers carry it (`start_key`: `x/link/` names the
        // link, so its trailing `/` goes, its canonical twin), each
        // name read as ONE name by the app path's rules (a POSIX server's `a\b` too). A raw
        // `/a/x/` keyed as sent missed the driver's `/a/x`, landed under its own name, and
        // reported done having renamed nothing.
        let target_names = TargetNames::new(
            typed_sources
                .iter()
                .map(|source| start_key(source))
                .zip(names.iter().cloned()),
        )
        .map_err(|NotAName(name)| WriteOperationError::InvalidName {
            path: name,
            message: "a new name is one name, not a path".into(),
        })?
        .on_folder_clash(folder_clash);
        // Never the person's own home folder, nor a folder holding it (`home_folder.rs`).
        if let Some(refusal) = self.home_folder_guard(&volume_id, &typed_sources, HomeFolderAction::Rename) {
            return Err(refusal);
        }
        // Plain `get`: the route gates below refuse an in-zip or `.git` source or target.
        let Some(volume) = self.host().volumes().get(&volume_id) else {
            return Err(source_volume_missing(self.host(), &volume_id, &typed_sources).await);
        };
        let dest_app = resolve_dest_path(&volume, &dest_path).map_err(|_| no_such_destination(&dest_path))?;
        let dest_app = self.landing_beside(&volume_id, &volume_id, dest_app);
        // A rename runs on the drive itself, and a route (inside a `.zip`, or a repo's
        // `.git/<category>/` trees) serves these paths read-only (`routed_writes.rs`).
        if let Some(routed) = first_routed(self.host(), &volume_id, &typed_sources).await {
            return Err(routed.transfer_refusal(ReadOnlySide::Source));
        }
        // Each target by the TYPED join under the destination, ❌ never `Path::join`: on
        // Windows that joins a POSIX volume's `/repo/a.zip` and `x` as `/repo/a.zip\x`, one
        // name the route gate below can't see inside the zip, so the move went in unrefused.
        let under = cmdr_fs::app_path::ListedFolder::new(&dest_app);
        let targets: Vec<AppPathBuf> = names
            .iter()
            .map(|name| {
                cmdr_fs::app_path::AppName::from_listed_text(name)
                    .ok()
                    .and_then(|app_name| under.join(&app_name).ok())
                    .ok_or_else(|| WriteOperationError::InvalidName {
                        path: name.clone(),
                        message: "a new name is one name, not a path".into(),
                    })
            })
            .collect::<Result<_, _>>()?;
        if let Some(routed) = first_routed(self.host(), &volume_id, &targets).await {
            return Err(routed.transfer_refusal(ReadOnlySide::Destination));
        }
        refuse_shared_source_names(self.host(), &volume_id, &typed_sources).await?;
        let names_given = names.clone();
        refuse_unreachable_look_alikes(self.host(), volume.as_ref(), &dest_app, names, &typed_sources).await?;
        // A rename onto a folder already there merges, file by file, so it's asked like a move. Only
        // where a link could hide: on S3 each look is a paid request the estimate doesn't count.
        let new_names: std::collections::HashMap<_, _> = typed_sources.iter().zip(&names_given).collect();
        let merging = match may_hide_links(volume.as_ref()) {
            true => {
                move_links::merging(&volume, &dest_app, typed_sources.clone(), |source| {
                    new_names.get(&source.to_owned()).map(|name| (*name).clone())
                })
                .await
            }
            false => Vec::new(),
        };
        let volume = match way_into(self.host(), &volume_id, &merging, config.accept_hidden_links).await? {
            WayIn::AsAsked => volume,
            WayIn::Direct { volume, .. } => volume,
        };
        self.move_between_volumes(
            events,
            volume_id.clone(),
            Arc::clone(&volume),
            typed_sources,
            volume_id,
            volume,
            dest_app,
            config,
            target_names,
            initiator,
            expected_sources,
        )
        .await
    }
}
