//! Whether a write is fully rollbackable, known BEFORE it starts
//! (`Operations::plan_reversibility`, #1993).
//!
//! The history-undo verdict is computed at finalize from what happened
//! (`cmdr_operation_log::capture`). Everything that decides it but a race, a
//! journal write failure, and Linux's trash is knowable up front, from four
//! facts: the operation's kind, its clash policy, the TOP-LEVEL collision shape
//! at the destination, and the volumes' capabilities (routing into an archive,
//! same filesystem or not, a trash). This module reads those and answers one of
//! three ways. The per-reason analysis and the per-kind table this follows:
//! `docs/notes/agent-access/rollbackable-before-start.md`.
//!
//! ❌ Not `RollbackSupport` (whether a CANCEL can undo in flight) and not the
//! proposal spine's per-verb disclosure (which misses merges and clashes).
//!
//! "Rollbackable" is an eligibility, never a promise of full restoration: an
//! undo skips what changed since (`partially_rolled_back`).

use std::sync::Arc;

use cmdr_fs::app_path::{AppPathBuf, PathArithmetic};
use cmdr_fs::deadline::Deadline;
use cmdr_fs::volume::{RoutedKind, ScanConflict, Volume, VolumeError};
use cmdr_operation_log::types::NotRollbackableReason;

use super::conflict_preflight::{CONFLICT_CHECK_BUDGET, SourceItemInput, VolumeScanError};
use super::routing::resolve_dest_path;
use super::types::ConflictResolution;

/// The write a verdict is asked about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlannedWrite {
    /// A copy into a folder. A copy OUT of an archive (an extract) is this
    /// too: the engine runs it as a copy with an archive source, and journals it
    /// as one.
    Copy,
    /// A move into a folder.
    Move,
    /// A move to the trash.
    Trash,
    /// A rename in place. `forced` replaces whatever already has the new name.
    Rename {
        /// Whether the rename may replace an entry at the new name.
        forced: bool,
    },
    /// A fresh archive built from the sources; the destination names the
    /// archive file itself.
    Compress,
    /// A new folder; the destination names the folder it goes in.
    CreateFolder,
    /// A new file; the destination names the folder it goes in.
    CreateFile,
    /// A change of an item's color tags.
    Tag,
}

/// One planned write, as [`crate::Operations::plan_reversibility`] reads it.
#[derive(Debug, Clone)]
pub struct ReversibilityQuery {
    /// What it does.
    pub kind: PlannedWrite,
    /// The volume every source is on.
    pub source_volume_id: String,
    /// The items it takes (for a create, none).
    pub sources: Vec<AppPathBuf>,
    /// Where it lands, as `(volume id, path)`: the folder for a copy, move, or
    /// create, the archive file for a compress. `None` for a trash, a rename,
    /// and a tag.
    pub destination: Option<(String, String)>,
    /// What a name already taken at the destination gets.
    pub policy: ConflictResolution,
    /// The start will carry `StartAnswers::skips_folder_merges`: a move leaves a folder that
    /// meets a same-named folder where it is. ❌ Never read off the policy: a person's Skip
    /// merges. `false` asks about a move as a person's dialog would start it.
    pub skips_folder_merges: bool,
}

/// What the engine can say about a write before it starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reversibility {
    /// Nothing it does is beyond undo, barring a race (something appearing at
    /// the destination after this check), a journal write failure, or a crash.
    FullyRollbackable,
    /// It will do something undo can't reverse, and this is the reason the
    /// journal will record.
    Not(NotRollbackableReason),
    /// The engine can't say up front. A caller that needs a yes treats this as
    /// a no.
    Unknown(ReversibilityUnknown),
}

/// Why [`Reversibility::Unknown`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReversibilityUnknown {
    /// A trash on Linux: the XDG trash says where an item landed only after it's
    /// trashed, so whether undo can find it is known only then
    /// (`NotRollbackableReason::TrashLocationUnknown`).
    TrashLocationUnreported,
    /// The source's volume has no trash (a share, a phone, a server), so a
    /// trash there won't run at all.
    NoTrashHere,
    /// A place didn't resolve: a volume that isn't connected or is gone, a path
    /// the routing refuses (a snapshot, sources on two volumes). The start
    /// would refuse it with the typed reason.
    PlacesUnresolved,
    /// The destination's collision check didn't finish inside its budget.
    CheckTimedOut,
    /// The destination couldn't be read, or an existing archive couldn't be
    /// told from a missing one.
    CheckFailed,
}

