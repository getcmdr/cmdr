//! One part of a compound operation, run on a state of its own that obeys the
//! whole's controls: [`WriteOperationState::child_of`].
//!
//! A synchronize run (`sync/`) drives the ordinary copy, delete, trash, and move
//! drivers, and each kind of work journals as the operation it is: its own row,
//! its own id, the per-kind undo rules unchanged. A state carries its journal
//! (through its `OpScope`) and the per-transfer facts the drivers read from it
//! (the journal volumes, the destination's name rules, the entries placed), so a
//! part takes a fresh state. What it SHARES with the run is everything a person
//! or the engine reaches the run through by id: its intent, its pause gate, its
//! conflict slot, a "Skip all" about refused names, its outage wait, its waits for held originals,
//! the human-wait clock, its target binding, a cancel that reaches the part's backends, and the items
//! no path reaches, which the run's one completion names. So a click on the run stops or parks
//! whichever part is running, at the part's own boundaries.

use std::sync::Arc;

use super::super::locked_sources_slot::LockedSourcesSlot;
use super::super::unopenable_archive_slot::UnopenableArchiveSlot;
use super::WriteOperationState;

impl WriteOperationState {
    /// Hold this operation's clashes to what each landing held at review time
    /// (`target_binding.rs`). Chained before wrapping the state in an `Arc`.
    pub(crate) fn with_expected_targets(mut self, targets: Arc<super::super::target_binding::ExpectedTargets>) -> Self {
        self.expected_targets = Some(targets);
        self
    }

    /// A fresh state for one part of `parent`, journaling under its own scope,
    /// that stops, parks, and waits out an outage with `parent`.
    ///
    /// ❗ The part's cancel tokens are CHILDREN of the parent's: a stop on the
    /// run fires them, and a part's own failure drain (`stop_work_after_failure`)
    /// stays inside the part, so the run decides what a failed part means. The
    /// conflict slot is the parent's: a synchronize run asks about no clash (Skip or
    /// Overwrite only), but a name the destination refuses is asked about whatever
    /// the policy, and an answer or a cancel only knows the run's id. A "Skip all"
    /// there holds for the parts still to come, so its latch is the parent's too.
    pub(crate) fn child_of(parent: &WriteOperationState) -> Self {
        let mut child = Self::scoped(parent.progress_interval, Arc::new(parent.scope().sibling()));
        child.intent = parent.intent.clone();
        child.human_wait = Arc::clone(&parent.human_wait);
        child.conflict_slot = Arc::clone(&parent.conflict_slot);
        child.refused_names = Arc::clone(&parent.refused_names);
        child.locked_sources = LockedSourcesSlot::new(Arc::clone(&parent.human_wait));
        child.unopenable_archive = UnopenableArchiveSlot::new(Arc::clone(&parent.human_wait));
        child.pause_gate = Arc::clone(&parent.pause_gate);
        child.outage = Arc::clone(&parent.outage);
        child.outage_policy = parent.outage_policy;
        child.cleanup_policy = parent.cleanup_policy;
        child.put_back_waits = Arc::clone(&parent.put_back_waits);
        child.backend_cancel = parent.backend_cancel.child_token();
        child.stop_work = child.backend_cancel.child_token();
        child.backend_abort = parent.backend_abort.child_token();
        child.out_of_reach = Arc::clone(&parent.out_of_reach);
        child.expected_targets = parent.expected_targets.clone();
        child.note_hidden_links_accepted(parent.accepts_hidden_links());
        child
    }
}
