//! What the sync commands answer and the events they send, in the frontend's
//! camelCase words. The comparison's own vocabulary (verdicts, actions, rows,
//! counts, guard outcomes) is `cmdr_sync`'s.

use cmdr_sync::guards::GuardOutcome;
use cmdr_sync::model::SyncSide;
use cmdr_sync::plan::SyncSummary;
use cmdr_sync::view::{SyncCounts, SyncRow, SyncRowRange};
use serde::{Deserialize, Serialize};

/// A session `sync_open` started: its walk runs on, and `sync_wait_ready` hears how
/// it ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SyncOpened {
    /// The session's id, for every other sync command.
    pub session_id: String,
}

/// A comparison ready to show: the grid's size and counts, and the plan's review.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SyncReady {
    /// The comparison's generation: every row-taking command names it, and one
    /// from before a re-compare is refused as stale.
    pub generation: u32,
    /// How many rows the grid shows under the current filters and open folders.
    pub total_rows: u32,
    /// How many items each show button covers.
    pub counts: SyncCounts,
    /// What a run would do, and what the guards say about it.
    pub review: SyncReview,
}

/// How a run takes an item away on one side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum SyncDeleteVia {
    /// To the OS trash: the side has one.
    Trash,
    /// Gone for good: no trash, and the setting says so (`sync.noTrashTarget`).
    Permanent,
    /// Moved into `.cmdr-sync/deleted/<date time>/` under that side's folder: no
    /// trash, and the setting keeps them.
    KeepInDatedFolder,
}

/// How each side's deletes go.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SyncDeleteRoutes {
    /// The left side's.
    pub left: SyncDeleteVia,
    /// The right side's.
    pub right: SyncDeleteVia,
}

impl SyncDeleteRoutes {
    /// `side`'s route.
    pub(crate) fn of(&self, side: SyncSide) -> SyncDeleteVia {
        match side {
            SyncSide::Left => self.left,
            SyncSide::Right => self.right,
        }
    }
}

/// The confirmation's numbers: what a run would do in groups, what the guards
/// refuse and warn about, and how each side's deletes go.
///
/// A delete set aside into the dated folder counts in the summary's `trash_*`
/// group (it can be taken back), and the guards give it no permanent-delete
/// warning; `deletes` tells the two apart.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SyncReview {
    /// The plan in the confirmation's groups.
    pub summary: SyncSummary,
    /// Refusals stop the run; warnings show as groups.
    pub guards: GuardOutcome,
    /// How each side's deletes go.
    pub deletes: SyncDeleteRoutes,
    /// Which plan this review is of. A person's word for removals past the limit names
    /// it (`sync_start`'s `accepted_removals_plan`), and any change since makes it another plan.
    pub plan_revision: u64,
}

impl SyncReview {
    /// Whether both reviews tell the person the same. ❌ Leaves out `plan_revision`: a
    /// change that reads the same as before isn't news, only a new plan to accept.
    pub(crate) fn tells_the_same_as(&self, other: &Self) -> bool {
        let Self {
            summary,
            guards,
            deletes,
            plan_revision: _,
        } = self;
        *summary == other.summary && *guards == other.guards && *deletes == other.deletes
    }
}

/// One window of the grid.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SyncRowsPage {
    /// The comparison these rows' ids belong to.
    pub generation: u32,
    /// How many rows the grid shows in all.
    pub total_rows: u32,
    /// The window's rows, in order.
    pub rows: Vec<SyncRow>,
}

/// The grid after a filter or folder change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SyncViewChanged {
    /// How many rows the grid shows now.
    pub total_rows: u32,
    /// How many items each show button covers.
    pub counts: SyncCounts,
}

/// What an action change touched: the visible rows to draw again (the row, its
/// subtree, and any folder above it a copy pulled along).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SyncActionChanged {
    /// The rows to draw again.
    pub changed: SyncRowRange,
    /// How many rows the grid shows (unchanged by an action; for the window's bounds).
    pub total_rows: u32,
}

/// A run the write engine took.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SyncStartedAnswer {
    /// The run's operation: its queue row, progress, pause, and cancel.
    pub operation_id: String,
    /// The operations its parts journal as, in apply order, for an undo of the
    /// whole run.
    pub part_operation_ids: Vec<String>,
    /// Copies left out because their source changed (or went) since the
    /// comparison: the run copies only what the person reviewed.
    pub changed_since_comparison: u32,
    /// Copies that can't land, left out with the removal that would make room: a
    /// file onto a folder that can't be emptied whole (a row the person kept, or
    /// entries the comparison doesn't show), or a copy under an entry of another
    /// kind that stays.
    pub held_back: u32,
}

/// A side's walk moved on: its running totals. At most every 100 ms per side, and
/// once when the side ends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
pub struct SyncWalkProgress {
    /// The session walking.
    pub session_id: String,
    /// Which side.
    pub side: SyncSide,
    /// Folders found.
    pub folders: u64,
    /// Files and symlinks found.
    pub files: u64,
    /// Their listed sizes, summed.
    pub bytes: u64,
    /// Folders that couldn't be read.
    pub unreadable: u64,
}

/// The content pass moved on. At most every 250 ms, and once when it ends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
pub struct SyncContentProgress {
    /// The session comparing.
    pub session_id: String,
    /// Pairs settled so far.
    pub settled: u64,
    /// Pairs the pass compares in all.
    pub total: u64,
    /// Bytes compared so far, per side.
    pub bytes: u64,
    /// The pass ended (done or cancelled).
    pub done: bool,
}

/// What a session reports while it works, before the app turns it into a Tauri
/// event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncEvent {
    /// A walk's totals.
    Walk(SyncWalkProgress),
    /// The content pass's progress.
    Content(SyncContentProgress),
}
