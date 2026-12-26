//! The assistant's own events, each name a literal in its `capture` (`analytics-event-catalog` reads it).

use serde_json::Value;

use crate::analytics::events::capture;

/// One Ask Cmdr turn, or a send refused before it.
pub(super) fn ask_cmdr_turn(props: Value) {
    capture("ask_cmdr_turn", props);
}

/// How one wake ended.
pub(super) fn agent_wake(props: Value) {
    capture("agent_wake", props);
}
