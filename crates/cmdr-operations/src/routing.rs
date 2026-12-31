//! Where a transfer's volumes and destination path come from, and the three
//! entry points that route one.
//!
//! Every cross-volume transfer starts with the same two questions — which volume
//! owns these sources, and what path does the destination volume actually accept —
//! and then forks on what it found: a `.zip` source extracts out, a `.zip`
//! destination becomes one archive changeset, anything else goes to the
//! cross-volume engine. That whole shape used to live inside the `#[tauri::command]`
//! bodies, which made it reachable only from a window.
//!
//! It has to be reachable from the backend too: an approved suggestion group is
//! started by Rust, with an injected sink, and an EXTRACT is just a copy whose
//! source resolves to an `ArchiveVolume` — so without these helpers it could only
//! be reached by duplicating the routing, and a second copy of a fork this
//! consequential drifts.
//!
//! ⚠️ **The sink is still built at the IPC edge and injected**, exactly as before
//! (`DETAILS.md` § "Key decisions"). Nothing here constructs a `TauriEventSink`;
//! every function takes an `Arc<dyn OperationEventSink>` and the commands are thin
//! wrappers that build one and pass it in.

use cmdr_operation_log::types::OperationId;
use std::sync::Arc;

use super::archive_edit::refuse_landing_on_its_own_archive;
use super::event_sinks::OperationEventSink;
use super::host;
use super::leaf_validation::{Changeset, refuse_per_source_leaves_here};
use super::serving_root::PlacedTransfer;
use super::share_links::{WayIn, way_into};
use super::source_binding::ExpectedSources;
use super::stopped_moves::{Ends, Served};
use super::target_names::TargetNames;
use super::transfer::volume::{PathRole, SourcesAtTurn, failed_path_text, label_of, unregistered_volume_error};
use super::twin_names::{refuse_shared_source_names, refuse_twin_transfer, refuse_unreachable_look_alikes};
use super::types::{
    CompressEncryption, CompressSettings, HomeFolderAction, ReadOnlySide, VolumeCopyConfig, WriteOperationError,
    WriteOperationStartResult,
};
use super::wire_paths::{distinct_sources, start_key};
use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::copy_filter::CopyFilter;
use cmdr_fs::name_filter::NameFilter;
use cmdr_fs::volume::{RoutedKind, Volume, VolumeId};
use cmdr_operation_log::types::Initiator;
pub(crate) use destination::ResolvedDestination;
pub use destination::resolve_dest_path;
#[cfg(test)]
use destination::resolve_dest_path_as;
use destination::{destination_undecided, no_such_destination};
use landing::validate_leaves_for_route;
pub(crate) use landing::{landing_parent, landings_on_a_source};
pub(crate) use retry::{RetryRecipe, RetryStart, attach as attach_retry};

impl crate::Operations {
    /// Resolves a batch's source volume, routing a source that a ROUTE serves —
    /// inside a `.zip`, or inside a repo's virtual `.git` trees — to that read-only
    /// volume, and saying which route it was.
    ///
    /// Reading through the routed volume is what makes an extract-out and a copy out
    /// of a snapshot ordinary cross-volume copies: both read with `open_read_stream`
    /// and walk with `scan_for_copy`, neither has a path `std::fs` could open. A
    /// source left on its parent volume would take the local-to-local fast path
    /// against a path with no inode and stall the transfer on its scan.
    ///
    /// The first path decides: a batch that straddles a route boundary is refused
    /// before this is asked ([`source_on_another_volume`](Self::source_on_another_volume)).
    ///
    /// [`RoutedKind`] rather than a bool, because the routes part ways on a
    /// MOVE: an archive can delete the source entries afterwards, a snapshot can't.
    pub async fn resolve_source_volume(
        &self,
        volume_id: &VolumeId,
        first_path: Option<&AppPath>,
    ) -> Option<(Arc<dyn Volume>, Option<RoutedKind>)> {
        let manager = self.host().volumes();
        let Some(path) = first_path else {
            return manager.get(volume_id).map(|v| (v, None));
        };
        // Pure string gate, so an ordinary local/remote path skips the resolve below.
        if !manager.routes_over_its_parent(path) {
            return manager.get(volume_id).map(|v| (v, None));
        }
        // Parent-aware resolve (local `std::fs` OR remote via the parent's own I/O)
        // for the archive half, lexical for the git half. A mislabeled `.zip`, a
        // `.git` that isn't a repository, or a switched-off portal all degrade to the
        // parent volume with no route.
        let resolved = manager.resolve(volume_id, path).await;
        match resolved.volume {
            Some(volume) => Some((volume, resolved.routed)),
            // The volume vanished between the route and the read (an unmount race).
            None => manager.get(volume_id).map(|v| (v, None)),
        }
    }

