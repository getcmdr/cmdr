//! What only the whole state knows about carrying on past a failed item: whether the engine was built
//! to, and what else about the operation says to stop. The rules and the list are `../carry_on.rs`'s.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use cmdr_fs::app_path::AppPath;
use cmdr_fs::ignore_poison::IgnorePoison;

use super::WriteOperationState;
use crate::carry_on::FailedItem;
use crate::endings::NotLanded;
use crate::stayed::WhatStayed;
use crate::types::{Headed, LandedBefore, NotTransferred, TransferTally, WriteOperationError};
use crate::wire_paths::start_native;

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
    pub(crate) fn goes_on_without(&self, failed: FailedItem<'_>) -> bool {
        self.carry_on.goes_on_without(failed, || {
            !self.work_stopped()
                && !self.has_something_to_tell_about_the_destination()
                // A drive that left answers like a missing file, and only the mount table knows.
                && self.sides.as_ref().is_none_or(|sides| sides.vanished_side(None).is_none())
        })
    }

    /// Goes on from the operation it's a Retry of: with `gone` on its list, each counted as one that failed
    /// ([`CarryOn::already_gone`]), and with what that one `landed`: its own where they
    /// are headed (❗ after a move that's the only copy, which an Overwrite here would replace), and left
    /// alone as it is for the rest of a stopped one.
    ///
    /// [`CarryOn::already_gone`]: crate::carry_on::CarryOn::already_gone
    pub(crate) fn goes_on_from(&self, gone: &[Headed], landed: &LandedBefore) {
        if let Some(all) = &landed.all {
            // Set once, before anything lands.
            let _ = self.placed.before.set(Arc::clone(all));
        }
        for landed in &landed.never_replaced {
            self.placed.note_app(landed);
            if let Ok(native) = start_native(landed) {
                self.placed.note(&native);
            }
        }
        if landed.is_another_run {
            self.endings.an_original_went();
        }
        for gone in gone {
            self.carry_on.already_gone(gone);
        }
        self.endings.record(NotLanded::FAILED.ending(0), gone.len());
    }

    /// Lists `lost`, the items of a Retry that can't go where they were headed (each with whether it's a
    /// folder, and why), like [`Self::goes_on_from`].
    pub(crate) fn note_lost_their_folder(&self, lost: Vec<(Headed, bool, WriteOperationError)>) {
        self.endings.record(NotLanded::FAILED.ending(0), lost.len());
        for (headed, is_folder, error) in lost {
            self.carry_on.lost_its_folder(headed, is_folder, &error);
        }
    }

    /// What became of every file of it so far, where it carries on past a failed one.
    pub(crate) fn transfer_tally(&self) -> Option<TransferTally> {
        let (failed, not_sure) = (self.carry_on.files_left_out(), self.carry_on.not_sure.items().len());
        let tally = self.endings.tally(failed, not_sure).filter(|_| self.carry_on.is_on())?;
        Some(TransferTally {
            nothing_moved: tally.nothing_moved && !self.has_something_to_tell_about_the_destination(),
            ..tally
        })
    }

    /// The list for a result that went through, with its numbers: ❗ the same ones its kept row has, or the
    /// two would count an original that stayed all the same differently.
    pub(crate) fn left_behind(&self) -> Option<NotTransferred> {
        let list = self.carry_on.not_transferred()?;
        Some(NotTransferred {
            tally: self.transfer_tally(),
            ..list
        })
    }

    /// What it left behind and what it landed, for its Retry. `None` before it knew its destination.
    pub(crate) fn what_stayed(&self) -> Option<WhatStayed> {
        let (lands_in, items) = self.carry_on.what_stayed()?;
        Some(WhatStayed {
            lands_in,
            items,
            landed: Arc::clone(&self.placed),
            landed_whole: true,
        })
    }

    /// Whether nobody can vouch for all that landed: a landing wasn't confirmed, or a drive left. A Cancel
    /// can hide either.
    pub(crate) fn is_in_doubt_about_what_landed(&self) -> bool {
        self.landing_in_doubt.load(Ordering::Relaxed)
            || self
                .sides
                .as_ref()
                .is_some_and(|sides| sides.vanished_side(None).is_some())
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
