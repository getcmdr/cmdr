//! A move into a zip removing its originals, once the zip holds them all. A child of `copy_into.rs`.

use std::collections::HashSet;
use std::sync::Arc;

use cmdr_fs::app_path::AppPath;
use cmdr_fs::log_error::LogError;
use cmdr_fs::log_private::LogPrivate;
use cmdr_operation_log::types::OperationId;

use super::MaterializedSources;
use crate::OperationEventSink;
use crate::held_by_archive::{HeldByArchive, PackedSource};
use crate::state::WriteOperationState;
use crate::transfer::left_in_source::LeftInSource;
use crate::transfer::originals_progress::OriginalsProgress;
use crate::transfer::volume::{
    CarriedSource, Removals, Sparing, Swept, label_of, leftover_folder_name, source_not_removed, sweep_carried_source,
};
use crate::types::{OriginalsStillInPlace, WriteOperationError, WriteOperationType};

/// How removing the originals ended, once the zip held them all.
pub(super) enum OriginalsAfter {
    /// It went through every one (none, for a copy): what had to stay in the source.
    Removed(LeftInSource),
    /// A Cancel stopped it: the originals that still stand, whole or in part. The
    /// zip keeps everything.
    StillInPlace(OriginalsStillInPlace),
}

impl MaterializedSources {
    /// Removes the ORIGINAL sources after an into-archive MOVE's rewrite durably
    /// commits (the move invariant: never delete a source before its bytes are
    /// safe). Removes exactly what the move carried, from the ledger stamped
    /// before the read, ❌ never the tree as it stands now: a file saved over or
    /// added in the source meanwhile exists only there, so it stays and the
    /// answer counts it. So does an original that wears something the archive
    /// doesn't hold, by what it wears right before it would go (#2311).
    ///
    /// A source that refuses to go (after the sweep waited out a dropped share)
    /// stops the sweep with `SourceNotRemoved`, exactly as a plain cross-volume
    /// move's does (`transfer/volume/held_sweeps.rs`): the edit committed, so
    /// the item is in both places, nothing is lost, and the person hears that
    /// rather than "moved" (#1695). The sources after it stay too.
    ///
    /// A Cancel stops it at the next delete, inside a folder too (#2277): "Cancel is
    /// not Rollback", so nothing goes after it and nothing comes back out of the
    /// zip. A Pause holds it at the same places.
    /// `landed_in` is the archive the copies went into.
    pub(super) async fn delete_originals(
        &self,
        events: &dyn OperationEventSink,
        operation: (&OperationId, WriteOperationType),
        state: &Arc<WriteOperationState>,
        landed_in: &AppPath,
    ) -> Result<OriginalsAfter, WriteOperationError> {
        let mut left = LeftInSource::default();
        // Nothing was left out, so the two lists pair up.
        let sources = self.carried.iter().zip(&self.absolute);
        let held = HeldByArchive::new(
            state,
            &self.in_the_zip,
            sources.map(|((original, carried), read_at)| PackedSource {
                original: original.clone(),
                read_at: read_at.clone(),
                is_folder: matches!(carried, CarriedSource::Folder(_)),
            }),
        );
        let nothing_skipped = HashSet::new();
        // The originals already gone through that still stand, for something in them had to stay.
        let mut spared = 0;
        // A stage of its own: the rewrite left the bar full, and all of this is still ahead.
        let files_total: usize = self.carried.iter().map(|(_, carried)| carried.file_count()).sum();
        let progress = OriginalsProgress::open(events, state, operation, 0, files_total);
        // The files of the originals gone through, and how many went.
        let (mut files_through, mut files_gone) = (0, 0);
        for (done, (path, carried)) in self.carried.iter().enumerate() {
            let files = carried.file_count();
            let tell = |gone: usize, last: &AppPath| {
                progress.tick(files_through + gone.min(files), || label_of(last));
            };
            // A zip edit has no undo, so nothing asks which files went, only how many.
            let removals = Removals::telling(&tell);
            let swept = sweep_carried_source(
                state,
                &self.source_volume,
                path,
                carried,
                Sparing {
                    held: Some(&held),
                    keeps_streams: false,
                    undated: None,
                    skipped: &nothing_skipped,
                    locked: &crate::locked_sources::LockedPlan::none(),
                },
                &removals,
            )
            .await
            .map_err(|e| {
                state.endings.only_went(files_gone + removals.files_gone(path, carried));
                // `e.path` is the item that actually refused (a leaf inside
                // `path` when the source is a tree), the one the report names.
                log::warn!(
                    target: "archive_edit",
                    "couldn't remove {} of moved source {}: {}",
                    LogPrivate::path(&e.path),
                    LogPrivate::path(path),
                    LogError(&e.error)
                );
                source_not_removed(&e.path, landed_in, e.error)
            })?;
            let Swept::Through(kept) = swept else {
                let still_in_place = spared + (self.carried.len() - done);
                files_gone += removals.files_gone(path, carried);
                state.endings.only_went(files_gone);
                return Ok(OriginalsAfter::StillInPlace(OriginalsStillInPlace::counted(
                    still_in_place,
                    files_gone,
                    Some(files_total - files_gone),
                )));
            };
            let stands = kept.appeared + kept.changed + kept.unproven + kept.unreached + kept.not_held > 0;
            spared += usize::from(stands);
            left.note_packed(
                leftover_folder_name(path, matches!(carried, CarriedSource::Folder(_))),
                kept.appeared,
                kept.changed,
                kept.unproven,
                kept.not_held,
            );
            files_gone += if stands {
                removals.files_gone(path, carried)
            } else {
                files
            };
            files_through += files;
            progress.tick(files_through, || label_of(path));
        }
        progress.close(files_total);
        state.endings.originals_stayed(left.originals_kept());
        Ok(OriginalsAfter::Removed(left))
    }
}
