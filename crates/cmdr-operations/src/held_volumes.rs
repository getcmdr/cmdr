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

use std::sync::{Arc, OnceLock};

use cmdr_fs::volume::{ConnectionState, Volume};

/// The volumes one operation names that a person can switch off, as they were when it was
/// registered.
// DEFAULT-OK: an operation nothing was noted for asks the registry alone.
#[derive(Default)]
pub(crate) struct HeldVolumes(OnceLock<Vec<(String, Arc<dyn Volume>)>>);

impl HeldVolumes {
    /// Notes `volumes`, once: the first registration is when the operation started.
    ///
    /// ❗ Only the ones a person can switch off ([`Volume::off_switch`]). An operation can
    /// wait for hours behind others, and a drive or a phone that left meanwhile isn't its to
    /// keep alive.
    pub(crate) fn note(&self, volumes: Vec<(String, Arc<dyn Volume>)>) {
        let switchable = volumes.into_iter().filter(|(_, volume)| volume.off_switch().is_some());
        let _ = self.0.set(switchable.collect());
    }

    /// The volume noted under `volume_id`, if a person has switched it off since.
    pub(crate) fn switched_off(&self, volume_id: &str) -> Option<Arc<dyn Volume>> {
        self.all_switched_off()
            .find(|(id, _)| id == volume_id)
            .map(|(_, volume)| Arc::clone(volume))
    }

    /// Any noted volume a person has switched off since.
    pub(crate) fn any_switched_off(&self) -> Option<Arc<dyn Volume>> {
        self.all_switched_off().next().map(|(_, volume)| Arc::clone(volume))
    }

    fn all_switched_off(&self) -> impl Iterator<Item = &(String, Arc<dyn Volume>)> {
        self.0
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