/// Whether this platform's trash reports where each item landed, so undo can
/// find it: the trash's own platform seam says. The browser build has no trash.
#[cfg(not(target_family = "wasm"))]
const TRASH_REPORTS_WHERE_IT_LANDS: bool = super::delete::trash::REPORTS_WHERE_IT_LANDS;
#[cfg(target_family = "wasm")]
const TRASH_REPORTS_WHERE_IT_LANDS: bool = false;

impl crate::Operations {
    /// Whether `query`'s write would be fully rollbackable, asked before it
    /// starts: routing, the top-level collision check (budgeted at
    /// [`CONFLICT_CHECK_BUDGET`], read only where the answer depends on it), a
    /// volume's trash, and whether a compress's archive already exists.
    pub async fn plan_reversibility(&self, query: ReversibilityQuery) -> Reversibility {
        self.plan_reversibility_within(Deadline::new(CONFLICT_CHECK_BUDGET), query)
            .await
    }

    /// [`Self::plan_reversibility`] on a caller's budget, so a test can wait one
    /// out.
    pub(crate) async fn plan_reversibility_within(
        &self,
        deadline: Deadline,
        mut query: ReversibilityQuery,
    ) -> Reversibility {
        // As the write itself takes them (`serving_root.rs`).
        query.sources = self.serving_root(&query.source_volume_id).await.places(query.sources);
        if let Some((volume_id, path)) = query.destination.take() {
            let path = self.serving_root(&volume_id).await.place_text(path);
            query.destination = Some((volume_id, path));
        }
        match query.kind {
            // A tag's undo restores the exact prior value, rechecked first.
            PlannedWrite::Tag => Reversibility::FullyRollbackable,
            PlannedWrite::CreateFolder | PlannedWrite::CreateFile => self.create_verdict(&query).await,
            PlannedWrite::Rename { forced } => self.rename_verdict(&query, forced).await,
            PlannedWrite::Trash => self.trash_verdict(&query, TRASH_REPORTS_WHERE_IT_LANDS).await,
            PlannedWrite::Compress => self.compress_verdict(&query).await,
            PlannedWrite::Copy | PlannedWrite::Move => self.transfer_verdict(deadline, &query).await,
        }
    }

    /// A new entry: a taken name refuses typed, ❌ never overwrites, so only a
    /// parent inside an archive (an in-zip edit) makes it irreversible.
    async fn create_verdict(&self, query: &ReversibilityQuery) -> Reversibility {
        let Some((volume_id, parent)) = &query.destination else {
            return Reversibility::Unknown(ReversibilityUnknown::PlacesUnresolved);
        };
        match self.resolve_destination(volume_id, parent.clone()).await {
            Ok(resolved) if resolved.routed == Some(RoutedKind::Archive) => {
                Reversibility::Not(NotRollbackableReason::ZipEditUnsupported)
            }
            Ok(_) => Reversibility::FullyRollbackable,
            Err(_) => Reversibility::Unknown(ReversibilityUnknown::PlacesUnresolved),
        }
    }

    /// A rename: a plain one refuses a taken name, so undo renames it back. A
    /// FORCED one replaces what had the name, which undo can't bring back, so
    /// it's never called rollbackable, whatever its journal row says today (#2100).
    async fn rename_verdict(&self, query: &ReversibilityQuery, forced: bool) -> Reversibility {
        if forced {
            return Reversibility::Not(NotRollbackableReason::Overwrote);
        }
        match self.one_source_volume(&query.source_volume_id, &query.sources).await {
            Ok((_, Some(RoutedKind::Archive))) => Reversibility::Not(NotRollbackableReason::ZipEditUnsupported),
            // Any other route (a snapshot) serves its paths read-only: the start refuses.
            Ok((_, Some(_))) | Err(_) => Reversibility::Unknown(ReversibilityUnknown::PlacesUnresolved),
            Ok((_, None)) => Reversibility::FullyRollbackable,
        }
    }

