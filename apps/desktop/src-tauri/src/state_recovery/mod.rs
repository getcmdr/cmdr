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
    StateFile, StateRead, StateRecovery, StateWriteError, person_list, read_state_file, set_aside, take_queued,
    unsaved, write_state_file,
};
pub use plugin_stores::{license_file_recovered, recover_plugin_stores, settings_for_consent};

const LOG_TARGET: &str = "state_recovery";

/// Removes the temp file a killed write of `path` left, so it can't shadow a later one.
pub(crate) fn remove_leftover_temp(path: &std::path::Path) {
    let tmp = path.with_extension("json.tmp");
    if tmp.exists() {
        let _ = std::fs::remove_file(&tmp);
    }
}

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
        recovery_queued: || nudge(StateRecoveryQueued, "A recovery notice"),
        unsaved_lists_changed: || nudge(UnsavedListsChanged, "An unsaved-list notice"),
        report_bug,
    });
}

/// [`log_error!`](crate::log_error), for a bug the crate found.
fn report_bug(template: &'static str, message: &str) {
    crate::logging::report_error(
        LOG_TARGET,
        crate::logging::LogSite {
            module: module_path!(),
            line: line!(),
            signature: crate::logging::ErrorSignature::of_template(LOG_TARGET, template),
        },
        message,
        crate::logging::CallStack::capture(),
    );
}

/// Sends `event` to the windows, once there's an app to send it through.
fn nudge<E: Event + Serialize + Clone>(event: E, what: &str) {
    #[cfg(test)]
    crate::test_support::note_effect(E::NAME);
    if let Some(app) = APP.get()
        && let Err(e) = event.emit(app)
    {
        log::warn!(target: LOG_TARGET, "{what} didn't reach the windows: {e}");
    }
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
    use serde::Serializer;

    use super::person_list::{PersonEntry, PersonList};
    use super::unsaved::{SavedList, save_list};
    use super::*;
    use crate::test_support::{CapturedLog, EFFECT, TestDir, capture_logs, place_in_lib_rs};

    /// A list of one entry, or one no serializer takes.
    enum List {
        Good,
        Unserializable,
    }

    impl Serialize for List {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            match self {
                Self::Good => serializer.serialize_str("test_entry_1"),
                Self::Unserializable => Err(serde::ser::Error::custom("no such luck")),
            }
        }
    }

    impl<'de> serde::Deserialize<'de> for List {
        fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            String::deserialize(deserializer).map(|_| Self::Good)
        }
    }

    impl PersonList for List {
        const ORDERED: bool = true;

        fn person_entries(&self) -> Vec<PersonEntry> {
            vec![PersonEntry {
                id: "test_entry_1".to_string(),
                label: None,
                set: serde_json::Value::Null,
            }]
        }
    }

    /// The names of the events sent, in order.
    fn nudges(logs: &[CapturedLog]) -> Vec<&str> {
        let sent = logs.iter().filter(|line| line.target == EFFECT);
        sent.map(|line| line.message.as_str()).collect()
    }

    /// ❗ Each of these can go missing, or go to the other's listener, with nothing else noticing: the
    /// window would only hear at its next start.
    #[test]
    fn each_piece_of_news_reaches_its_own_listener() {
        install();
        let events = security_log::testing::capture_events();
        let dir = TestDir::new("state_recovery_hooks");
        let broken = dir.join("favorites.json");
        std::fs::write(&broken, b"garbage").expect("write");

        let (_, logs) = capture_logs(|| set_aside(&broken, StateFile::Favorites));
        assert_eq!(nudges(&logs), ["state-recovery-queued"]);
        let file = StateFile::Favorites;
        assert_eq!(events.events(), [SecurityEvent::StateFileRecovered { file }]);
        assert_eq!(take_queued().len(), 1);

        // A folder where the temp file goes keeps the save from landing.
        let list = dir.join("list.json");
        std::fs::create_dir(list.with_extension("json.tmp")).expect("block the save");
        let (saved, logs) = capture_logs(|| save_list(&list, SavedList::Favorites, &List::Good));
        saved.expect_err("blocked");
        assert_eq!(nudges(&logs), ["unsaved-lists-changed"]);
        assert_eq!(events.events().len(), 1, "an unsaved list is no recovery");
    }

    #[test]
    fn a_list_that_wont_serialize_is_logged_as_an_error() {
        install();
        let dir = TestDir::new("state_recovery_bug");
        let list = dir.join("list.json");
        let (saved, logs) = capture_logs(|| save_list(&list, SavedList::Favorites, &List::Unserializable));
        saved.expect_err("not serializable");
        let logged = logs
            .iter()
            .find(|line| line.level == log::Level::Error)
            .expect("an error line");
        assert_eq!(logged.target, LOG_TARGET);
        assert_eq!(logged.message, "Couldn't serialize the Favorites list: no such luck");
        let template = "Couldn't serialize the {list:?} list: {e}";
        let kind = crate::logging::ErrorSignature::of_template(LOG_TARGET, template).expect("a kind");
        let backtrace = &logs.last().expect("a backtrace line").message;
        assert!(
            backtrace.contains(&format!("({kind})")),
            "the crate's own words name it: {backtrace}"
        );
    }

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
