//! What an op brings to the manager: the [`OperationDescriptor`] it's scheduled and shown by,
//! and the [`DeferredStart`] that runs once it's admitted.

use std::future::Future;
use std::pin::Pin;

use super::super::types::{OperationSummaryText, RollbackSupport, WriteOperationType};
use super::Footprint;
use cmdr_fs::volume::{LaneKey, VolumeId};
use cmdr_operation_log::types::{OpKind, OperationId};

/// What the manager needs to know about an op to register, schedule, and
/// surface it. The deferred start is held separately so the descriptor stays
/// cheaply cloneable for the `operations-changed` snapshot.
pub(crate) struct OperationDescriptor {
    pub operation_id: OperationId,
    pub operation_type: WriteOperationType,
    /// Lanes this op occupies while running (deduped; usually 1 or 2). Source
    /// and destination volume lanes.
    pub lanes: Vec<LaneKey>,
    /// Volume IDs to mark busy while the op runs (eject guard). Empty for pure
    /// same-`root` local ops. What `StatusCache::register` marks busy.
    pub volume_ids: Vec<VolumeId>,
    /// Short source→dest summary for the queue window. Best-effort.
    pub summary: OperationSummaryText,
    /// The places it reads, changes, and writes, for "Start now"'s question about
    /// order (`footprint.rs`).
    pub footprint: Footprint,
    /// Whether cancelling this op can also UNDO what it wrote, and if not, why.
    /// DETAILS § "Rollback availability".
    ///
    /// A promise about the OPERATION, not about its current phase: it stays
    /// `Supported` through the scan-wait, when there is nothing to undo yet.
    /// Whether to OFFER Rollback is a view decision keyed on the progress phase.
    pub rollback_support: RollbackSupport,
    /// The scan preview this op intends to consume, from the confirming
    /// dialog. Claimed at registration so the op can wait on the walk instead
    /// of racing a second one down the same tree. `None` for an op with no
    /// preview (MCP, drag-and-drop, an instant op).
    pub preview_id: Option<String>,
    /// Set only when this op IS the reversal of a finished one, to the kind of
    /// the operation it reverses. `None` on every ordinary op, and on the
    /// in-flight `RollingBack` phase of a cancelled copy (that one reverses
    /// ITSELF, and the transfer dialog it already sits in says so).
    ///
    /// The ORIGINAL kind, not the inverse: the frontend feeds it to the same
    /// `rollbackConfirmVariant` map that worded the confirmation, so the
    /// running bar cannot contradict what the question promised.
    /// `apps/desktop/src/lib/file-operations/reversal-wording.ts`.
    pub reverses: Option<OpKind>,
}

/// A deferred start: data describing how to begin the real work. Spawned only
/// on admission, which hands it the engine: a queued start holds none, so a
/// dropped engine with a queued op ends. The future it returns owns the whole op
/// (settle guard, the actual transfer/delete, terminal-event emit) and ends by
/// calling `OperationManager::on_settled(id)`.
pub(crate) type DeferredStart =
    Box<dyn FnOnce(super::super::Operations) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send>;
