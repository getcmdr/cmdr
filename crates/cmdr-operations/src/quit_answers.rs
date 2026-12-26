//! What asking to quit answers while operations may be running. The gate that decides is the app's
//! (`quit/`).

use serde::{Deserialize, Serialize};

use crate::OperationSnapshot;

/// What the caller of a quit request should do about the quit it was
/// handed.
#[derive(Debug, Clone)]
pub enum QuitOutcome {
    /// Nothing to lose, or the decision is already made: let the exit through.
    Proceed,
    /// The gate is asking the user. Prevent the exit (and the window close);
    /// the gate ends the process itself once it has an answer or its deadline.
    Held {
        /// What's holding it, the same list the dialog is showing. A caller that
        /// isn't a window (the `quit` tool) has no other way to learn what it
        /// would be interrupting.
        operations: Vec<OperationSnapshot>,
        /// Milliseconds left before the gate quits on its own. On a second
        /// request this is what's LEFT of the countdown already running, not a
        /// fresh one.
        countdown_ms: u32,
    },
}

impl QuitOutcome {
    /// Whether the exit has to be prevented. The two app-level entry points act
    /// on nothing else.
    pub fn is_held(&self) -> bool {
        matches!(self, Self::Held { .. })
    }
}

/// What a confirmed or called-off quit did with the answer.
///
/// Either answer can arrive late or never, and the gate's own deadline may have
/// claimed the decision first. A caller that can't see the dialog (an agent over
/// MCP) has nothing else to tell it whether its answer landed, so the outcome is
/// returned rather than dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum QuitAnswer {
    /// The gate was holding a quit, and this answer decided it.
    Answered,
    /// Nothing was pending: no quit was held, or the decision was already made
    /// (the countdown ran out, or another surface answered first).
    NoQuitPending,
}
