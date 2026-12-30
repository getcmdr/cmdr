//! The app's one [`VisitStore`]: which folders the person opened in Cmdr.
//!
//! This is what everyone calls. The launch step that builds it, and what hands its counts
//! to the scorer, is `host_wiring/visits.rs`.

pub(crate) mod which_folders;

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use cmdr_fs::volume::VolumeId;
use cmdr_visits::VisitStore;

use crate::managed_policy::ManagedPolicy;

/// How long quitting waits for visits to reach the disk: a save takes milliseconds, and a
/// disk that doesn't answer must not keep Cmdr from quitting.
const EXIT_SAVE_CAP: Duration = Duration::from_secs(2);

static VISITS: OnceLock<Arc<VisitStore>> = OnceLock::new();

/// Keeps the store `host_wiring::visits::install` built, the only caller.
pub(crate) fn install(built: Arc<VisitStore>) {
    if VISITS.set(built).is_err() {
        log::warn!(target: "visits", "the visit store was already installed; keeping the first one");
    }
}

/// This app's visit store, or `None` when no data dir resolved at launch (and in a test
/// binary, which never installs one).
pub(crate) fn visits() -> Option<&'static Arc<VisitStore>> {
    VISITS.get()
}

/// The person's switch (`folderVisits.enabled`), which the organization's policy can hold off.
/// Blocking: off returns once nothing is being written any more.
pub(crate) fn apply_switch(on: bool) {
    if let Some(visits) = visits() {
        switch(visits, on, || crate::managed_policy::current().folder_visits_disabled());
    }
}

/// `held_off` is asked again after an "on": a policy that arrived between the question and the switch
/// has already turned counting off, and the late "on" would undo it.
fn switch(visits: &VisitStore, on: bool, held_off: impl Fn() -> bool) {
    let on = on && !held_off();
    visits.set_counting(on);
    if on && held_off() {
        visits.set_counting(false);
    }
}

/// A policy change: counting has stopped when this returns. A lifted policy leaves it off until
/// the settings applier pushes the person's own choice, which it does on the same change.
pub(crate) fn on_policy_applied(policy: &ManagedPolicy) {
    if policy.folder_visits_disabled()
        && let Some(visits) = visits()
    {
        visits.set_counting(false);
        log::info!(target: "visits", "the organization's policy stopped counting opened folders");
    }
}

/// Deletes the visits on servers the person forgot, on a thread of its own: it may wait for a save.
/// A command that answers on the main thread doesn't wait for it.
///
/// ❗ Only for the person's own "Forget this server", and after its session went: a pane leaving
/// the server counts the folder it left.
pub(crate) fn forget_servers(places: Vec<VolumeId>) -> tauri::async_runtime::JoinHandle<()> {
    tauri::async_runtime::spawn_blocking(move || {
        let Some(visits) = visits() else { return };
        for place in &places {
            if let Err(e) = visits.forget_drive(place) {
                log::warn!(target: "visits", "the visits of the forgotten '{place}' weren't deleted: {e}");
            }
        }
    })
}

/// Hands each moved server's visits to its new id: `(old, new)`. Blocking.
pub(crate) fn follow_server_move(places: &[(VolumeId, VolumeId)]) {
    let Some(visits) = visits() else { return };
    for (old, new) in places {
        if let Err(e) = visits.follow_moved_drive(old, new) {
            log::warn!(target: "visits", "the visits of '{old}' didn't follow it to '{new}': {e}");
        }
    }
}

/// Whether the visits of a folder are still kept: a score holds a copy of its count, which outlives
/// a delete until the drive is scored again. True where no store runs. Blocking.
pub(crate) fn still_keeps(drive: &VolumeId, path: &str) -> bool {
    visits().is_none_or(|visits| visits.visits(drive).contains_key(path))
}

/// Quit: writes what's waiting and lets a save under way finish, briefly.
pub(crate) fn save_on_exit() {
    if let Some(visits) = visits()
        && !visits.save_before_quitting(EXIT_SAVE_CAP)
    {
        log::warn!(target: "visits", "Quit before the last visits reached the disk");
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    /// The person's "on" was on its way when the policy arrived and turned counting off.
    #[test]
    fn an_on_that_a_policy_overtook_leaves_counting_off() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = VisitStore::new(dir.path());
        let asked = Cell::new(0);
        switch(&store, true, || {
            asked.set(asked.get() + 1);
            if asked.get() == 1 {
                // The policy lands right after this answer.
                store.set_counting(false);
                return false;
            }
            true
        });
        assert!(!store.is_counting());
    }

    #[test]
    fn the_switch_does_what_the_person_says_where_no_policy_holds_it_off() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = VisitStore::new(dir.path());
        for on in [false, true] {
            switch(&store, on, || false);
            assert_eq!(store.is_counting(), on);
            switch(&store, on, || true);
            assert!(!store.is_counting());
        }
    }
}
