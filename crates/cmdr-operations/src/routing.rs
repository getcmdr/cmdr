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

use std::path::PathBuf;
use std::sync::Arc;

use super::archive_edit::refuse_landing_on_its_own_archive;
use super::event_sinks::OperationEventSink;
use super::host;
use super::leaf_validation::{refuse_per_source_leaves_here, validate_transfer_leaves, validate_transfer_leaves_at};
use super::routed_writes::{first_routed, routed_transfer_refusal};
use super::source_binding::ExpectedSources;
use super::target_names::{NotAName, TargetNames};
use super::transfer::volume::{
    PathRole, failed_path_text, label_of, native_roots, on_local_root, unregistered_volume_error,
};
use super::twin_names::{refuse_shared_source_names, refuse_twin_transfer, refuse_unreachable_look_alikes};
use super::types::{
    CompressEncryption, CompressSettings, HomeFolderAction, ReadOnlySide, VolumeCopyConfig, WriteOperationError,
    WriteOperationStartResult,
};
use super::wire_paths::{
    distinct_sources, start_key, start_native, start_native_on, start_natives, text_without_trailing_separators,
};
use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::volume::RoutedKind;
use cmdr_fs::volume::Volume;
use cmdr_operation_log::types::Initiator;
use destination::ResolvedDestination;
use destination::no_such_destination;
pub use destination::resolve_dest_path;
#[cfg(test)]
use destination::resolve_dest_path_as;

/// The folder a transfer's sources land in, as its engine takes it: a zip's
/// inner path as anchored on its drive (the archive driver splits it at the
/// boundary), any other destination anchored again on the volume that serves it
/// ([`resolve_dest_path`], idempotent). The routed start validates the leaves
/// against this, once. Crosses into the engine's `std::path` bodies here.
fn landing_parent(
    dest_volume: &Arc<dyn Volume>,
    dest_path: &AppPath,
    into_zip: bool,
) -> Result<AppPathBuf, WriteOperationError> {
    if into_zip {
        return Ok(dest_path.to_owned());
    }
    resolve_dest_path(dest_volume, &dest_path.wire()).map_err(|_| no_such_destination(&dest_path.wire()))
}

/// The routed start's one check of a transfer's leaves
/// (`leaf_validation::validate_transfer_leaves`), in the frame the engine that runs
/// will walk. A both-local transfer runs on the native engines over re-rooted
/// paths (`transfer::volume::on_local_root`), so its leaves are re-keyed the
/// same way and checked by `dev+ino` as well as by name, in the native engines' `std::path` values
/// (`wire_paths::start_native`, crossed here, where only a both-local route needs them); anything else (a zip's inner path, a remote
/// volume) is checked by name in the typed paths as given
/// (`leaf_validation::validate_transfer_leaves_at`).
fn validate_leaves_for_route(
    leaves: &crate::types::TransferLeaves,
    source_volume: &Arc<dyn Volume>,
    source_paths: &[AppPathBuf],
    dest_volume: &Arc<dyn Volume>,
    dest_path: &AppPath,
    into_zip: bool,
) -> Result<(), WriteOperationError> {
    // Sources that keep their own names have nothing to check, and a both-local route would
    // convert every path to native text for it first (4.7 ms of a 10,000-file start).
    if leaves.names_nothing() {
        return Ok(());
    }
    let local_roots = native_roots(source_volume.as_ref(), dest_volume.as_ref());
    let (Some((src_root, _)), false) = (local_roots, into_zip) else {
        return validate_transfer_leaves_at(leaves, source_paths, dest_path);
    };
    let (native_sources, native_dest) = (
        start_natives(source_paths)?,
        start_native_on(dest_volume.as_ref(), dest_path)?,
    );
    let sources: Vec<PathBuf> = native_sources.iter().map(|p| on_local_root(&src_root, p)).collect();
    validate_transfer_leaves(
        &leaves.clone().rebased(|p| on_local_root(&src_root, p)),
        &sources,
        &native_dest,
    )
}

