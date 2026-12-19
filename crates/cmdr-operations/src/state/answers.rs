//! What an operation answers by itself because nobody will be there to ask
//! (`types::StartAnswers`, an agent's start), and what its walks leave out as
//! protected.
//!
//! [`answers`](WriteOperationState::answers) is `None` for a person's operation,
//! which asks as it always has. Every place that would park on a person reads it
//! first: the refused-name prompt, the Locked question, the sources-gone
//! question, and each clash dispatcher's Stop arm (`conflict::without_a_person`).
//!
//! [`protected`](WriteOperationState::protected) is the host's protected-entries
//! check, set only for an agent's copy or compress: every walk the transfer
//! makes asks it of each folder it enters and each file it lands.

use super::super::types::StartAnswers;
use super::WriteOperationState;

impl WriteOperationState {
    /// Set what this operation answers by itself. Chained before wrapping the
    /// state in an `Arc`.
    pub(crate) fn answering(mut self, answers: Option<StartAnswers>) -> Self {
        self.answers = answers;
        self
    }

    /// Leaves out what the host's protected-entries check names, for an
    /// operation started with answers. A copy's and a compress's starts chain it
    /// after [`answering`](Self::answering); ❌ never a move's, which can't leave
    /// a child behind cleanly (a same-filesystem move renames the whole folder).
    pub(crate) fn leaving_out_protected(mut self) -> Self {
        if self.answers.is_some() {
            self.protected = self.scope().host().protected_entries().cloned();
        }
        self
    }
}
