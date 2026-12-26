//! How much a lesson counts for once the decision ring runs out of room.
//!
//! Its own module so [`MemoryStore`](super::MemoryStore) can take one without depending on the ring
//! (`outcomes.rs`), which depends on the store.

use cmdr_main_db::types::ProposalDecision;

/// How much a lesson is worth keeping once it's no longer fresh.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LessonWeight {
    /// What the user did, and nothing about why.
    Plain,
    /// The user said why. It holds for suggestions nobody has made yet, where a plain answer says
    /// something about one pattern only, so it outlives plain ones.
    Explained,
}

impl LessonWeight {
    /// What `decision` is worth: more when the user said why.
    pub fn of(decision: &ProposalDecision) -> Self {
        match decision.reason {
            Some(_) => LessonWeight::Explained,
            None => LessonWeight::Plain,
        }
    }
}