/// For each of `dest_paths`, whether transferring ANY of `source_paths` would land
/// on that very item, which both engines answer by duplicating rather than by
/// asking (`transfer/DETAILS.md` § "Self-collision (duplicating in place)").
///
/// The pre-flight conflict scan asks this AHEAD of the engines, so it has to
/// give the answer the engine that will actually run gives, and the two engines
/// answer identity differently. Same fork as `copy_between_volumes` makes: a
/// both-local transfer is handed to the local engine, whose rule is a proven
/// file id match (`validation::lands_on_itself`, which settles a symlinked parent
/// and a case- or NFC/NFD-differing route, and reports a pair it can't tell apart
/// as the clash the engine asks about); everything else stays on the cross-volume
/// engine, whose rule is one volume, the same parent, and a folded leaf
/// (`is_the_same_item`).
/// Answering it here rather than in each backend's `scan_for_conflicts` is what
/// keeps `SourceItemInfo` a name-and-size DTO with no source path in it.
///
/// ❗ Batched by hashing each side's identity once (`validation::proven_id`,
/// `same_item_key`), ❌ never by pairing: 20 clashes against a 200,000-file
/// selection paired took 19.5 s, and 100,000 clashes never finished. It reads no
/// source when no destination has an id, so a scan that found nothing pays nothing.
///
/// The local arm anchors both sides the way that fork does: `join` for the
/// source (an absolute clipboard path wins over the volume root) and
/// `root_anchored` for the destination (idempotent, so an already-absolute
/// listing path passes through). A path with no native spelling never reaches
/// the native engines (their start refuses it, `wire_paths::start_native`), so
/// nothing lands on or from it.
pub(crate) fn landings_on_a_source(
    source_volume: &Arc<dyn Volume>,
    source_paths: &[AppPathBuf],
    dest_volume: &Arc<dyn Volume>,
    dest_paths: &[&AppPath],
) -> Vec<bool> {
    use std::collections::HashSet;
    match native_roots(source_volume.as_ref(), dest_volume.as_ref()) {
        // Both local: the OS answers by `dev+ino`, on the paths the native engines walk.
        Some((source_root, _)) => {
            let dest_ids: Vec<_> = dest_paths
                .iter()
                .map(|dest| {
                    start_native_on(dest_volume.as_ref(), dest)
                        .ok()
                        .and_then(|dest| super::validation::proven_id(&dest))
                })
                .collect();
            if dest_ids.iter().all(Option::is_none) {
                return vec![false; dest_paths.len()];
            }
            let source_ids: HashSet<_> = source_paths
                .iter()
                .filter_map(|source| start_native(source).ok())
                .filter_map(|source| super::validation::proven_id(&on_local_root(&source_root, &source)))
                .collect();
            dest_ids
                .iter()
                .map(|id| id.is_some_and(|id| source_ids.contains(&id)))
                .collect()
        }
        None if !Arc::ptr_eq(source_volume, dest_volume) => vec![false; dest_paths.len()],
        None => {
            let source_keys: HashSet<_> = source_paths
                .iter()
                .map(|source| super::transfer::volume::same_item_key(source))
                .collect();
            dest_paths
                .iter()
                .map(|dest| source_keys.contains(&super::transfer::volume::same_item_key(dest)))
                .collect()
        }
    }
}

