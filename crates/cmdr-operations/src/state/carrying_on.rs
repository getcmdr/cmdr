//! What only the whole state knows about carrying on past a failed item: whether the engine was built
//! to, and what else about the operation says to stop. The rules and the list are `../carry_on.rs`'s.

use std::sync::atomic::Ordering;

use cmdr_fs::app_path::AppPath;
use cmdr_fs::ignore_poison::IgnorePoison;

use super::WriteOperationState;
use crate::carry_on::FailedItem;

impl WriteOperationState {
    /// Carries on past a failed item if the engine was built to.
    pub(crate) fn carrying_on_like_its_engine(mut self) -> Self {
        let on = self.scope().host().carries_on_past_failures();
        self.carry_on.switch(on);
        self
    }

    /// [`Self::carrying_on_like_its_engine`], whatever the engine.
    #[cfg(test)]
    pub(crate) fn carrying_on(mut self) -> Self {
        self.carry_on.switch(true);
        self
    }

    /// Whether the operation goes on without `failed`, which is then on its list. `false`: the failure
    /// is the operation's, as it always was.
    ///
    /// ❗ A "yes" obliges the caller to keep the item out of every ledger of what was carried. When in
    /// doubt this says no: stopping never lost anybody a file.
    pub(crate) fn leaves_out(&self, failed: FailedItem<'_>) -> bool {
        self.carry_on.leaves_out(failed, || {
            !self.work_stopped()
                && !self.has_something_to_tell_about_the_destination()
                // A drive that left answers like a missing file, and only the mount table knows.
                && self.sides.as_ref().is_none_or(|sides| sides.vanished_side(None).is_none())
        })
    }

    /// Nobody can tell whether what was to land at `place` did.
    pub(crate) fn note_landing_in_doubt(&self, place: &AppPath) {
        self.landing_in_doubt.store(true, Ordering::Relaxed);
        self.carry_on.not_sure.may_have_landed(|| place.wire().into_owned());
    }

    /// Whether a landing left something at the destination that only a stopped operation's message
    /// names: complete files waiting for their name, or an original beside its own.
    fn has_something_to_tell_about_the_destination(&self) -> bool {
        self.landing_in_doubt.load(Ordering::Relaxed)
            || !self.kept_landings.lock_ignore_poison().is_empty()
            || !self.rescued_landings.lock_ignore_poison().is_empty()
            || !self.kept_originals.lock_ignore_poison().is_empty()
    }
}
