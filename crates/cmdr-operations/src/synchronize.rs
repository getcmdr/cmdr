//! Synchronizing two folders: one managed operation that carries out a reviewed
//! plan of copies and deletes between a left and a right root, on any two
//! volumes.
//!
//! The plan is decided elsewhere (the app maps `cmdr-sync`'s plan onto
//! [`SyncStep`]s); this is the write engine's half, and it reimplements no
//! writing. Each item goes through the driver its kind already has: a copy
//! through the cross-volume copy engine (per-file streaming, conflict handling,
//! the temp+rename safe overwrite), a delete through the volume delete walker, a
//! trash through the OS trash, a set-aside through the same-volume move. What
//! this module adds is the order, the per-item re-check, and one queue row,
//! progress stream, pause, and cancel over all of it.
//!
//! - `start.rs`: the start's refusals (writes into a routed root, an unwritable side,
//!   a step outside its root, the home folder), the volume that serves each side, and
//!   the managed spawn.
//! - `plan.rs`: the steps resolved under their roots and put in run order.
//! - `run.rs`: the admitted run: file deletes, then empty folders deepest
//!   first, then copies batched per destination folder, then the type
//!   replacements (`run_replacement.rs`), each item re-checked right before it
//!   acts. A run never deletes recursively.
//! - `parts.rs`: each kind of work as an operation of its own in the journal,
//!   which is what keeps undo's eligibility rules unchanged.
//! - `part_sink.rs`: the sink a part's driver speaks into.
//! - `tally.rs`: what the finished run counted, its skips per reason included.
//!
//! DETAILS § "Synchronize" holds the decisions and their why.

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::volume::VolumeId;
use cmdr_operation_log::types::OperationId;

use super::source_binding::SourceFingerprint;
use super::target_binding::TargetExpectation;
use super::types::SpaceShortfall;

mod part_sink;
mod parts;
mod plan;
mod retry;
mod run;
mod start;
mod tally;

/// One of the two folders a run synchronizes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SyncSide {
    /// The left folder.
    Left,
    /// The right folder.
    Right,
}

impl SyncSide {
    /// The other side.
    #[must_use]
    pub fn other(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }
}

/// How a delete step takes its item away.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncDeleteHow {
    /// To the OS trash. Only a volume with one (`Volume::has_trash`) takes it.
    Trash,
    /// Gone for good.
    Permanent,
    /// Moved, on the same volume, to `<root>/<folder_rel_path>/<rel_path>`: the
    /// "keep in a dated folder on the target" choice for a side with no trash.
    MoveAside {
        /// The folder inside the root that keeps what the run set aside, as
        /// names joined by `/` (`.cmdr-sync/deleted/2026-12-05 143000`).
        folder_rel_path: String,
    },
}

/// One reviewed item of a run: what to do, and what it was checked against.
///
/// `rel_path` is names joined by `/` under BOTH roots (a copy's
/// `landing_rel_path` may spell them the target's way), ❌ never `..`, empty, or
/// absolute: the run refuses such a plan whole, so no step reaches outside its
/// root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncStep {
    /// Copy the item at `rel_path` from `from` to the other side.
    Copy {
        /// The side the item is copied from.
        from: SyncSide,
        /// Where it is under both roots.
        rel_path: String,
        /// Where it lands under the other root, when that's `rel_path` spelled
        /// differently: rows pair by folded name (case, Unicode form), so a name
        /// the target already has lands under the target's spelling and the copy
        /// goes into the folder that's there. Must fold to `rel_path` name by name,
        /// or the run refuses the plan whole. `None` lands at `rel_path`.
        landing_rel_path: Option<String>,
        /// Whether the copy replaces a file at the destination. `false` copies
        /// only into an empty place; a clash is skipped.
        overwrite: bool,
        /// What the source was at review time (`SourceFingerprint::read_local`
        /// when its volume has a `local_path()`, `read_remote` when not, on the
        /// full path under its root). Re-checked right before the copy.
        source: SourceFingerprint,
        /// What its landing held at review time. A type replacement plans a
        /// delete of the old entry first and expects [`TargetExpectation::Absent`]
        /// here: what the delete leaves.
        target: TargetExpectation,
        /// Its bytes, when known, for the progress bar's total.
        size_hint: Option<u64>,
        /// The type replacement this copy lands in: the `rel_path` of the entry
        /// of another kind it takes the place of, on the side it lands on. It
        /// runs only once that place is empty (the unit's removal went through),
        /// and is otherwise skipped as held back.
        replacement: Option<String>,
    },
    /// Take away the item at `rel_path` on `side`. A file (or link) goes by
    /// `how`. A folder (`target` is [`TargetExpectation::Directory`]) is NEVER
    /// removed recursively: it goes only once it's empty, after every file
    /// delete and deepest first, and a folder still holding anything (a file that
    /// appeared since the review, an entry the plan never named, a skipped
    /// child) stays and is reported kept (`SkipReason::DirNotEmpty`).
    Delete {
        /// The side the item is on.
        side: SyncSide,
        /// Where it is under that side's root.
        rel_path: String,
        /// Trash, permanent, or set aside.
        how: SyncDeleteHow,
        /// What the item was at review time. A changed item stays.
        target: TargetExpectation,
        /// Its bytes, when known, for the progress bar's total.
        size_hint: Option<u64>,
        /// The type replacement this delete makes room for (as on
        /// [`SyncStep::Copy`]). The unit's removals and copies go together: when
        /// no copy into it still has the source the plan saw, nothing of the
        /// old entry is removed, and a permanent removal runs only once the
        /// replacement is complete.
        replacement: Option<String>,
    },
}