impl crate::Operations {
    /// The first of `paths` that a different volume serves than the first path,
    /// or `None` when one volume serves them all: the drive for every one, or
    /// one route (one archive, one repo's snapshots, one `.git` portal).
    ///
    /// A transfer reads through ONE source volume, and
    /// [`resolve_source_volume`](Self::resolve_source_volume) lets the first path
    /// pick it. A selection that straddles a route boundary (the `Browse
    /// snapshots` row beside the repo's real files, a `.git` category folder
    /// beside the repository's own files) would then read every other item
    /// through the wrong volume, and a move could end half-done. Callers refuse
    /// it whole with [`WriteOperationError::SourcesSpanVolumes`].
    ///
    /// Cheap for an ordinary batch: a path the lexical gate passes is the
    /// drive's with no I/O, and one inside a route already met is that route's.
    pub(crate) async fn source_on_another_volume(&self, volume_id: &str, paths: &[AppPathBuf]) -> Option<AppPathBuf> {
        let manager = self.host().volumes();
        let mut routes_met: Vec<Arc<dyn Volume>> = Vec::new();
        let mut first: Option<Option<Arc<dyn Volume>>> = None;
        for path in paths {
            let serving = if !manager.routes_over_its_parent(path) {
                None
            } else if let Some(route) = routes_met.iter().find(|route| path.starts_with(route.root())) {
                Some(Arc::clone(route))
            } else {
                let resolved = manager.resolve(volume_id, path).await;
                let route = resolved.routed.and(resolved.volume);
                if let Some(route) = &route {
                    routes_met.push(Arc::clone(route));
                }
                route
            };
            match &first {
                None => first = Some(serving),
                Some(expected) => {
                    let same = match (expected, &serving) {
                        (None, None) => true,
                        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                        _ => false,
                    };
                    if !same {
                        return Some(path.clone());
                    }
                }
            }
        }
        None
    }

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
        volume_id: &str,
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
        volume_id: &str,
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
fn destination_takes_no_writes(dest_volume: &Arc<dyn Volume>) -> WriteOperationError {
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

/// The refusal for a batch whose source volume isn't registered, named by its
/// first source (`unregistered_volume_error`).
async fn source_volume_missing(
    host: &host::EngineHost,
    volume_id: &str,
    source_paths: &[AppPathBuf],
) -> WriteOperationError {
    let path = source_paths
        .first()
        .map_or_else(|| volume_id.to_string(), |p| failed_path_text(p));
    unregistered_volume_error(host, volume_id, &path, PathRole::Source).await
}

/// The refusal for a destination volume that isn't registered, named by the
/// destination the caller sent.
async fn dest_volume_missing(host: &host::EngineHost, volume_id: &str, dest_path: &str) -> WriteOperationError {
    unregistered_volume_error(host, volume_id, dest_path, PathRole::Destination).await
}

impl crate::Operations {
    /// Starts a copy across volume types, resolving both ends first.
    ///
    /// **This is also how an EXTRACT runs.** There is no `Extract` in
    /// `WriteOperationType` and there should not be one: pulling entries out of a
    /// `.zip` is a copy whose source volume happens to be an `ArchiveVolume`, which
    /// [`Self::resolve_source_volume`] arranges. `ArchiveSubkind::Extract` is an
    /// operation-log label, not a second execution path.
    #[allow(
        clippy::too_many_arguments,
        reason = "both volumes travel with their ids, and the source binding is a separate input from the config on purpose (a bound op and a user-started one must share one config); a bag struct would shuffle the same fields"
    )]
    async fn route_volume_copy(
        &self,
        events: Arc<dyn OperationEventSink>,
        source_volume_id: String,
        source_paths: Vec<AppPathBuf>,
        dest_volume_id: String,
        dest_path: String,
        config: VolumeCopyConfig,
        initiator: Initiator,
        expected_sources: Option<ExpectedSources>,
    ) -> Result<WriteOperationStartResult, WriteOperationError> {
        // An agent's answers decide every policy that would ask a person, so no
        // engine below reads one (`VolumeCopyConfig::held_to_its_answers`).
        let config = config.held_to_its_answers();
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
        if into_zip && expected_sources.is_some() {
            return Err(route_cannot_hold_a_binding("copy into a zip"));
        }
        let dest_app = landing_parent(&dest_volume, &dest_path, into_zip)?;
        if into_zip {
            refuse_per_source_leaves_here(&config.leaves, &dest_app)?;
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
            expected_sources,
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
        source_volume_id: String,
        source_paths: Vec<AppPathBuf>,
        dest_volume_id: String,
        dest_path: String,
        config: VolumeCopyConfig,
        initiator: Initiator,
        expected_sources: Option<ExpectedSources>,
        #[cfg(not(target_family = "wasm"))] mut clock: crate::StartClock,
    ) -> Result<WriteOperationStartResult, WriteOperationError> {
        // As `route_volume_copy` does.
        let config = config.held_to_its_answers();
        let typed_sources = source_paths;
        // Never the person's own home folder, nor a folder holding it: a move onto
        // another volume is copy-then-delete (`home_folder.rs`).
        if let Some(refusal) = self.home_folder_guard(&source_volume_id, &typed_sources, HomeFolderAction::Move) {
            return Err(refusal);
        }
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
        if out_of_zip || into_zip {
            refuse_per_source_leaves_here(&config.leaves, &dest_app)?;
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
        source_volume_id: String,
        source_paths: Vec<AppPathBuf>,
        dest_volume_id: String,
        dest_path: String,
        config: VolumeCopyConfig,
        initiator: Initiator,
        expected_sources: Option<ExpectedSources>,
    ) -> Result<WriteOperationStartResult, WriteOperationError> {
        // A path the list names twice is one item (`wire_paths::distinct_sources`).
        let source_paths = distinct_sources(source_paths);
        // `x/link/` names the link, ❌ never its target (`wire_paths.rs`): the route
        // trims the sources as it hands them on.
        let dest_path = text_without_trailing_separators(dest_path);
        let recipe = retry::RetryRecipe {
            start: retry::RetryStart::Copy,
            events: Arc::clone(&events),
            source_volume_id: source_volume_id.clone(),
            source_paths: source_paths.clone(),
            dest_volume_id: dest_volume_id.clone(),
            dest_path: dest_path.clone(),
            config: config.clone(),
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
        retry::attach(self, &started.operation_id, recipe);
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
        source_volume_id: String,
        source_paths: Vec<AppPathBuf>,
        dest_volume_id: String,
        dest_path: String,
        config: VolumeCopyConfig,
        initiator: Initiator,
        expected_sources: Option<ExpectedSources>,
    ) -> Result<WriteOperationStartResult, WriteOperationError> {
        // The stopwatch runs from here, so a local move's laps include the routing (#1952).
        #[cfg(not(target_family = "wasm"))]
        let mut clock = crate::StartClock::new("move start");
        // A path the list names twice is one item (`wire_paths::distinct_sources`).
        let source_paths = distinct_sources(source_paths);
        // `x/link/` names the link, ❌ never its target (`wire_paths.rs`): the route
        // trims the sources as it hands them on.
        let dest_path = text_without_trailing_separators(dest_path);
        let recipe = retry::RetryRecipe {
            start: retry::RetryStart::Move,
            events: Arc::clone(&events),
            source_volume_id: source_volume_id.clone(),
            source_paths: source_paths.clone(),
            dest_volume_id: dest_volume_id.clone(),
            dest_path: dest_path.clone(),
            config: config.clone(),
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
            .await?;
        retry::attach(self, &started.operation_id, recipe);
        Ok(started)
    }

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
        volume_id: String,
        renames: Vec<(AppPathBuf, String)>,
        dest_path: String,
        config: VolumeCopyConfig,
        initiator: Initiator,
        expected_sources: Option<ExpectedSources>,
    ) -> Result<WriteOperationStartResult, WriteOperationError> {
        let (typed_sources, names): (Vec<AppPathBuf>, Vec<String>) = renames.into_iter().unzip();
        let dest_path = text_without_trailing_separators(dest_path);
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
        })?;
        // Never the person's own home folder, nor a folder holding it (`home_folder.rs`).
        if let Some(refusal) = self.home_folder_guard(&volume_id, &typed_sources, HomeFolderAction::Rename) {
            return Err(refusal);
        }
        // Plain `get`: the route gates below refuse an in-zip or `.git` source or target.
        let Some(volume) = self.host().volumes().get(&volume_id) else {
            return Err(source_volume_missing(self.host(), &volume_id, &typed_sources).await);
        };
        let dest_app = resolve_dest_path(&volume, &dest_path).map_err(|_| no_such_destination(&dest_path))?;
        // A rename runs on the drive itself, and a route (inside a `.zip`, or a repo's
        // `.git/<category>/` trees) serves these paths read-only (`routed_writes.rs`).
        if let Some((routed, _)) = first_routed(self.host(), &volume_id, &typed_sources).await {
            return Err(routed_transfer_refusal(&routed, ReadOnlySide::Source));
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
        if let Some((routed, _)) = first_routed(self.host(), &volume_id, &targets).await {
            return Err(routed_transfer_refusal(&routed, ReadOnlySide::Destination));
        }
        refuse_shared_source_names(self.host(), &volume_id, &typed_sources).await?;
        refuse_unreachable_look_alikes(self.host(), volume.as_ref(), &dest_app, names, &typed_sources).await?;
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
        source_volume_id: String,
        source_paths: Vec<AppPathBuf>,
        dest_volume_id: String,
        dest_zip_path: String,
        config: VolumeCopyConfig,
        encryption: Option<CompressEncryption>,
        initiator: Initiator,
    ) -> Result<WriteOperationStartResult, WriteOperationError> {
        let config = config.held_to_its_answers();
        // A path the list names twice is one item (`wire_paths::distinct_sources`).
        let source_paths = distinct_sources(source_paths);
        // Route a routed source batch to its read-only volume, so compressing reads
        // through it: from inside a `.zip`, or from a repo's snapshots.
        let (source_volume, _source_route) = self.one_source_volume(&source_volume_id, &source_paths).await?;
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
        let Some(dest_volume) = volumes.resolve(&dest_volume_id, &anchored).await.volume else {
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
                remember_originals_on: config.remember_originals.then_some(source_volume_id),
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
mod retry;
#[cfg(test)]
mod tests;
