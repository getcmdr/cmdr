//! The recovery notice's queue, and the unsaved-list notice's lists and retry. Pass-throughs to
//! `crate::state_recovery` and `crate::state_recovery::unsaved`.

use std::time::Duration;

use cmdr_fs::deadline::blocking_with_timeout;

use crate::state_recovery::StateRecovery;
use crate::state_recovery::unsaved::{self, SaveRetry, SavedList, UnsavedList, UnsavedReason};

/// Every state file Cmdr set aside since the last call, oldest first. The main window calls it at
/// start and on each `state-recovery-queued` nudge; the queue drains, so each shows once.
#[tauri::command]
#[specta::specta]
pub fn take_state_recoveries() -> Vec<StateRecovery> {
    crate::state_recovery::take_queued()
}

/// Every list with a change that isn't on disk. The main window shows exactly these, asking at
/// start and on each `unsaved-lists-changed`.
#[tauri::command]
#[specta::specta]
pub fn get_unsaved_lists() -> Vec<UnsavedList> {
    unsaved::unsaved_lists()
}

/// Writes `list`'s pending change again: the unsaved-list notice's "Try again". The write can
/// wait out the rename's retry, so it runs off the IPC thread; a write still going at the
/// deadline answers `Unsaved`, and a later "Try again" finds it landed (`NothingPending`).
#[tauri::command]
#[specta::specta]
pub async fn retry_unsaved_list(list: SavedList) -> SaveRetry {
    blocking_with_timeout(
        Duration::from_secs(5),
        SaveRetry::Unsaved {
            reason: UnsavedReason::Other,
        },
        move || unsaved::retry(list),
    )
    .await
}
