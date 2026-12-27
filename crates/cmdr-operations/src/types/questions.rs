//! What an operation leaves to a person, and what became of the answer: the clash policy, a
//! destination that looks too small, Locked items, and sources that left. Re-exported from
//! `types.rs`; same floor rule, ❌ nothing here may `use` a `cmdr-operations` sibling.

use serde::{Deserialize, Serialize};

/// How to handle conflicts when destination files already exist.
// DEFAULT-OK: the zero value is `Stop`, the most conservative policy there is — it asks
// the user instead of deciding for them.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ConflictResolution {
    /// Stop operation on first conflict (default behavior)
    #[default]
    Stop,
    /// Skip conflicting files, continue with others
    Skip,
    /// Overwrite all conflicts
    Overwrite,
    /// Rename conflicting files (append " (1)", " (2)", etc.)
    Rename,
    /// Overwrite only when the destination is strictly smaller than the source.
    /// All other conflicts (equal or larger destination, or unknown sizes) are skipped.
    OverwriteSmaller,
    /// Overwrite only when the destination is strictly older than the source.
    /// All other conflicts (equal or newer destination, or unknown timestamps) are skipped.
    OverwriteOlder,
}

/// What a copy does when the destination looks too small for it.
///
/// The pre-flight's figure is an upper bound: files already at the destination
/// can make a copy need less than it says (`free_space.rs`). So a shortfall is
/// the person's call, ❌ never a verdict. `Refuse` stops with `InsufficientSpace`
/// before anything is written, and the error dialog's "Copy anyway" starts the
/// same copy again with `Proceed`. A destination that really fills up mid-copy
/// still stops it, as `DestinationFull`.
// DEFAULT-OK: the zero value is `Refuse`, which asks the person rather than
// starting a copy the destination may not hold.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum SpaceShortfall {
    /// Stop before writing anything, with `InsufficientSpace`.
    #[default]
    Refuse,
    /// Skip the check: the person chose to copy anyway.
    Proceed,
}

/// Which clash an answer is for.
///
/// An operation raises many Stop-mode clashes over its life, one at a time, and
/// the answer to each one travels out through a broadcast event, past a person,
/// and back through IPC. That round trip can outlast the clash: by the time the
/// answer arrives the operation may already be parked on the NEXT one. Without
/// an identity the two are indistinguishable and the late answer silently
/// decides a question nobody was shown.
///
/// So every clash carries one. `ConflictSlot` mints it as it arms, the
/// `write-conflict` event carries it to every surface, and
/// `resolve_write_conflict` requires it back. Ids count from 1 per operation;
/// an answer is only ever matched against the slot of the operation it names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(transparent)]
pub struct ConflictId(pub u64);

/// What the backend did with one answer to a Stop-mode conflict. Produced by
/// `conflict_slot::ConflictSlot::answer`.
///
/// `write-conflict` broadcasts to every webview, so several surfaces can render
/// the same prompt and each of them can be answered. Exactly one answer reaches
/// the parked operation (the slot hands out its sender once, under its lock);
/// this is how the surfaces that lost learn they lost, and can take their own
/// prompt down instead of believing they did something.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ConflictResolutionOutcome {
    /// This answer reached the parked operation, which carried on with it.
    Resolved,
    /// Somebody answered this conflict first. The operation carried on with
    /// THEIR answer; this one changed nothing.
    AlreadyResolved,
    /// This answer names a clash the operation has left behind. It was raised,
    /// it was settled (by an answer, an apply-to-all latch, or a cancel), and
    /// the operation has moved on — possibly onto a different clash, which this
    /// answer must NOT decide. Nothing changed.
    StaleAnswer,
    /// The operation is live but isn't waiting on a conflict: it hasn't raised
    /// one, or a cancel took the pending one away.
    NoPendingConflict,
    /// Nothing is registered under this operation id. It settled, it was
    /// cancelled, or it never existed.
    UnknownOperation,
}

/// What the backend did with an answer to "these items are Locked, move them
/// anyway?". Produced by `locked_sources::answer_locked_sources`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum LockedSourcesAnswerOutcome {
    /// The move was waiting on this question and carries on with the answer.
    Answered,
    /// The operation is live but isn't asking: somebody answered first, or a
    /// cancel took the question away.
    NotAsking,
    /// Nothing is registered under this operation id.
    UnknownOperation,
}

/// What the backend did with "carry on without the sources that left".
/// Produced by `queued_sources::continue_without_gone_sources`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum SourcesGoneAnswerOutcome {
    /// The operation was waiting on this question and carries on with the
    /// sources that are still there.
    Continued,
    /// The operation is live but isn't asking: somebody answered first, or a
    /// cancel took the question away.
    NotAsking,
    /// Nothing is registered under this operation id.
    UnknownOperation,
}