    /// A trash: rollbackable where the volume has one and the platform says
    /// where each item landed. `reports_where_it_lands` is the platform's fact,
    /// passed in so a test can play Linux.
    pub(crate) async fn trash_verdict(
        &self,
        query: &ReversibilityQuery,
        reports_where_it_lands: bool,
    ) -> Reversibility {
        match self.one_source_volume(&query.source_volume_id, &query.sources).await {
            Ok((_, Some(RoutedKind::Archive))) => Reversibility::Not(NotRollbackableReason::ZipEditUnsupported),
            Ok((_, Some(_))) | Err(_) => Reversibility::Unknown(ReversibilityUnknown::PlacesUnresolved),
            Ok((volume, None)) if !volume.has_trash() => Reversibility::Unknown(ReversibilityUnknown::NoTrashHere),
            Ok((_, None)) if !reports_where_it_lands => {
                Reversibility::Unknown(ReversibilityUnknown::TrashLocationUnreported)
            }
            Ok((_, None)) => Reversibility::FullyRollbackable,
        }
    }

    /// A fresh archive: rollbackable iff nothing has its name yet. Over an
    /// existing one the old bytes are gone at publication (`ArchiveOverwrite`);
    /// inside another archive it's a zip edit. Existence is a POSITIVE answer
    /// either way: a stat that fails for another reason can't say.
    async fn compress_verdict(&self, query: &ReversibilityQuery) -> Reversibility {
        let Some((volume_id, archive)) = &query.destination else {
            return Reversibility::Unknown(ReversibilityUnknown::PlacesUnresolved);
        };
        let Some(drive) = self.host().volumes().get(volume_id) else {
            return Reversibility::Unknown(ReversibilityUnknown::PlacesUnresolved);
        };
        let Ok(archive) = resolve_dest_path(&drive, archive) else {
            return Reversibility::Unknown(ReversibilityUnknown::PlacesUnresolved);
        };
        let Some(parent) = archive.parent() else {
            return Reversibility::Unknown(ReversibilityUnknown::PlacesUnresolved);
        };
        let volume = match self.resolve_destination(volume_id, parent.wire().into_owned()).await {
            Ok(resolved) if resolved.routed == Some(RoutedKind::Archive) => {
                return Reversibility::Not(NotRollbackableReason::ZipEditUnsupported);
            }
            Ok(resolved) => resolved.volume,
            Err(_) => return Reversibility::Unknown(ReversibilityUnknown::PlacesUnresolved),
        };
        match volume.get_metadata(&archive).await {
            Ok(_) => Reversibility::Not(NotRollbackableReason::ArchiveOverwrite),
            Err(VolumeError::NotFound(_)) => Reversibility::FullyRollbackable,
            Err(_) => Reversibility::Unknown(ReversibilityUnknown::CheckFailed),
        }
    }

    /// A copy or a move: routing first (an archive on either end is a zip edit),
    /// then which engine would run it, then the top-level collisions where the
    /// answer depends on them.
    async fn transfer_verdict(&self, deadline: Deadline, query: &ReversibilityQuery) -> Reversibility {
        let Some((dest_volume_id, dest_path)) = &query.destination else {
            return Reversibility::Unknown(ReversibilityUnknown::PlacesUnresolved);
        };
        let Ok((source_volume, source_route)) = self.one_source_volume(&query.source_volume_id, &query.sources).await
        else {
            return Reversibility::Unknown(ReversibilityUnknown::PlacesUnresolved);
        };
        let Ok(destination) = self.resolve_destination(dest_volume_id, dest_path.clone()).await else {
            return Reversibility::Unknown(ReversibilityUnknown::PlacesUnresolved);
        };
        let is_move = query.kind == PlannedWrite::Move;
        if is_move && source_route.is_some_and(|kind| !kind.can_give_up_files()) {
            // A snapshot gives up no file: the start refuses the move.
            return Reversibility::Unknown(ReversibilityUnknown::PlacesUnresolved);
        }
        // Into an archive, or a move out of one (whose second half deletes the
        // entries from the zip): an archive rewrite, which undo can't reverse.
        if destination.routed == Some(RoutedKind::Archive) || (is_move && source_route == Some(RoutedKind::Archive)) {
            return Reversibility::Not(NotRollbackableReason::ZipEditUnsupported);
        }
        let shape = if !is_move {
            TransferShape::Copy
        } else {
            self.move_shape(&source_volume, &destination.volume, &query.sources, &destination.path)
                .await
        };
        if !shape.reads_collisions(query.policy) {
            return verdict_for(shape, query.policy, query.skips_folder_merges, &[]);
        }
        match self
            .top_level_collisions(deadline, query, dest_volume_id, dest_path)
            .await
        {
            Ok(collisions) => verdict_for(shape, query.policy, query.skips_folder_merges, &collisions),
            Err(unknown) => Reversibility::Unknown(unknown),
        }
    }

