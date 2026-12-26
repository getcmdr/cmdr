//! Why a volume left, for `volume-unmounted` to say: somebody asked it to, or it went by itself.
//!
//! The mount watchers only see that a mount is gone. Whoever knows more says so here BEFORE it goes:
//! Cmdr's own eject (`eject::in_flight`), the OS asking for a removal (macOS's unmount approver,
//! Windows' removal queries), and an operation that stopped because the drive was gone. The event
//! then reads it once ([`cause_of_leaving`]).
//!
//! ❌ Never decided on timing: a note stands until its volume leaves, its ask is called off, or the
//! volume arrives again. Where nobody can tell, the volume went by itself.

use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};

use serde::{Deserialize, Serialize};

use crate::ignore_poison::IgnorePoison;

/// Why a volume left.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum DepartureCause {
    /// Somebody ejected, unmounted, or disconnected it.
    OnPurpose,
    /// It went by itself, and an operation that was using it is what tells the person.
    ToldByOperation,
    /// It went by itself: pulled out, or dropped.
    WentAway,
}

/// Who asked a volume to leave.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asker {
    /// Cmdr's own eject, by its flight's ID, so a refused one takes back what it said for every
    /// volume of its disk.
    Eject(u64),
    /// The OS, for whoever asked it.
    System,
}

/// What's known about volumes that haven't left yet. Keyed by volume ID, or by mount path for a
/// mount no volume is registered under.
// DEFAULT-OK: nobody has asked for anything yet.
#[derive(Debug, Default)]
struct Departures {
    asked: HashMap<String, Asker>,
    told: HashSet<String>,
}

impl Departures {
    fn call_off_eject(&mut self, flight_id: u64) {
        self.asked.retain(|_, asker| *asker != Asker::Eject(flight_id));
    }

    fn call_off_system(&mut self, key: &str) {
        if self.asked.get(key) == Some(&Asker::System) {
            self.asked.remove(key);
        }
    }

    fn forget(&mut self, key: &str) {
        self.asked.remove(key);
        self.told.remove(key);
    }

    /// The volume known by `keys` left. Spends every note on it, so its next departure is judged
    /// afresh. `in_use` is whether an operation still runs on it: that one is about to say so.
    fn leave(&mut self, keys: &[&str], in_use: bool) -> DepartureCause {
        let mut asked = false;
        let mut told = in_use;
        for key in keys {
            asked |= self.asked.remove(*key).is_some();
            told |= self.told.remove(*key);
        }
        match (asked, told) {
            (true, _) => DepartureCause::OnPurpose,
            (false, true) => DepartureCause::ToldByOperation,
            (false, false) => DepartureCause::WentAway,
        }
    }
}

static DEPARTURES: LazyLock<Mutex<Departures>> = LazyLock::new(Mutex::default);

/// Cmdr's eject flight `flight_id` is about to take `volume_id` down.
pub(crate) fn eject_asked(volume_id: &str, flight_id: u64) {
    DEPARTURES
        .lock_ignore_poison()
        .asked
        .insert(volume_id.to_string(), Asker::Eject(flight_id));
}

/// Eject flight `flight_id` was refused: whatever it was taking down stays.
pub(crate) fn eject_refused(flight_id: u64) {
    DEPARTURES.lock_ignore_poison().call_off_eject(flight_id);
}

/// The OS was asked to take `key` (a volume ID, or a mount path) down, and it's about to. ❗ An
/// eject's own ask stays the eject's: macOS asks about those too, and a refused one is called off.
pub(crate) fn system_asked(key: &str) {
    DEPARTURES
        .lock_ignore_poison()
        .asked
        .entry(key.to_string())
        .or_insert(Asker::System);
}

/// `key` is still here after the OS was asked to take it down: that unmount was refused. ❗ An eject's
/// own ask is the eject's to call off. Only macOS learns of a refusal this way.
#[allow(dead_code, reason = "only macOS learns of a refused unmount this way")]
pub(crate) fn system_refused(key: &str) {
    DEPARTURES.lock_ignore_poison().call_off_system(key);
}

/// [`system_refused`], for an ask Cmdr made itself outside an eject flight ("Disconnect").
pub(crate) fn withdrawn(key: &str) {
    DEPARTURES.lock_ignore_poison().call_off_system(key);
}

/// An operation stopped because `volume_id` was gone, and tells the person so.
pub(crate) fn told_by_operation(volume_id: &str) {
    DEPARTURES.lock_ignore_poison().told.insert(volume_id.to_string());
}

/// `key` (a volume ID, or a mount path) is here, so whatever was said about it leaving is void.
pub(crate) fn arrived(key: &str) {
    DEPARTURES.lock_ignore_poison().forget(key);
}

/// Whether somebody asked one of `keys` (volume IDs, or mount paths) to leave. Spends nothing.
#[cfg_attr(
    target_os = "linux",
    allow(dead_code, reason = "Linux never learns who asked for an unmount")
)]
pub(crate) fn somebody_asked(keys: &[&str]) -> bool {
    let departures = DEPARTURES.lock_ignore_poison();
    keys.iter().any(|key| departures.asked.contains_key(*key))
}

