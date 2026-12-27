//! What becomes of the originals a move left because their device gives no dates: the person's answer
//! and what the engine did with it (`delete/undated_originals.rs`).

use serde::{Deserialize, Serialize};

/// The answer to a move's undated originals ([`super::AppearedDuringMove::undated_count`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum UndatedOriginalsAnswer {
    /// They stay, and nobody is asked again.
    Keep,
    /// A person looked at the question and said to delete them for good.
    Delete,
    /// Nobody was asked: the person's "Always do this" says to delete them. ❗ Good
    /// for a move a person started, ❌ never for an agent's.
    DeleteAsAlways,
}

/// What the backend did with an [`UndatedOriginalsAnswer`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum UndatedOriginalsOutcome {
    /// They stay.
    Kept,
    /// A delete of its own runs now, or waits its turn. It looks at each file once
    /// more, and keeps the ones that don't match their copies.
    Deleting {
        /// The delete's own id.
        operation_id: String,
    },
    /// An agent started the move, so only the person's own answer deletes. They
    /// still wait for it.
    AskThePerson,
    /// Nothing waits under this id: it was answered, the move was undone, or Cmdr
    /// was restarted since. They all stay.
    NothingWaits,
}