    /// Which engine a move would run on, as `move_between_volumes` picks it:
    /// one volume renames; two local disks run the native engine, which renames
    /// on one filesystem and stages across two; anything else copies each file
    /// and deletes its original.
    pub(crate) async fn move_shape(
        &self,
        source: &Arc<dyn Volume>,
        destination: &Arc<dyn Volume>,
        sources: &[AppPathBuf],
        dest_path: &cmdr_fs::app_path::AppPath,
    ) -> TransferShape {
        if Arc::ptr_eq(source, destination) {
            return TransferShape::MoveRenaming;
        }
        // The browser has no native disks to probe, so only the native arm reads the places.
        #[cfg(target_family = "wasm")]
        let _ = (sources, dest_path);
        #[cfg(not(target_family = "wasm"))]
        if let Some((src_root, _)) = crate::transfer::volume::native_roots(source.as_ref(), destination.as_ref()) {
            let (Ok(natives), Ok(dest)) = (
                crate::wire_paths::start_natives(sources),
                crate::wire_paths::start_native_on(destination.as_ref(), dest_path),
            ) else {
                // A path with no native spelling can't be asked: the stricter rule.
                return TransferShape::MoveStaged;
            };
            let natives: Vec<std::path::PathBuf> = natives
                .iter()
                .map(|path| crate::transfer::volume::on_local_root(&src_root, path))
                .collect();
            let folders = crate::rename_probe::holding_folders(&natives);
            let renames = self
                .host()
                .runtime()
                .spawn_blocking(move || crate::rename_probe::folders_share_destination_filesystem(&folders, &dest))
                .await
                .unwrap_or(false);
            return if renames {
                TransferShape::MoveRenaming
            } else {
                TransferShape::MoveStaged
            };
        }
        TransferShape::MoveCrossVolume
    }

    /// The top-level collisions at the destination, through the transfer
    /// dialog's own budgeted check: the destination by name, then the colliding
    /// sources' kinds. A destination folder that isn't there yet holds nothing.
    async fn top_level_collisions(
        &self,
        deadline: Deadline,
        query: &ReversibilityQuery,
        dest_volume_id: &str,
        dest_path: &str,
    ) -> Result<Vec<ScanConflict>, ReversibilityUnknown> {
        let items = query
            .sources
            .iter()
            .filter_map(|source| source.file_name())
            .map(|name| SourceItemInput {
                name: name.wire().into_owned(),
                size: 0,
                modified: None,
                // Overlaid by the source's real kind for every collision; if
                // that stat doesn't come back, a folder is the stricter guess (it
                // can only add a merge, ❌ never hide one).
                is_directory: true,
            })
            .collect();
        let check_id = format!("reversibility-{}", cmdr_operation_log::new_operation_id().as_str());
        match self
            .scan_volume_for_conflicts_within(
                deadline,
                check_id,
                dest_volume_id.to_string(),
                items,
                dest_path.to_string(),
                Some(query.source_volume_id.clone()),
                Some(query.sources.clone()),
            )
            .await
        {
            Ok(collisions) => Ok(collisions),
            Err(VolumeScanError::Volume {
                error: VolumeError::NotFound(_),
            }) => Ok(Vec::new()),
            Err(VolumeScanError::TimedOut) => Err(ReversibilityUnknown::CheckTimedOut),
            Err(
                VolumeScanError::DestinationVolumeNotFound { .. }
                | VolumeScanError::DestinationVolumeNotConnected { .. },
            ) => Err(ReversibilityUnknown::PlacesUnresolved),
            Err(VolumeScanError::Volume { .. } | VolumeScanError::Cancelled | VolumeScanError::Unexpected { .. }) => {
                Err(ReversibilityUnknown::CheckFailed)
            }
        }
    }
}

