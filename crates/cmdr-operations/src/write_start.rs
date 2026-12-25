//! The same-`root` delete and trash starts every host calls: each asks the host
//! whether `root` is its local disk and hands the operation to the local engine
//! (`local_start.rs`) when it is, else to the volume engine. A host with no local
//! disk (the browser demo, where `local_start.rs` isn't compiled) takes the volume
//! path every time. Each is an [`Operations`] method. Move has no start here: every
//! move goes through `start_volume_move` (`routing.rs`).

use std::sync::Arc;

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::log_private::LogPrivate;
use cmdr_operation_log::types::Initiator;

use super::routed_writes::first_routed;
use super::share_links::{WayIn, by_the_shares_name, way_into};
use super::source_binding::ExpectedSources;
use super::twin_names::refuse_shared_source_names;
use super::types::{
    HomeFolderAction, ReadOnlySide, WriteOperationConfig, WriteOperationError, WriteOperationStartResult,
};
use super::wire_paths::{distinct_sources, distinct_sources_with, start_key, start_natives};
use super::{OperationEventSink, Operations};

impl Operations {
    /// Starts a delete operation in the background.
    ///
    /// Recursively deletes files and directories. When `volume_id` is provided and
    /// is not the default volume, routes through `delete_volume_files_with_progress`
    /// which uses the Volume trait (needed for MTP and other non-local volumes).
    /// `expected_sources` is the caller's source binding, or `None` for the ordinary
    /// user-started case. `source_binding.rs`.
    pub async fn delete_files_start(
        &self,
        events: Arc<dyn OperationEventSink>,
        sources: Vec<AppPathBuf>,
        config: WriteOperationConfig,
        volume_id: Option<String>,
        initiator: Initiator,
        expected_sources: Option<ExpectedSources>,
    ) -> Result<WriteOperationStartResult, WriteOperationError> {
        // A path the list names twice is one item (`wire_paths::distinct_sources`).
        let volume_id_str = volume_id.unwrap_or_else(|| "root".to_string());
        // Each one at the root its share answers at now (`serving_root.rs`).
        let root = self.serving_root(&volume_id_str).await;
        let typed_sources = distinct_sources(root.places(sources));
        let expected_sources = root.bound(expected_sources);

        log::info!(
            "delete_files_start: sources={}, volume={}, dry_run={}",
            LogPrivate::path_list(&typed_sources),
            volume_id_str,
            config.dry_run
        );

        // Never the person's own home folder, nor a folder holding it (`home_folder.rs`).
        if let Some(refusal) = self.home_folder_guard(&volume_id_str, &typed_sources, HomeFolderAction::Delete) {
            return Err(refusal);
        }

        // Deleting entries INSIDE a zip is a mutation: route to the managed archive-edit
        // driver as a single `{ delete }` changeset (a rewrite, not per-entry). The
        // `.zip` file itself is a regular file — deleting it stays on the normal path.
        // Parent-aware detection (not the `std::fs`-only sync predicate) so a delete
        // inside a REMOTE zip (direct SMB / MTP) also reaches the driver instead of
        // falling through to a confusing parent-volume delete.
        let first_is_archive_inner = match typed_sources.first() {
            Some(s) => self.host().volumes().path_is_inside_archive(&volume_id_str, s).await,
            None => false,
        };
        if first_is_archive_inner {
            return self
                .route_archive_delete(
                    events,
                    &typed_sources,
                    &volume_id_str,
                    config.progress_interval_ms,
                    config.preview_id.clone(),
                    config.packed_by.clone(),
                    initiator,
                )
                .await;
        }

        // Anything else a route serves (a repo's `.git/<category>/` trees, or an in-zip
        // path behind a first source that isn't one) is read-only, and the drive
        // underneath would delete a real entry (`routed_writes.rs`).
        if let Some(routed) = first_routed(self.host(), &volume_id_str, &typed_sources).await {
            return Err(routed.transfer_refusal(ReadOnlySide::Source));
        }

        // Never the other of two files one name shows (`twin_names.rs`).
        refuse_shared_source_names(self.host(), &volume_id_str, &typed_sources).await?;

        // Never through a link a share hides: over its direct connection, or refused
        // (`share_links.rs`). The run asks again once it has its lanes.
        let keyed: Vec<_> = typed_sources.iter().map(|source| start_key(source)).collect();
        // `~/nas/x` with `nas` a link to a share: only the share's own name for it goes over the
        // connection. A caller's binding and a compress's record know the sources as they came.
        let renamed = if expected_sources.is_none() && config.packed_by.is_none() {
            by_the_shares_name(self.host(), &volume_id_str, &keyed).await
        } else {
            None
        };
        let by_its_name = renamed.is_some();
        let (asked_on, asked) = renamed.unwrap_or_else(|| (volume_id_str.clone(), keyed.clone()));
        let way = way_into(self.host(), &asked_on, &asked, config.accept_hidden_links).await?;
        let (volume_id_str, keyed, typed_sources) = match way {
            WayIn::AsAsked => {
                // A compress's originals go over whatever it read them over.
                if config.packed_by.is_none() && !config.accept_hidden_links {
                    self.host().volumes().connect_share_soon(&asked_on).await;
                }
                let direct = |share: &str| (self.host().volumes().get(share)).is_some_and(|v| v.local_path().is_none());
                match by_its_name && direct(&asked_on) {
                    true => (asked_on, asked.clone(), asked),
                    false => (volume_id_str, keyed, typed_sources),
                }
            }
            WayIn::Direct { volume_id, .. } => (volume_id, asked.clone(), asked),
        };

        // Only the native engine's crossing below reads these, and the browser has none.
        #[cfg(target_family = "wasm")]
        let _ = typed_sources;
        // A compress's originals always take the volume route, a local disk's too: the
        // sweep that vouches for each file runs there (`delete/packed_sweep.rs`).
        #[cfg(not(target_family = "wasm"))]
        if config.packed_by.is_none() && self.host().volumes().local_disk(&volume_id_str).is_some() {
            // The native engine's one crossing (`wire_paths::start_native`): `x/link/` names the
            // link, ❌ never its target, so the delete never empties it.
            let sources = start_natives(&typed_sources)?;
            return self
                .local_delete_start(events, sources, config, initiator, expected_sources)
                .await;
        }
        // Volume-aware delete: its body is async (the `Volume` trait's I/O is), so
        // it owns its own deferred start rather than riding `start_write_operation`.
        // `delete/volume_start.rs`.
        Ok(self.start_volume_delete(events, keyed, config, volume_id_str, initiator, expected_sources))
    }

