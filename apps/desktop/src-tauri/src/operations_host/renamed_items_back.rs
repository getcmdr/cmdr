//! The items a batch rename left hidden that have a name again, waiting for the main window to say
//! so (`crates/cmdr-operations/src/in_flight_sweep_parked.rs` gives them one). Most turn up while
//! Cmdr starts, before any window listens, so an event alone would reach nobody: they queue here,
//! and the main window drains the queue at its start and on every [`RenamedItemsBackQueued`]
//! nudge, as it does for `state_recovery`.

use std::sync::Mutex;

use serde::Serialize;
use tauri::AppHandle;
use tauri_specta::Event;

use crate::ignore_poison::IgnorePoison;
use cmdr_operations::RenamedItemBack;

/// Typed `renamed-items-back-queued` event: an item waits in the queue. Carries nothing on
/// purpose, like `StateRecoveryQueued`: the main window drains the queue, so each item is told
/// once however many nudges and window starts race it.
#[derive(Debug, Clone, Serialize, specta::Type, Event)]
#[tauri_specta(event_name = "renamed-items-back-queued")]
pub struct RenamedItemsBackQueued;

static QUEUE: Mutex<Vec<RenamedItemBack>> = Mutex::new(Vec::new());

/// Queues `item`, and nudges the windows when there's an app to have any.
pub(crate) fn queue(app: Option<&AppHandle>, item: RenamedItemBack) {
    QUEUE.lock_ignore_poison().push(item);
    if let Some(app) = app
        && let Err(e) = RenamedItemsBackQueued.emit(app)
    {
        log::warn!(target: "copy", "couldn't nudge the windows about an item a rename had hidden: {e}");
    }
}

/// Everything queued since the last take, oldest first. The main window's to call.
pub(crate) fn take_queued() -> Vec<RenamedItemBack> {
    std::mem::take(&mut *QUEUE.lock_ignore_poison())
}

#[cfg(test)]
mod tests {
    use cmdr_operations::host::EngineEvents as _;

    use super::*;
    use crate::host_wiring::operations::events::TauriEngineEvents;

    /// What the sweep finds before any window exists waits, and is told once.
    #[test]
    fn an_item_found_before_a_window_listens_waits_for_it_and_is_taken_once() {
        let item = |name: &str| RenamedItemBack {
            name_before: name.to_string(),
            name_now: format!("{name} (recovered)"),
        };
        let events = TauriEngineEvents::new(None);

        events.renamed_item_back(item("Photos"));
        events.renamed_item_back(item("Trip"));

        assert_eq!(take_queued(), [item("Photos"), item("Trip")]);
        assert_eq!(take_queued(), []);
    }
}