impl SyncStep {
    /// Where the step's item is under the roots.
    pub fn rel_path(&self) -> &str {
        match self {
            Self::Copy { rel_path, .. } | Self::Delete { rel_path, .. } => rel_path,
        }
    }

    fn size_hint(&self) -> u64 {
        match self {
            Self::Copy { size_hint, .. } | Self::Delete { size_hint, .. } => size_hint.unwrap_or(0),
        }
    }
}

/// A reviewed synchronize plan, as the engine runs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncRun {
    /// The left folder's volume.
    pub left_volume_id: VolumeId,
    /// The left folder.
    pub left_root: AppPathBuf,
    /// The right folder's volume.
    pub right_volume_id: VolumeId,
    /// The right folder.
    pub right_root: AppPathBuf,
    /// The items, in any order: the run puts deletes first.
    pub steps: Vec<SyncStep>,
    /// How often progress is reported, in milliseconds.
    pub progress_interval_ms: u64,
    /// What a copy does when its destination looks too small.
    pub space_shortfall: SpaceShortfall,
    /// The person was told that folders on a side may be links to other folders, and chose to go
    /// on (`WriteOperationConfig::accept_hidden_links`).
    pub accept_hidden_links: bool,
}

/// A started run: its operation, and the operations its parts journal as.
///
/// `part_operation_ids` is in the order the parts can first act, which is the
/// order an undo of the whole run takes them in (`Operations::undo_operations`
/// reverses newest first). A part that never acted (every item skipped) has no
/// journal row, and an undo reports it as unknown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncStarted {
    /// The run's own id: its queue row, progress, pause, and cancel.
    pub operation_id: OperationId,
    /// The ids its parts journal under, in apply order.
    pub part_operation_ids: Vec<OperationId>,
}

/// Which root `side` names.
fn root_of(run: &SyncRun, side: SyncSide) -> &AppPathBuf {
    match side {
        SyncSide::Left => &run.left_root,
        SyncSide::Right => &run.right_root,
    }
}

/// Which volume id `side` names.
fn volume_id_of(run: &SyncRun, side: SyncSide) -> &VolumeId {
    match side {
        SyncSide::Left => &run.left_volume_id,
        SyncSide::Right => &run.right_volume_id,
    }
}

#[cfg(all(test, unix))] // Real symlinks through the local disk.
mod archive_mirror_tests;
#[cfg(all(test, unix))] // Real symlinks through the local disk.
mod archive_source_tests;
#[cfg(all(test, unix))] // Real symlinks through the local disk.
mod broken_link_tests;
#[cfg(test)]
mod control_tests;
#[cfg(test)]
mod dead_link_tests;
#[cfg(all(test, unix))] // Real symlinks through the local disk.
mod link_swap_tests;
#[cfg(test)]
mod look_alike_tests;
#[cfg(all(test, unix))] // Real symlinks through the local disk.
mod one_drive_link_tests;
#[cfg(test)]
mod real_fat_tests;
#[cfg(all(test, target_os = "macos"))] // Real disk images.
mod real_image;
#[cfg(test)]
mod refused_by_rules_tests;
#[cfg(test)]
mod refused_folder_tests;
#[cfg(test)]
mod replacement_guard_tests;
#[cfg(test)]
mod replacement_moment_tests;
#[cfg(test)]
mod replacement_progress_tests;
#[cfg(test)]
mod replacement_review_tests;
#[cfg(test)]
mod replacement_space_tests;
#[cfg(test)]
mod replacement_sweep_tests;
#[cfg(test)]
mod replacement_test_support;
#[cfg(test)]
mod replacement_tests;
#[cfg(test)]
mod staged_volume_test_support;
#[cfg(test)]
mod test_support;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod undo_tests;
#[cfg(test)]
mod worker_stack_tests;
