//! `suggestions-changed`, the event every window hears when the pending suggestion set moves. When it
//! fires, and what never rides on it: `crates/cmdr-suggested-ops/src/changed.rs`.

use serde::{Deserialize, Serialize};
use tauri_specta::Event;

use cmdr_suggested_ops::{PendingMove, SuggestionChange};

/// The pending suggestion set changed.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
#[tauri_specta(event_name = "suggestions-changed")]
pub struct SuggestionsChanged {
    /// How many groups are pending now, so the indicator renders without a follow-up query.
    pub pending_group_count: u64,
    /// How many ops those groups hold between them. Free: it is the same `COUNT(*)` shape.
    pub pending_op_count: u64,
    /// The group this change was about, when it was about one. `None` for a sweep that
    /// landed several at once. It is what lets an open review tell "the group I am looking at
    /// moved" from "something else appeared".
    pub group_id: Option<i64>,
    pub reason: SuggestionChange,
}

impl From<PendingMove> for SuggestionsChanged {
    fn from(moved: PendingMove) -> Self {
        Self {
            pending_group_count: moved.group_count,
            pending_op_count: moved.op_count,
            group_id: moved.group_id,
            reason: moved.reason,
        }
    }
}