    /// The one volume a batch's sources read through ([`Self::resolve_source_volume`]),
    /// and which route it is: refused whole when the batch straddles a route boundary
    /// ([`Self::source_on_another_volume`]), or when nothing is registered under
    /// `volume_id`.
    pub(crate) async fn one_source_volume(
        &self,
        volume_id: &VolumeId,
        sources: &[AppPathBuf],
    ) -> Result<(Arc<dyn Volume>, Option<RoutedKind>), WriteOperationError> {
        if let Some(path) = self.source_on_another_volume(volume_id, sources).await {
            return Err(WriteOperationError::SourcesSpanVolumes {
                path: failed_path_text(&path),
            });
        }
        match self
            .resolve_source_volume(volume_id, sources.first().map(|p| &**p))
            .await
        {
            Some(found) => Ok(found),
            None => Err(source_volume_missing(self.host(), volume_id, sources).await),
        }
    }
}

/// A volume's root as a refusal names it, as the volume engine names a path (`failed_path_text`).
fn shown_root(root: &AppPath) -> String {
    failed_path_text(root)
}

/// Refuses a MOVE whose sources sit on a read-only routed volume that has no
/// delete to give: a copy out would run, and then the source half of the move
/// could never happen. Refusing before anything starts is the honest outcome,
/// and the copy the user actually can do is one keystroke away.
///
/// Named for the source volume and tagged [`ReadOnlySide::Source`], so the
/// frontend renders the sentence about the half that actually refused: "`.git`
/// is read-only. You can copy files out of it, but not move them out." Telling
/// this user to choose a different destination would send them to fix the half
/// that was fine.
fn source_cannot_give_up_its_files(source_volume: &Arc<dyn Volume>) -> WriteOperationError {
    WriteOperationError::ReadOnlyDevice {
        path: shown_root(source_volume.root()),
        device_name: Some(source_volume.name().to_string()),
        side: ReadOnlySide::Source,
    }
}

/// Refuses a transfer INTO a read-only routed volume (a repo's virtual `.git`
/// trees, a restic repo's snapshots). A drop onto a snapshot has nowhere to land: every mutation method on
/// the volume answers `NotSupported`, so without this the transfer would start,
/// build its plan, and fail on the first write with a half-drawn dialog.
///
/// A `.zip` destination is NOT this case: it routes to the archive-edit driver,
/// which really does write.
pub(crate) fn destination_takes_no_writes(dest_volume: &Arc<dyn Volume>) -> WriteOperationError {
    WriteOperationError::ReadOnlyDevice {
        path: shown_root(dest_volume.root()),
        device_name: Some(dest_volume.name().to_string()),
        side: ReadOnlySide::Destination,
    }
}

/// Refuses a transfer whose source binding the route it landed on cannot honour.
///
/// The archive-changeset routes plan their own work from a `dir_read::walk` rather than
/// the per-source engine, so they have nowhere to apply an `ExpectedSources` yet.
/// Running one unbound is the exact failure a binding exists to prevent, acting
/// on a file nobody reviewed, and dropping it silently is worse than refusing
/// because nothing downstream would ever say so. Never run it unbound instead.
fn route_cannot_hold_a_binding(route: &str) -> WriteOperationError {
    WriteOperationError::IoError {
        path: String::new(),
        message: (format!(
            "This transfer runs as an archive changeset ({route}), which can't yet hold its sources to what was reviewed."
        )).into(),
    }
}

/// The refusal for "Only some files" on any start but a copy out to a folder (#707). The dialog
/// never offers it there, and an engine that can't hold one must say so, ❌ never drop it: a copy
/// into a zip would pack what the person left out, and a move would take it along.
pub(crate) fn refuse_a_filter_here(filter: &NameFilter, route: &str) -> Result<(), WriteOperationError> {
    if CopyFilter::of(filter).takes_everything() {
        return Ok(());
    }
    Err(WriteOperationError::IoError {
        path: String::new(),
        message: format!("Only a copy to a folder can take only some files, and this is {route}.").into(),
    })
}

