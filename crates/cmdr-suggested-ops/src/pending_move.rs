//! What one move of the pending set says. Apart from `changed.rs`, which reports one, and `host.rs`,
//! which carries it to the host, so neither needs the other for its shape.

use serde::{Deserialize, Serialize};

/// Why the pending set changed.
///
/// The count alone can't tell these apart, and the dialog's recovery differs: an amend under
/// an open group needs the non-destructive "this changed" affordance, while an approval of
/// that same group means the review is over. Same id, different affordance, so the reason
/// travels rather than being inferred from a follow-up status query.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum SuggestionChange {
    /// A sweep landed, so one or more groups are newly pending.
    Proposed,
    /// The agent re-proposed a group that was already pending; its ops may be different.
    Amended,
    /// The user approved a group and its ops went to the queue.
    Approved,
    /// The user rejected a group.
    Rejected,
    /// An approval the write engine refused gave its group back: pending again, nothing ran.
    GivenBack,
    /// A run that settled already changed files other pending groups named, so those ops were
    /// marked handled elsewhere: the groups shrank (their `revision` moved) or retired. Carries
    /// no group id, since it's about the OTHER groups. A newer suggestion taking a file over
    /// needs no reason of its own: it rides the `Proposed` or `Amended` that wrote it.
    HandledElsewhere,
}

/// One move of the pending set, as the host tells its windows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingMove {
    /// How many groups are pending now.
    pub group_count: u64,
    /// How many ops those groups hold between them.
    pub op_count: u64,
    /// The group this move was about, when it was about one.
    pub group_id: Option<i64>,
    /// Why the set moved.
    pub reason: SuggestionChange,
}
