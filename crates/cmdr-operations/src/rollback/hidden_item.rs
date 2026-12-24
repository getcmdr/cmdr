//! The item a rename's undo keeps under a private name for a moment, so two names can swap back,
//! and how that ends: off it again, never there at all, or left for the leftover sweep.

use std::sync::Mutex;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::VolumeError;
use cmdr_operation_log::rollback::HiddenItem;

use crate::in_flight_temps::{Parked, ParkedItems};
use crate::scope::OpScope;

/// What one reversal hides, one item at a time.
pub(super) struct HiddenItems {
    /// The ledger's records of what's hidden.
    records: ParkedItems,
    now: Mutex<Option<Hidden>>,
}

struct Hidden {
    private: AppPathBuf,
    record: Parked,
    /// Whether the item can be on its private name: a rename onto it went through, or ended in
    /// a way that doesn't rule that out.
    may_be_there: bool,
}

impl HiddenItems {
    pub(super) fn of(scope: &OpScope) -> Self {
        Self {
            records: ParkedItems::of(scope),
            now: Mutex::new(None),
        }
    }

    /// Writes down where `item` belongs before it moves. `false`: it must stay where it is.
    pub(super) async fn about_to_hide(&self, item: HiddenItem<'_>) -> bool {
        // Rotations run one after the other, so an earlier one is over.
        self.leave();
        let record = self
            .records
            .park_on(
                item.volume_id,
                item.volume.as_ref(),
                item.private,
                item.before,
                item.home,
            )
            .await;
        let Ok(record) = record else { return false };
        *self.now.lock_ignore_poison() = Some(Hidden {
            private: item.private.to_owned(),
            record,
            may_be_there: false,
        });
        true
    }

    /// Hears how a move onto `to` ended, which may be the private name.
    pub(super) fn renamed_onto(&self, to: &AppPath, renamed: &Result<(), VolumeError>) {
        let stayed = matches!(renamed, Err(refused) if surely_refused(refused));
        if let Some(hidden) = &mut *self.now.lock_ignore_poison()
            && *hidden.private == *to
        {
            hidden.may_be_there |= !stayed;
        }
    }

    /// An item moved off `from`: if that was its private name, there's nothing to remember.
    pub(super) fn moved_off(&self, from: &AppPath) {
        let gone = self.now.lock_ignore_poison().take_if(|hidden| *hidden.private == *from);
        if let Some(hidden) = gone {
            self.records.landed(hidden.record);
        }
    }

    /// Hands an item that may still be hidden to the leftover sweep.
    ///
    /// ❗ Only one that may be there. The sweep runs in the background, and the next undo hides the
    /// same item under the same name, so a sweep with nothing to do would meet that one there and
    /// give it a name in the middle of its undo.
    fn leave(&self) {
        match self.now.lock_ignore_poison().take() {
            Some(hidden) if hidden.may_be_there => self.records.leave(hidden.record),
            Some(hidden) => self.records.landed(hidden.record),
            None => {}
        }
    }

    /// The reversal is over and its journal closed: whatever it had to leave hidden gets a name
    /// from the leftover sweep.
    pub(super) fn release(&self) {
        self.leave();
        self.records.release();
    }
}

/// Whether `refused` says for certain that nothing moved. ❗ Everything else may have moved the
/// item and lost the answer, a dropped connection above all.
fn surely_refused(refused: &VolumeError) -> bool {
    refused.is_in_use()
        || matches!(
            refused,
            VolumeError::AlreadyExists(_) | VolumeError::PermissionDenied { .. } | VolumeError::ReadOnly(_)
        )
}
