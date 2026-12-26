//! State recovery in this app: `cmdr-state-recovery`, whole, plus what only the app has: who
//! hears about a recovery ([`install`]), the two events that nudge the windows, and the plugin
//! stores' check before anything loads them ([`recover_plugin_stores`]).

mod plugin_stores;

use std::sync::OnceLock;

use serde::Serialize;
use tauri::AppHandle;
use tauri_specta::Event;

use crate::security_log::{self, SecurityEvent};

#[cfg(test)]
pub use cmdr_state_recovery::testing;
#[cfg(doc)] // For a doc link below whose text reaches `bindings.ts`.
use cmdr_state_recovery::unsaved::unsaved_lists;
use cmdr_state_recovery::{RecoveryHost, sweep_leftover_temps};
pub use cmdr_state_recovery::{
    StateFile, StateRead, StateRecovery, StateWriteError, lenient_entries, person_list, read_state_file, set_aside,
    take_queued, unsaved, write_state_file,
};
pub use plugin_stores::{license_file_recovered, recover_plugin_stores, settings_for_consent};

const LOG_TARGET: &str = "state_recovery";

/// Typed `state-recovery-queued` event: a recovery is waiting in the queue. Carries nothing on
/// purpose: the main window drains the queue, so a recovery is shown once however many nudges
/// and window starts race it.
///
/// `Serialize` only beside the derive, like `SecurityNoticeRaised`: nothing listens Rust-side.
#[derive(Debug, Clone, Serialize, specta::Type, Event)]
#[tauri_specta(event_name = "state-recovery-queued")]
pub struct StateRecoveryQueued;

/// Typed `unsaved-lists-changed` event: [`unsaved_lists`] answers something new. Carries nothing on
/// purpose: the main window asks.
#[derive(Debug, Clone, Serialize, specta::Type, Event)]
#[tauri_specta(event_name = "unsaved-lists-changed")]
pub struct UnsavedListsChanged;

static APP: OnceLock<AppHandle> = OnceLock::new();

/// Connects recoveries to the security log and the windows. Needs no running app, so `lib.rs` calls
/// it as `run()` starts: a recovery before it would miss the log.
pub fn install() {
    cmdr_state_recovery::install(RecoveryHost {
        file_recovered: |file| security_log::record(SecurityEvent::StateFileRecovered { file }),
        recovery_queued: || {
            if let Some(app) = APP.get()
                && let Err(e) = StateRecoveryQueued.emit(app)
            {
                log::warn!(target: LOG_TARGET, "A recovery notice didn't reach the windows: {e}");
            }
        },
        unsaved_lists_changed: || {
            if let Some(app) = APP.get()
                && let Err(e) = UnsavedListsChanged.emit(app)
            {
                log::warn!(target: LOG_TARGET, "An unsaved-list notice didn't reach the windows: {e}");
            }
        },
        report_bug: |message| crate::log_error!(target: LOG_TARGET, "{message}"),
    });
}

/// [`sweep_leftover_temps`] on the app data dir, at launch.
pub fn sweep_leftover_temps_of(app: &AppHandle) {
    if let Ok(dir) = crate::config::resolved_app_data_dir(app) {
        sweep_leftover_temps(&dir);
    }
}

/// Lets later recoveries and unsaved lists nudge the windows. Earlier ones wait to be asked for,
/// which is how the ones `setup()` finds reach a window that doesn't exist yet.
pub fn init(app: &AppHandle) {
    let _ = APP.set(app.clone());
}

#[cfg(test)]
mod tests {
    use crate::test_support::place_in_lib_rs;

    /// A state file set aside before this misses the security log, so `lib.rs` connects it ahead of
    /// anything that reads one.
    #[test]
    fn the_app_listens_before_anything_can_recover() {
        let listening = place_in_lib_rs("state_recovery::install()");
        assert!(place_in_lib_rs("crash_reporter::install_panic_hook()") < listening);
        assert!(listening < place_in_lib_rs("cmdr_fs::open_file_limit::raise()"));
        assert!(listening < place_in_lib_rs("tauri_builder::configure("));
    }
}
