//! The plan every write starts from, and how its verdict reads on the wire.
//!
//! The verdict is the engine's (`Operations::plan_reversibility`): kind, volumes, and the
//! destination decide it, and the engine knows each. This crate never keeps a table of its own,
//! so a rule the engine learns (a new reason, a new kind) reaches every write at once.

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::volume::VolumeId;
use cmdr_operation_log::types::NotRollbackableReason;
use cmdr_operations::{
    ConflictResolution, Operations, PlannedWrite, Reversibility, ReversibilityQuery, ReversibilityUnknown,
};
use serde::Serialize;

use crate::ctx::WriteIntent;
use crate::place::Location;

/// A write's plan: the places it acts on, and what the engine says about undoing it.
pub(super) async fn plan(
    engine: &Operations,
    kind: PlannedWrite,
    volume_id: VolumeId,
    sources: Vec<Location>,
    source_paths: Vec<AppPathBuf>,
    destination: Option<Location>,
    policy: ConflictResolution,
) -> WriteIntent {
    // Nothing an agent starts parks on a person, so the policy is never `Stop`; a create or a tag
    // has no clash to answer and passes `Skip`.
    let reversibility = engine
        .plan_reversibility(ReversibilityQuery {
            kind,
            source_volume_id: volume_id.clone(),
            sources: source_paths,
            destination: destination
                .as_ref()
                .map(|place| (place.volume_id.clone(), place.path.clone())),
            policy,
            // An agent's start answers with `StartAnswers::skipping_clashes()`, which skips folder merges.
            skips_folder_merges: true,
        })
        .await;
    WriteIntent {
        kind,
        volume_id,
        sources,
        destination,
        policy,
        reversibility,
        destination_identity: None,
        destination_is_new: false,
        expected_sources: None,
        cautions: Vec::new(),
        carried: Vec::new(),
        leaves_behind: None,
        folders_merge: false,
        new_names: Vec::new(),
    }
}

/// A verdict as an agent reads it: `fullyRollbackable` means nothing the write does is beyond
/// undo (barring a race). It's eligibility, never a promise that undo restores everything.
#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(tag = "verdict", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub(crate) enum ReversibilityView {
    /// Undo can reverse all of it.
    FullyRollbackable,
    /// It does something undo can't reverse.
    NotRollbackable { reason: NotRollbackableReason },
    /// The engine can't say before it starts.
    Unknown { reason: &'static str },
}

impl From<Reversibility> for ReversibilityView {
    fn from(verdict: Reversibility) -> Self {
        match verdict {
            Reversibility::FullyRollbackable => Self::FullyRollbackable,
            Reversibility::Not(reason) => Self::NotRollbackable { reason },
            Reversibility::Unknown(why) => Self::Unknown {
                reason: match why {
                    ReversibilityUnknown::TrashLocationUnreported => "trashLocationUnreported",
                    ReversibilityUnknown::NoTrashHere => "noTrashHere",
                    ReversibilityUnknown::PlacesUnresolved => "placesUnresolved",
                    ReversibilityUnknown::CheckTimedOut => "checkTimedOut",
                    ReversibilityUnknown::CheckFailed => "checkFailed",
                },
            },
        }
    }
}