    /// Starts a trash operation in the background.
    ///
    /// Moves top-level items to the macOS Trash via `NSFileManager.trashItemAtURL`.
    /// Supports cancellation between items and partial failure (some items may fail
    /// while others succeed).
    /// `expected_sources` is the caller's source binding, or `None` for the ordinary
    /// user-started case. `source_binding.rs`.
    ///
    /// ⚠️ `item_sizes` is positional, so the binding filters both halves together.
    pub async fn trash_files_start(
        &self,
        events: Arc<dyn OperationEventSink>,
        sources: Vec<AppPathBuf>,
        item_sizes: Option<Vec<u64>>,
        config: WriteOperationConfig,
        initiator: Initiator,
        expected_sources: Option<ExpectedSources>,
    ) -> Result<WriteOperationStartResult, WriteOperationError> {
        // A path the list names twice is one item, its size going with it
        // (`wire_paths::distinct_sources_with`).
        let (typed_sources, item_sizes) = distinct_sources_with(sources, item_sizes);
        log::info!("trash_files_start: sources={}", LogPrivate::path_list(&typed_sources));

        // Never the person's own home folder, nor a folder holding it
        // (`home_folder.rs`). Before the preview is freed: the dialog that asked
        // is still up and owns it.
        if let Some(refusal) = self.home_folder_guard(
            cmdr_fs::volume::DEFAULT_VOLUME_ID,
            &typed_sources,
            HomeFolderAction::Delete,
        ) {
            return Err(refusal);
        }

        // ❌ Trash does NOT wait for the confirming dialog's scan preview, and this
        // is the one operation that doesn't. `trashItemAtURL` is atomic per
        // top-level item: trash walks nothing, so there is no second walk to
        // serialize against and no cached result to consume — waiting would be pure
        // delay, and on a big tree a long one. Nothing downstream will consume the
        // preview either, so free it here rather than leaving an ownerless walk to
        // finish for nobody and its result to sit until a TTL sweep. (The dialog
        // can't free it: it sets `confirmed` and deliberately skips its own
        // cleanup, because on the DELETE path the operation does consume it.)
        if let Some(preview_id) = &config.preview_id {
            self.cancel_scan_preview(preview_id);
        }

        // A routed path is read-only, as for delete (`routed_writes.rs`).
        if let Some(routed) = first_routed(self.host(), cmdr_fs::volume::DEFAULT_VOLUME_ID, &typed_sources).await {
            return Err(routed.transfer_refusal(ReadOnlySide::Source));
        }

        // Never the other of two files one name shows (`twin_names.rs`).
        refuse_shared_source_names(self.host(), cmdr_fs::volume::DEFAULT_VOLUME_ID, &typed_sources).await?;

        #[cfg(not(target_family = "wasm"))]
        if self
            .host()
            .volumes()
            .local_disk(cmdr_fs::volume::DEFAULT_VOLUME_ID)
            .is_some()
        {
            // The native engine's one crossing (`wire_paths::start_native`): `x/link/` names the
            // link, ❌ never its target.
            let sources = start_natives(&typed_sources)?;
            return self
                .local_trash_start(events, sources, item_sizes, config, initiator, expected_sources)
                .await;
        }
        // The OS trash is the local disk's; a host with none (the browser demo) has
        // no Trash, which is exactly what a share without one answers.
        let _ = (events, item_sizes, initiator, expected_sources);
        Err(WriteOperationError::TrashNotSupported {
            path: typed_sources
                .first()
                .map(|p| start_key(p).wire().into_owned())
                .unwrap_or_default(),
        })
    }
}