/// Which engine a copy or move would run on, as far as undo cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TransferShape {
    /// A copy, any volume pair: a skipped clash journals no row, a kept-both
    /// one journals where it landed, and a merged folder's files are rows of
    /// their own.
    Copy,
    /// A move that renames: one volume, or one local filesystem. A top-level
    /// folder meeting a same-named folder MERGES for a person (`DirectoryMerge`),
    /// and is skipped for an agent.
    MoveRenaming,
    /// A local move across filesystems: staged, then landed. Its rows were
    /// journaled against the destination name before a clash was met, so a clash
    /// voids it (`StagedConflictResolved`) unless the rows are taken back: a Skip
    /// of an op that requires a rollbackable result does that.
    MoveStaged,
    /// A move between two volumes that aren't both local disks: each file
    /// copied, then its original deleted, journaled per file like a copy.
    MoveCrossVolume,
}

impl TransferShape {
    /// Whether the verdict depends on the collisions, so they're worth reading.
    fn reads_collisions(self, policy: ConflictResolution) -> bool {
        match self {
            Self::Copy | Self::MoveCrossVolume => may_replace(policy),
            Self::MoveRenaming | Self::MoveStaged => true,
        }
    }
}

/// Whether `policy` can replace a file at the destination: the Overwrite
/// family, and `Stop`, whose person may answer Overwrite.
fn may_replace(policy: ConflictResolution) -> bool {
    !matches!(policy, ConflictResolution::Skip | ConflictResolution::Rename)
}

/// The verdict for a transfer of `shape` under `policy`, given its top-level
/// `collisions` (empty where [`TransferShape::reads_collisions`] said they don't
/// matter). The note's per-kind table, as a function.
pub(crate) fn verdict_for(
    shape: TransferShape,
    policy: ConflictResolution,
    skips_folder_merges: bool,
    collisions: &[ScanConflict],
) -> Reversibility {
    if collisions.is_empty() {
        return Reversibility::FullyRollbackable;
    }
    let merges = collisions
        .iter()
        .any(|collision| collision.source_is_directory && collision.dest_is_directory);
    let not = Reversibility::Not;
    match shape {
        TransferShape::Copy | TransferShape::MoveCrossVolume if may_replace(policy) => {
            not(NotRollbackableReason::Overwrote)
        }
        TransferShape::Copy | TransferShape::MoveCrossVolume => Reversibility::FullyRollbackable,
        // A move whose start skips folder merges (`StartAnswers::skips_folder_merges`) leaves a
        // folder that meets a same-named folder where it is, so nothing merges. Any other move
        // does, whatever its policy: a person's Skip merges too.
        TransferShape::MoveRenaming if !may_replace(policy) && (skips_folder_merges || !merges) => {
            Reversibility::FullyRollbackable
        }
        // Staged, it also has to take back the rows phase 2 wrote for what it leaves out
        // (`OpJournal::retract_sources`), which an op that requires a rollbackable result does for
        // a Skip. A kept-both clash would land beside the existing name, which phase 2's rows
        // don't follow, so that one still voids the undo.
        TransferShape::MoveStaged if skips_folder_merges && policy == ConflictResolution::Skip => {
            Reversibility::FullyRollbackable
        }
        TransferShape::MoveStaged if !may_replace(policy) && (skips_folder_merges || !merges) => {
            not(NotRollbackableReason::StagedConflictResolved)
        }
        _ if merges => not(NotRollbackableReason::DirectoryMerge),
        _ => not(NotRollbackableReason::Overwrote),
    }
}

#[cfg(test)]
#[path = "reversibility_tests.rs"]
mod tests;