/// The refusal for a batch whose source volume isn't registered, named by its
/// first source (`unregistered_volume_error`).
pub(crate) async fn source_volume_missing(
    host: &host::EngineHost,
    volume_id: &VolumeId,
    source_paths: &[AppPathBuf],
) -> WriteOperationError {
    let path = source_paths
        .first()
        .map_or_else(|| volume_id.to_string(), |p| failed_path_text(p));
    unregistered_volume_error(host, volume_id, &path, PathRole::Source).await
}

/// The refusal for a destination volume that isn't registered, named by the
/// destination the caller sent.
async fn dest_volume_missing(host: &host::EngineHost, volume_id: &VolumeId, dest_path: &str) -> WriteOperationError {
    unregistered_volume_error(host, volume_id, dest_path, PathRole::Destination).await
}

impl crate::Operations {
    /// Starts a copy across volume types, resolving both ends first.
    ///
    /// **This is also how an EXTRACT runs.** There is no `Extract` in
    /// `WriteOperationType` and there should not be one: pulling entries out of a
    /// `.zip` is a copy whose source volume happens to be an `ArchiveVolume`, which
    /// [`Self::resolve_source_volume`] arranges. `ArchiveSubkind::Extract` is an
    /// operation-log label, not a second execution path. Extracting one WHOLE archive
    /// has a start of its own (`extract/start.rs`), and is the same copy from there on.
    #[allow(
        clippy::too_many_arguments,
        reason = "both volumes travel with their ids, and the source binding is a separate input from the config on purpose (a bound op and a user-started one must share one config); a bag struct would shuffle the same fields"
    )]
    async fn route_volume_copy(
        &self,
        events: Arc<dyn OperationEventSink>,
        source_volume_id: VolumeId,
        source_paths: Vec<AppPathBuf>,
        dest_volume_id: VolumeId,
        dest_path: String,
        config: VolumeCopyConfig,
        initiator: Initiator,
        expected_sources: Option<ExpectedSources>,
    ) -> Result<WriteOperationStartResult, WriteOperationError> {
        // An agent's answers decide every policy that would ask a person, so no
        // engine below reads one (`VolumeCopyConfig::held_to_its_answers`).
        let config = config.held_to_its_answers();
        // What an Overwrite replaces on a mounted share can be a link, whose target would go
        // (`share_links.rs`). Before either end is taken: both may be that share.
        self.host().volumes().connect_share_soon(&dest_volume_id).await;
        // Route a source a route serves to its read-only volume: an archive-inner
        // batch to its `ArchiveVolume` (extract-out), a snapshot path to the repo's
        // `GitPortalVolume` (copy out of `.git/branches/<name>/…`). Both then read
        // through the cross-volume engine.
        let (source_volume, source_route) = self.one_source_volume(&source_volume_id, &source_paths).await?;
        let typed_sources = source_paths;

        // A `.zip`-crossing dest routes the whole copy to the managed archive-edit
        // driver (one `{ add }` changeset).
        let ResolvedDestination {
            volume: dest_volume,
            routed: dest_routed,
            path: dest_path,
        } = self.resolve_destination(&dest_volume_id, dest_path).await?;

        let into_zip = dest_routed == Some(RoutedKind::Archive);
        if into_zip {
            refuse_a_filter_here(&config.only_files, "a copy into a zip")?;
        }
        if into_zip && expected_sources.is_some() {
            return Err(route_cannot_hold_a_binding("copy into a zip"));
        }
        let dest_app = landing_parent(&dest_volume, &dest_path, into_zip)?;
        let dest_app = self.landing_beside(&source_volume_id, &dest_volume_id, dest_app);
        if into_zip {
            refuse_per_source_leaves_here(&config.leaves, Changeset::Into, &dest_app)?;
        }
        validate_leaves_for_route(
            &config.leaves,
            &source_volume,
            &typed_sources,
            &dest_volume,
            &dest_app,
            into_zip,
        )?;
        let lands_in = (!into_zip).then_some((dest_volume.as_ref(), &*dest_app));
        refuse_twin_transfer(self.host(), &source_volume_id, &typed_sources, lands_in, &config.leaves).await?;
        refuse_landing_on_its_own_archive(
            &source_volume,
            source_route,
            &typed_sources,
            &dest_volume,
            &dest_app,
            &config.leaves,
        )
        .await?;

        if into_zip {
            refuse_zip_edit_when_rollbackable(config.answers.as_ref(), &dest_app)?;
            return self
                .route_archive_copy_into_with_provenance(
                    events,
                    source_volume,
                    typed_sources,
                    dest_app,
                    dest_volume_id,
                    config.conflict_resolution,
                    config.progress_interval_ms,
                    false,
                    config.compression_level,
                    config.preview_id.clone(),
                    super::journal::ArchiveProvenance::edit(initiator),
                    config.leaves.clone(),
                    config.accept_hidden_links,
                )
                .await;
        }

        self.copy_between_volumes(
            events,
            source_volume_id,
            source_volume,
            typed_sources,
            dest_volume_id,
            dest_volume,
            dest_app,
            config,
            initiator,
            SourcesAtTurn::AsAsked(expected_sources),
        )
        .await
    }

    /// Starts a move across volume types. Handles same-volume (native rename/move),
    /// both-local (native move), cross-volume (copy + delete), out of a `.zip` (the
    /// compound move-out op), and into one (an archive changeset).
    #[allow(
        clippy::too_many_arguments,
        reason = "both volumes travel with their ids, and the source binding is a separate input from the config on purpose (a bound op and a user-started one must share one config); a bag struct would shuffle the same fields"
    )]
    async fn route_volume_move(
        &self,
        events: Arc<dyn OperationEventSink>,
        source_volume_id: VolumeId,
        source_paths: Vec<AppPathBuf>,
        dest_volume_id: VolumeId,
        dest_path: String,
        config: VolumeCopyConfig,
        initiator: Initiator,
        expected_sources: Option<ExpectedSources>,
        #[cfg(not(target_family = "wasm"))] mut clock: crate::StartClock,
    ) -> Result<WriteOperationStartResult, WriteOperationError> {
        // As `route_volume_copy` does.
        let config = config.held_to_its_answers();
        refuse_a_filter_here(&config.only_files, "a move")?;
        let typed_sources = source_paths;
        // Never the person's own home folder, nor a folder holding it: a move onto
        // another volume is copy-then-delete (`home_folder.rs`).
        if let Some(refusal) = self.home_folder_guard(&source_volume_id, &typed_sources, HomeFolderAction::Move) {
            return Err(refusal);
        }
        // As `route_volume_copy` does.
        self.host().volumes().connect_share_soon(&dest_volume_id).await;
        // Off a share, never through a link the share hides (`move_links.rs`).
        let (source_volume_id, typed_sources) = self
            .move_sources(
                source_volume_id,
                typed_sources,
                (&dest_volume_id, &dest_path),
                &config.leaves,
                config.accept_hidden_links,
                expected_sources.is_none() && !config.leaves.is_per_source(),
            )
            .await?;
        // An archive SOURCE routes to the compound move-out op (extract via the copy
        // engine, then a batch `{ delete }` archive rewrite once the extract lands).
        // A snapshot source (git or restic) has no delete to pair with the copy,
        // so it's refused below rather than routed anywhere.
        let (source_volume, source_route) = self.one_source_volume(&source_volume_id, &typed_sources).await?;

        // A snapshot can be copied out of, never moved out of: `.git/branches/…` has
        // no file to remove once the copy lands, and neither has a restic
        // snapshot. Refused before the destination is
        // even resolved, so nothing is written and nothing is half-done.
        if source_route.is_some_and(|kind| !kind.can_give_up_files()) {
            return Err(source_cannot_give_up_its_files(&source_volume));
        }

        let ResolvedDestination {
            volume: dest_volume,
            routed: dest_routed,
            path: dest_path,
        } = self.resolve_destination(&dest_volume_id, dest_path).await?;

        // Move OUT of a zip. Takes precedence over the dest-archive branch: a
        // zip→zip move extracts out first (the dest-archive case degrades to a copy
        // failure inside the extract, never data loss).
        let out_of_zip = source_route == Some(RoutedKind::Archive);
        // A move INTO a zip routes to the managed edit driver as one `{ add }`
        // changeset; the local sources are deleted after the commit (move invariant).
        let into_zip = !out_of_zip && dest_routed == Some(RoutedKind::Archive);
        if out_of_zip && expected_sources.is_some() {
            return Err(route_cannot_hold_a_binding("move out of a zip"));
        }
        if into_zip && expected_sources.is_some() {
            return Err(route_cannot_hold_a_binding("move into a zip"));
        }
        let dest_app = landing_parent(&dest_volume, &dest_path, into_zip)?;
        let dest_app = self.landing_beside(&source_volume_id, &dest_volume_id, dest_app);
        if out_of_zip || into_zip {
            let changeset = if out_of_zip { Changeset::OutOf } else { Changeset::Into };
            refuse_per_source_leaves_here(&config.leaves, changeset, &dest_app)?;
        }
        validate_leaves_for_route(
            &config.leaves,
            &source_volume,
            &typed_sources,
            &dest_volume,
            &dest_app,
            into_zip,
        )?;

        let lands_in = (!into_zip).then_some((dest_volume.as_ref(), &*dest_app));
        refuse_twin_transfer(self.host(), &source_volume_id, &typed_sources, lands_in, &config.leaves).await?;
        #[cfg(not(target_family = "wasm"))]
        clock.lap("the home-folder guard, the volumes, the leaves, and the names");
        if out_of_zip || into_zip {
            refuse_zip_edit_when_rollbackable(config.answers.as_ref(), &dest_app)?;
        }
        if out_of_zip {
            refuse_landing_on_its_own_archive(
                &source_volume,
                source_route,
                &typed_sources,
                &dest_volume,
                &dest_app,
                &config.leaves,
            )
            .await?;
            return self
                .route_archive_move_out(
                    events,
                    source_volume_id,
                    source_volume,
                    typed_sources,
                    dest_volume_id,
                    dest_volume,
                    dest_app,
                    config,
                    initiator,
                )
                .await;
        }

        if into_zip {
            return self
                .route_archive_copy_into_with_provenance(
                    events,
                    source_volume,
                    typed_sources,
                    dest_app,
                    dest_volume_id,
                    config.conflict_resolution,
                    config.progress_interval_ms,
                    true,
                    config.compression_level,
                    config.preview_id.clone(),
                    super::journal::ArchiveProvenance::edit(initiator),
                    config.leaves.clone(),
                    config.accept_hidden_links,
                )
                .await;
        }

        self.move_between_volumes_timed(
            events,
            source_volume_id,
            source_volume,
            typed_sources,
            dest_volume_id,
            dest_volume,
            dest_app,
            config,
            TargetNames::default(),
            initiator,
            expected_sources,
            #[cfg(not(target_family = "wasm"))]
            clock,
        )
        .await
    }

    /// [`Self::route_volume_copy`], and the started operation keeps a way to start again
    /// should it fail: the queue window's Retry on its row (`retry.rs`).
    #[allow(
        clippy::too_many_arguments,
        reason = "the same request `route_volume_copy` takes, passed through whole"
    )]
    pub async fn start_volume_copy(
        &self,
        events: Arc<dyn OperationEventSink>,
        source_volume_id: VolumeId,
        source_paths: Vec<AppPathBuf>,
        dest_volume_id: VolumeId,
        dest_path: String,
        config: VolumeCopyConfig,
        initiator: Initiator,
        expected_sources: Option<ExpectedSources>,
    ) -> Result<WriteOperationStartResult, WriteOperationError> {
        // Each path at the root its share answers at now, repeats and trailing `/` gone.
        let PlacedTransfer {
            source_paths,
            dest_path,
            config,
            expected_sources,
        } = self
            .placed_transfer(
                (&source_volume_id, source_paths),
                (&dest_volume_id, dest_path),
                config,
                expected_sources,
            )
            .await;
        let recipe = RetryRecipe {
            start: RetryStart::Copy,
            events: Arc::clone(&events),
            source_volume_id: source_volume_id.clone(),
            source_paths: source_paths.clone(),
            dest_volume_id: dest_volume_id.clone(),
            dest_path: dest_path.clone(),
            config: config.clone(),
            initiator,
            stayed: None,
            served: Served::default(),
        };
        let started = self
            .route_volume_copy(
                events,
                source_volume_id,
                source_paths,
                dest_volume_id,
                dest_path,
                config,
                initiator,
                expected_sources,
            )
            .await?;
        attach_retry(self, &OperationId::from_wire(started.operation_id.as_str()), recipe);
        Ok(started)
    }

    /// [`Self::route_volume_move`], and the started operation keeps a way to start again
    /// should it fail, like [`Self::start_volume_copy`].
    #[allow(
        clippy::too_many_arguments,
        reason = "the same request `route_volume_move` takes, passed through whole"
    )]
    pub async fn start_volume_move(
        &self,
        events: Arc<dyn OperationEventSink>,
        source_volume_id: VolumeId,
        source_paths: Vec<AppPathBuf>,
        dest_volume_id: VolumeId,
        dest_path: String,
        config: VolumeCopyConfig,
        initiator: Initiator,
        expected_sources: Option<ExpectedSources>,
    ) -> Result<WriteOperationStartResult, WriteOperationError> {
        // The stopwatch runs from here, so a local move's laps include the routing (#1952).
        #[cfg(not(target_family = "wasm"))]
        let mut clock = crate::StartClock::new("move start");
        // Each path at the root its share answers at now, repeats and trailing `/` gone.
        let PlacedTransfer {
            source_paths,
            dest_path,
            config,
            expected_sources,
        } = self
            .placed_transfer(
                (&source_volume_id, source_paths),
                (&dest_volume_id, dest_path),
                config,
                expected_sources,
            )
            .await;
        let ends = Ends {
            source: source_volume_id.clone(),
            destination: dest_volume_id.clone(),
            folder: dest_path.clone(),
        };
        let (config, goes_on_from) = self.going_on(config, &ends);
        let recipe = RetryRecipe {
            start: RetryStart::Move,
            events: Arc::clone(&events),
            source_volume_id: source_volume_id.clone(),
            source_paths: source_paths.clone(),
            dest_volume_id: dest_volume_id.clone(),
            dest_path: dest_path.clone(),
            config: config.clone(),
            initiator,
            stayed: None,
            served: Served::default(),
        };
        #[cfg(not(target_family = "wasm"))]
        clock.lap("collapsing repeats and the retry recipe");
        let started = self
            .route_volume_move(
                events,
                source_volume_id,
                source_paths,
                dest_volume_id,
                dest_path,
                config,
                initiator,
                expected_sources,
                #[cfg(not(target_family = "wasm"))]
                clock,
            )
            .await;
        let id = started.as_ref().ok();
        let id = id.map(|started| OperationId::from_wire(started.operation_id.as_str()));
        self.went_on(goes_on_from.as_ref(), id.as_ref());
        let started = started?;
        attach_retry(self, &OperationId::from_wire(started.operation_id.as_str()), recipe);
        Ok(started)
    }

    /// Compresses `source_paths` into a fresh ZIP at `dest_zip_path` on
    /// `dest_volume_id`. The destination may be local or remote.
    ///
    /// ⚠️ **An existing archive at the target is overwritten, deliberately.** The
    /// validated fresh ZIP replaces it only at publication. Such a replacement is the
    /// one transfer this engine can't reverse after completion (the prior bytes aren't
    /// retained). Disclose that before approval, ❌ never refuse it here: if a
    /// person can do it from the dialog, an operation they approved does the same
    /// thing.
    #[allow(
        clippy::too_many_arguments,
        reason = "both endpoints with their ids, the config, the encryption, and the initiator: the request a compress dialog sends"
    )]
    pub async fn start_volume_compress(
        &self,
        events: Arc<dyn OperationEventSink>,
        source_volume_id: VolumeId,
        source_paths: Vec<AppPathBuf>,
        dest_volume_id: VolumeId,
        dest_zip_path: String,
        config: VolumeCopyConfig,
        encryption: Option<CompressEncryption>,
        initiator: Initiator,
    ) -> Result<WriteOperationStartResult, WriteOperationError> {
        let config = config.held_to_its_answers();
        refuse_a_filter_here(&config.only_files, "a compress")?;
        // A path the list names twice is one item (`wire_paths::distinct_sources`).
        // Each path at the root its share answers at now (`serving_root.rs`).
        let source_paths = distinct_sources(self.serving_root(&source_volume_id).await.places(source_paths));
        let dest_zip_path = self.serving_root(&dest_volume_id).await.place_text(dest_zip_path);
        // The archive it replaces can be a link too, as in `route_volume_copy`.
        self.host().volumes().connect_share_soon(&dest_volume_id).await;
        // Route a routed source batch to its read-only volume, so compressing reads
        // through it: from inside a `.zip`, or from a repo's snapshots.
        let (mut source_volume, source_route) = self.one_source_volume(&source_volume_id, &source_paths).await?;
        let mut source_volume_id = source_volume_id;
        // One that moves its originals asks what their delete will ask (`share_links.rs`): that
        // delete takes only what this read over the same connection.
        if config.remember_originals && source_route.is_none() {
            let keyed: Vec<_> = source_paths.iter().map(|path| start_key(path)).collect();
            match way_into(self.host(), &source_volume_id, &keyed, config.accept_hidden_links).await {
                Ok(WayIn::Direct { volume_id, .. }) => source_volume_id = volume_id,
                Ok(WayIn::AsAsked) if config.accept_hidden_links => {}
                Ok(WayIn::AsAsked) => self.host().volumes().connect_share_soon(&source_volume_id).await,
                // No connection gets more out of this server, and packing removes nothing: only
                // the delete asks.
                Err(WriteOperationError::FoldersMayBeLinks { why, .. }) if why.is_the_servers_word() => {}
                Err(refusal) => return Err(refusal),
            }
            // Asking may have put another connection behind the id, whatever it answered.
            (source_volume, _) = self.one_source_volume(&source_volume_id, &source_paths).await?;
        }
        refuse_shared_source_names(self.host(), &source_volume_id, &source_paths).await?;

        // A new `.zip` resolves to its PARENT drive (nothing routes through an archive
        // that does not exist). `compress_start` owns staging and publication there.
        // Anchored on the drive first, typed, so the route question gets the place
        // the box names (`resolve_destination` does the same, #1369).
        let volumes: &dyn host::OperationVolumes = self.host().volumes();
        let Some(drive) = volumes.get(&dest_volume_id) else {
            return Err(dest_volume_missing(self.host(), &dest_volume_id, &dest_zip_path).await);
        };
        let anchored = resolve_dest_path(&drive, &dest_zip_path).map_err(|_| no_such_destination(&dest_zip_path))?;
        let resolved = volumes.resolve(&dest_volume_id, &anchored).await;
        // The archive's own path is the drive's, whatever holds it now: this replaces it.
        if let Some(kind) = resolved.unconfirmed
            && volumes.routes_over_its_parent(&anchored)
        {
            return Err(destination_undecided(kind, &anchored));
        }
        let Some(dest_volume) = resolved.volume else {
            return Err(dest_volume_missing(self.host(), &dest_volume_id, &dest_zip_path).await);
        };

        let dest_zip_path =
            resolve_dest_path(&dest_volume, &anchored.wire()).map_err(|_| no_such_destination(&dest_zip_path))?;
        // An archive no lookup finds is one this one can't replace, and would stand beside.
        if let (Some(folder), Some(name)) = (dest_zip_path.parent(), label_of(&dest_zip_path)) {
            refuse_unreachable_look_alikes(self.host(), dest_volume.as_ref(), folder, vec![name], &[]).await?;
        }

        self.compress_start_leaving_out(
            events,
            source_volume,
            // `x/link/` names the link, ❌ never its target (`wire_paths.rs`): each at its
            // canonical twin, which drops the trailing `/`.
            source_paths.iter().map(|path| start_key(path)).collect(),
            dest_zip_path,
            dest_volume_id,
            config.conflict_resolution,
            config.progress_interval_ms,
            // The password rides beside the config, ❌ never in it: the config is
            // `Debug`, cloned into retry recipes, and shared with copy and move.
            CompressSettings {
                level: config.compression_level,
                encryption,
                remember_originals_on: config.remember_originals.then_some(source_volume_id.clone()),
                source_volume_id: Some(source_volume_id),
                // `compress_start_leaving_out` sets it from the destination's name.
                ..CompressSettings::default()
            },
            config.preview_id.clone(),
            initiator,
            config.os_junk_files,
            config.answers,
        )
        .await
    }
}

/// A copy or move into or out of an archive rewrites it in place, which no undo reverses
/// (`ZipEditUnsupported`). An operation told it's fully rollbackable (`requires_rollbackable`) is
/// refused here, before any archive code runs: invariant 9 of the agent-access plan. `at` names
/// the place it was headed for.
fn refuse_zip_edit_when_rollbackable(
    answers: Option<&super::types::StartAnswers>,
    at: &AppPath,
) -> Result<(), WriteOperationError> {
    if answers.is_some_and(|answers| answers.requires_rollbackable) {
        return Err(WriteOperationError::DestinationExists {
            path: at.wire().into_owned(),
        });
    }
    Ok(())
}

mod destination;
mod landing;
mod move_links;
mod renames;
mod retry;
mod source_routes;
#[cfg(any(test, feature = "testing"))]
pub(crate) use source_routes::gate_answers;
#[cfg(test)]
mod tests;
