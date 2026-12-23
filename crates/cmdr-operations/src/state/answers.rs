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
//! check, set only for an agent's copy, move, or compress: every walk the transfer
//! makes asks it of each folder it enters and each file it lands, where it sits
//! and where it would land, and a move that renames walks its tree with it first
//! ([`rename_must_not_carry`](WriteOperationState::rename_must_not_carry)).

use super::super::types::StartAnswers;
use super::WriteOperationState;

impl WriteOperationState {
    /// The byte budget an agent's start set, shared by every read of this operation.
    pub(crate) fn byte_budget(&self) -> Option<crate::types::ByteBudget> {
        self.budget.clone()
    }

    /// Set what this operation answers by itself. Chained before wrapping the
    /// state in an `Arc`.
    pub(crate) fn answering(mut self, answers: Option<StartAnswers>) -> Self {
        self.budget = answers
            .as_ref()
            .and_then(|answers| answers.byte_budget)
            .map(crate::types::ByteBudget::of);
        self.answers = answers;
        self
    }

    /// Leaves out what the host's protected-entries check names, for an
    /// operation started with answers. A copy's and a compress's starts chain it
    /// after [`answering`](Self::answering). Every move's start chains it too: a move that
    /// copies (across volumes or filesystems) sweeps a ledger, so a left-out child stays in its
    /// source folder, and a move that renames refuses instead
    /// ([`rename_must_not_carry`](Self::rename_must_not_carry)).
    pub(crate) fn leaving_out_protected(mut self) -> Self {
        if self.answers.is_some() {
            self.protected = self.scope().host().protected_entries().cloned();
        }
        self
    }

    /// The check an agent's RENAME walks its whole tree with before it moves anything, and what
    /// the person agreed to (`crate::carried_protected`): a rename can't leave a protected child
    /// behind, so an entry outside the agreed ground refuses. `None` for a person's operation.
    pub(crate) fn rename_must_not_carry(
        &self,
    ) -> Option<(
        &dyn super::super::host::ProtectedEntries,
        &super::super::types::AgreedGround,
    )> {
        Some((self.protected.as_deref()?, &self.answers.as_ref()?.agreed))
    }

    /// Whether an entry an agent's copy or move would land at `landing`, which is `grounds`
    /// ground, stays out: protected ground the person didn't agree to there, and Cmdr's own data
    /// always. `folder_existed` says whether the folder it lands in was there before this
    /// operation: a repository's hooks landing in a folder this walk made (a fresh repo keeping its
    /// own) merge into nothing, so they're exempt; every other kind counts wherever it lands.
    pub(crate) fn landing_stays_out(
        &self,
        landing: &cmdr_fs::app_path::AppPath,
        grounds: super::super::host::Grounds,
        folder_existed: impl FnOnce() -> bool,
    ) -> bool {
        let Some(answers) = &self.answers else {
            return false;
        };
        if grounds.cmdr_data {
            return true;
        }
        let counts = !grounds.merges_only_into_what_was_there() || folder_existed();
        grounds.any() && !answers.agreed.covers_landing(landing, grounds) && counts
    }
}

impl WriteOperationState {
    /// Whether a folder meeting a same-named folder on a move is skipped as a clash instead of
    /// merged: what the start's answers say (`StartAnswers::skips_folder_merges`), ❌ never
    /// inferred from their being there, or a batch rename's own rule
    /// (`target_names::FolderClash`), whoever started it. Any other move of a person's has no
    /// answers and merges as it always has: a merge's one row names a folder that also holds
    /// files the move never touched, so it voids the undo (`DirectoryMerge`).
    pub(crate) fn skips_folder_merges(&self) -> bool {
        self.target_names.skips_folder_merges()
            || self.answers.as_ref().is_some_and(|answers| answers.skips_folder_merges)
    }

    /// Whether this operation was told it's fully rollbackable, so every act that would end
    /// that is refused BEFORE it's made (`StartAnswers::requires_rollbackable`).
    pub(crate) fn requires_rollbackable(&self) -> bool {
        self.answers
            .as_ref()
            .is_some_and(|answers| answers.requires_rollbackable)
    }
}