/// Why the mount at `volume_path` left, with every note on it spent. `served` is the volume that was
/// mounted there, `None` when none was registered.
pub(crate) fn cause_of_leaving(volume_path: &str, served: Option<&str>) -> DepartureCause {
    let in_use = served.is_some_and(|id| {
        crate::operations_host::operations()
            .is_ok_and(|ops| ops.busy_volume_ids().iter().any(|busy| busy.as_str() == id))
    });
    let keys: Vec<&str> = served.into_iter().chain([volume_path]).collect();
    DEPARTURES.lock_ignore_poison().leave(&keys, in_use)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DRIVE: &str = "vol-a";
    const SIBLING: &str = "vol-b";

    fn asked(by: &[(&str, Asker)]) -> Departures {
        Departures {
            asked: by.iter().map(|(id, asker)| ((*id).to_string(), *asker)).collect(),
            told: HashSet::new(),
        }
    }

    #[test]
    fn a_drive_nobody_asked_to_leave_went_by_itself() {
        assert_eq!(Departures::default().leave(&[DRIVE], false), DepartureCause::WentAway);
    }

    #[test]
    fn an_eject_covers_every_volume_it_takes_and_only_those() {
        let mut departures = asked(&[(DRIVE, Asker::Eject(1)), (SIBLING, Asker::Eject(1))]);
        assert_eq!(departures.leave(&[SIBLING], false), DepartureCause::OnPurpose);
        assert_eq!(departures.leave(&[DRIVE], false), DepartureCause::OnPurpose);
        assert_eq!(departures.leave(&["vol-c"], false), DepartureCause::WentAway);
    }

    #[test]
    fn a_refused_eject_takes_back_its_own_word_only() {
        let mut departures = asked(&[
            (DRIVE, Asker::Eject(1)),
            (SIBLING, Asker::Eject(1)),
            ("vol-c", Asker::Eject(2)),
            ("vol-d", Asker::System),
        ]);
        departures.call_off_eject(1);
        assert_eq!(departures.leave(&[DRIVE], false), DepartureCause::WentAway);
        assert_eq!(departures.leave(&[SIBLING], false), DepartureCause::WentAway);
        assert_eq!(departures.leave(&["vol-c"], false), DepartureCause::OnPurpose);
        assert_eq!(departures.leave(&["vol-d"], false), DepartureCause::OnPurpose);
    }

    #[test]
    fn an_unmount_the_system_refused_takes_back_its_own_word_only() {
        let mut departures = asked(&[(DRIVE, Asker::System), (SIBLING, Asker::Eject(1))]);
        departures.call_off_system(DRIVE);
        departures.call_off_system(SIBLING);
        assert_eq!(departures.leave(&[DRIVE], false), DepartureCause::WentAway);
        assert_eq!(departures.leave(&[SIBLING], false), DepartureCause::OnPurpose);
    }

    #[test]
    fn a_drive_plugged_back_in_and_pulled_went_by_itself() {
        let mut departures = asked(&[(DRIVE, Asker::System)]);
        departures.told.insert(DRIVE.to_string());
        departures.forget(DRIVE);
        assert_eq!(departures.leave(&[DRIVE], false), DepartureCause::WentAway);
    }

    #[test]
    fn a_note_is_spent_once() {
        let mut departures = asked(&[(DRIVE, Asker::Eject(1))]);
        assert_eq!(departures.leave(&[DRIVE], false), DepartureCause::OnPurpose);
        assert_eq!(departures.leave(&[DRIVE], false), DepartureCause::WentAway);
    }

    #[test]
    fn an_operation_that_stopped_over_it_or_still_runs_on_it_does_the_telling() {
        let mut departures = Departures::default();
        departures.told.insert(DRIVE.to_string());
        assert_eq!(departures.leave(&[DRIVE], false), DepartureCause::ToldByOperation);
        assert_eq!(departures.leave(&[SIBLING], true), DepartureCause::ToldByOperation);
    }

    #[test]
    fn an_eject_is_on_purpose_whatever_else_is_known() {
        let mut departures = asked(&[(DRIVE, Asker::Eject(1))]);
        departures.told.insert(DRIVE.to_string());
        assert_eq!(departures.leave(&[DRIVE], true), DepartureCause::OnPurpose);
        // Both notes are spent with it.
        assert_eq!(departures.leave(&[DRIVE], false), DepartureCause::WentAway);
    }

    #[test]
    fn a_mount_no_volume_is_registered_under_goes_by_its_path() {
        let mut departures = asked(&[("/Volumes/testshare", Asker::System)]);
        assert_eq!(
            departures.leave(&[DRIVE, "/Volumes/testshare"], false),
            DepartureCause::OnPurpose
        );
    }
}
