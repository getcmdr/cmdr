//! The volumes an operation started on, for the moment one of them is switched off.
//!
//! Most engines hold their volumes from the start, so an operation runs on the ones the
//! person started it on. A few look theirs up by id when their turn comes or part-way
//! (a delete, a zip edit, a batch rename, an undo), which is how they'd follow a share
//! whose direct connection a person switched off onto whatever serves it next: the OS
//! mount. That's another connection with other answers (a mounted share shows a link as
//! a folder, so a delete would go through it), and nobody asked for it.
//!
//! So the manager notes which volumes an operation names as it registers it, and such an
//! engine asks `WriteOperationState::volume` instead of the registry. A volume that's
//! still fine, that dropped, or that was replaced by a newer connection answers from the
//! registry, as always. Only a switched-off one answers as itself: every call on it
//! fails with the reason, so the operation ends there and says why.
//!
//! It also asks each of them to stay the place it is until the operation settles
//! ([`Volume::hold_same_place`]), so no reconnect in between leads it somewhere else. One it
//! looks up part-way is asked as it's found.

use std::sync::{Arc, Mutex, OnceLock, Weak};

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::{ConnectionState, TransferHold, Volume, VolumeId};

/// The volumes one operation names that a person can switch off, as they were when it was
/// registered.
// DEFAULT-OK: an operation nothing was noted for asks the registry alone.
#[derive(Default)]
pub(crate) struct HeldVolumes {
    switchable: OnceLock<Vec<(VolumeId, Arc<dyn Volume>)>>,
    same_places: Mutex<SamePlaces>,
}

// DEFAULT-OK: nothing held yet, and the operation is still on.
#[derive(Default)]
struct SamePlaces {
    /// Each volume once, however often an undo looks it up.
    held: Vec<(Weak<dyn Volume>, TransferHold)>,
    /// The operation settled, and what cleans up after it holds nothing.
    let_go: bool,
}

impl HeldVolumes {
    /// Notes `volumes`, once: the first registration is when the operation started.
    ///
    /// ❗ Only the ones a person can switch off ([`Volume::off_switch`]). An operation can
    /// wait for hours behind others, and a drive or a phone that left meanwhile isn't its to
    /// keep alive.
    pub(crate) fn note(&self, volumes: Vec<(VolumeId, Arc<dyn Volume>)>) {
        for (_, volume) in &volumes {
            self.hold_to_its_place(volume);
        }
        let switchable = volumes.into_iter().filter(|(_, volume)| volume.off_switch().is_some());
        let _ = self.switchable.set(switchable.collect());
    }

    /// Asks `volume` to stay the place it is until the operation settles. ❗ Also for one found
    /// part-way: a share opened again since, or whose direct connection came up only once the
    /// operation ran, is another instance than the one noted.
    pub(crate) fn hold_to_its_place(&self, volume: &Arc<dyn Volume>) {
        let mut places = self.same_places.lock_ignore_poison();
        let held = |(held, _): &(Weak<dyn Volume>, TransferHold)| std::ptr::addr_eq(held.as_ptr(), Arc::as_ptr(volume));
        if places.let_go || places.held.iter().any(held) {
            return;
        }
        if let Some(hold) = volume.hold_same_place() {
            places.held.push((Arc::downgrade(volume), hold));
        }
    }

    /// The operation settled, so where its volumes reconnect to is nothing to it any more. ❗ Not
    /// left to the drop: what cleans up after an operation can keep its state for long.
    pub(crate) fn let_go_of_places(&self) {
        let held = {
            let mut places = self.same_places.lock_ignore_poison();
            places.let_go = true;
            std::mem::take(&mut places.held)
        };
        // Outside the lock: a volume may act on being let go of.
        drop(held);
    }

    /// The volume noted under `volume_id`, if a person has switched it off since.
    pub(crate) fn switched_off(&self, volume_id: &VolumeId) -> Option<Arc<dyn Volume>> {
        self.all_switched_off()
            .find(|(id, _)| id.as_str() == volume_id.as_str())
            .map(|(_, volume)| Arc::clone(volume))
    }

    /// Any noted volume a person has switched off since.
    pub(crate) fn any_switched_off(&self) -> Option<Arc<dyn Volume>> {
        self.all_switched_off().next().map(|(_, volume)| Arc::clone(volume))
    }

    fn all_switched_off(&self) -> impl Iterator<Item = &(VolumeId, Arc<dyn Volume>)> {
        self.switchable
            .get()
            .into_iter()
            .flatten()
            .filter(|(_, volume)| is_switched_off(volume.as_ref()))
    }
}

/// Whether a person switched `volume`'s own connection off.
pub(crate) fn is_switched_off(volume: &dyn Volume) -> bool {
    volume.connection_state() == Some(ConnectionState::SwitchedOff)
}

#[cfg(test)]
#[path = "held_volumes_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "takeover_tests.rs"]
mod takeover_tests;
