//! What a transfer answers: started, a dry run's plan, or a miss, and how each reads on the wire.

use cmdr_operation_log::types::OperationId;
use cmdr_operations::{ConflictResolution, LeftBehind, Reversibility};
use serde_json::{Value, json};

use super::intent::ReversibilityView;
use super::place::PlacedMiss;
use super::place::leaf_of;
use super::transfer_kind::TransferKind;
use crate::ctx::WriteIntent;
use crate::json::wire;

/// What a top-level item's name meets at the destination.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Meets {
    /// Nothing is there.
    Nothing,
    /// Something is there, and the item can't merge into it.
    Taken,
    /// A folder meets a folder, and folders merge here: the copy goes into it.
    Folder,
}

/// What a start did.
pub(super) enum TransferAnswer {
    /// The engine accepted it (queued or running): follow `operation_id`.
    Started {
        kind: TransferKind,
        operation_id: OperationId,
        sources: usize,
        reversibility: Reversibility,
        /// What a move that copies leaves where it is (`WriteIntent::leaves_behind`).
        leaves_behind: Option<LeftBehind>,
    },
    /// `dryRun`: the plan, and nothing else happened.
    DryRun {
        kind: TransferKind,
        intent: Box<WriteIntent>,
        /// Each top-level item: what its name meets at the destination.
        meets: Vec<Meets>,
    },
    /// An end couldn't be placed.
    Miss(Box<PlacedMiss>),
}

/// A transfer's wire answer.
pub(super) fn shape(answer: TransferAnswer) -> Value {
    match answer {
        TransferAnswer::Miss(miss) => wire(&*miss),
        TransferAnswer::DryRun { kind, intent, meets } => saying_what_stays(
            intent.leaves_behind.as_ref(),
            json!({
                "dryRun": true,
                // Each item, and what its name meets at the destination: it lands, it's skipped
                // because the name is taken, or it lands beside the taken one under a free name.
                (match kind {
                    TransferKind::Copy => "wouldCopy",
                    TransferKind::Move => "wouldMove",
                }): intent.sources.iter().zip(&meets).map(|(place, meets)| json!({
                    "path": place.path,
                    "name": leaf_of(&place.path),
                    "result": match (meets, intent.policy) {
                        (Meets::Nothing, _) => "lands",
                        (Meets::Folder, _) => "mergesInto",
                        (Meets::Taken, ConflictResolution::Rename) => "landsBesideTaken",
                        (Meets::Taken, ConflictResolution::Skip | ConflictResolution::Stop | ConflictResolution::Overwrite | ConflictResolution::OverwriteSmaller | ConflictResolution::OverwriteOlder) => "skippedTaken",
                    },
                })).collect::<Vec<_>>(),
                "into": intent.destination,
                "onConflict": match intent.policy {
                    ConflictResolution::Rename => "keepBoth",
                    ConflictResolution::Skip | ConflictResolution::Stop | ConflictResolution::Overwrite | ConflictResolution::OverwriteSmaller | ConflictResolution::OverwriteOlder => "skip",
                },
                "foldersMerge": intent.folders_merge,
                // A person's yes would be asked for these; with nobody to ask (direct mode), the real
                // call refuses `needsPerson`.
                "cautions": intent.cautions,
                "reversibility": ReversibilityView::from(intent.reversibility),
            }),
        ),
        TransferAnswer::Started {
            kind,
            operation_id,
            sources,
            reversibility,
            leaves_behind,
        } => saying_what_stays(
            leaves_behind.as_ref(),
            json!({
                "started": kind.token(),
                "operationId": operation_id.as_str(),
                "sources": sources,
                "reversibility": ReversibilityView::from(reversibility),
            }),
        ),
    }
}

/// `answer` with `leavesBehind`: what a move that copies leaves in its old place, so an agent can
/// tell a person before it's over (with nobody to ask, it's the only one who hears). `total` counts
/// past the listed `items`, and `complete: false` says more may stay than that. Left out when
/// everything moves; what really stayed is `operation_status`' `outcome.leftOut`.
fn saying_what_stays(leaves_behind: Option<&LeftBehind>, mut answer: Value) -> Value {
    if let (Some(stays), Some(fields)) = (
        leaves_behind.filter(|stays| !stays.is_nothing()),
        answer.as_object_mut(),
    ) {
        fields.insert(
            "leavesBehind".into(),
            json!({
                "items": stays.left.items.iter().map(|item| json!({ "path": item.path, "reason": item.reason })).collect::<Vec<_>>(),
                "total": stays.left.total,
                "complete": stays.complete,
            }),
        );
    }
    wire(&answer)
}
