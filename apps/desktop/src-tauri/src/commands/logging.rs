use serde::Deserialize;

use crate::logging::{self, ErrorSignature, LogSite};

#[tauri::command]
#[specta::specta]
pub fn get_debug_log_path() -> Option<String> {
    logging::debug_log_path().map(|path| path.to_string_lossy().into_owned())
}

#[derive(Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    Debug,
    Info,
    Warn,
    Warning,
    Error,
}

#[derive(Deserialize, specta::Type)]
pub struct FrontendLogEntry {
    pub level: LogLevel,
    pub category: String,
    pub message: String,
    /// An error's message as the code wrote it, where the logger was handed one: `None` below error level.
    /// ❗ It may hold a value all the same, so it's for [`ErrorSignature::of_frontend`] only: ❌ never log it.
    pub template: Option<String>,
}

/// Receives batched log entries from the frontend and re-emits them through the Rust `log` facade.
/// This ensures frontend logs appear in the terminal and log file alongside Rust logs.
#[tauri::command]
#[specta::specta]
pub fn batch_fe_logs(entries: Vec<FrontendLogEntry>) {
    for entry in &entries {
        let target = format!("FE:{}", entry.category);
        match entry.level {
            LogLevel::Debug => log::debug!(target: &target, "{}", entry.message), // allowed-log-private: the FE bridge marked its values
            LogLevel::Info => log::info!(target: &target, "{}", entry.message), // allowed-log-private: the FE bridge marked its values
            LogLevel::Warn | LogLevel::Warning => log::warn!(target: &target, "{}", entry.message), // allowed-log-private: the FE bridge marked its values
            LogLevel::Error => report_fe_error(&target, entry),
        }
    }
}

/// [`log_error!`](crate::log_error), for a frontend line.
fn report_fe_error(target: &str, entry: &FrontendLogEntry) {
    let template = entry.template.as_deref();
    logging::report_error(
        target,
        LogSite {
            module: module_path!(),
            line: line!(),
            signature: template.and_then(|template| ErrorSignature::of_frontend(&entry.category, template)),
        },
        &entry.message,
        logging::CallStack::capture(),
    );
}

#[cfg(test)]
mod tests {
    //! Tests for the frontend log bridge path.
    //!
    //! Locked behind `auto_dispatcher::TEST_LOCK` because the dispatcher keeps state
    //! in statics, so running these alongside any other test that drives it would race
    //! on the shared `STATE` and `ENABLED` flag.
    use super::*;
    use crate::error_reporter::auto_dispatcher::{
        TEST_LOCK, note_for_test, reset_for_test, set_enabled, signatures_for_test, snapshot_for_test,
    };

    /// Regression: a frontend log entry at `Error` level must trip the auto-dispatcher
    /// the same way a Rust-side `log_error!` would. Before the FE-bridge migration to
    /// `log_error!`, the bridge re-emitted via `log::error!` directly, so user-facing
    /// errors surfaced from Svelte never opened a Flow B debounce window.
    #[test]
    fn fe_error_entry_trips_auto_dispatcher() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset_for_test();
        set_enabled(true);

        batch_fe_logs(vec![FrontendLogEntry {
            level: LogLevel::Error,
            category: "viewer".to_string(),
            message: "synthetic FE bridge failure for the test".to_string(),
            template: None,
        }]);

        let note = note_for_test().expect("FE error entry should open a debounce window");
        assert!(
            note.contains("first: FE:viewer detail=\"synthetic FE bridge failure for the test\""),
            "the note should carry the FE: category and the entry's text: {note}"
        );

        reset_for_test();
    }

    /// ❗ A frontend message can arrive with its values already in it, so only words that stand in the
    /// frontend's source name a kind.
    #[test]
    fn a_frontend_error_is_signed_by_its_literal_and_never_by_a_rendered_message() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset_for_test();
        set_enabled(true);

        let entry = |template: Option<&str>| FrontendLogEntry {
            level: LogLevel::Error,
            category: "shortcuts".to_string(),
            message: "Failed to save shortcuts: /Users/test_user_1/x".to_string(),
            template: template.map(str::to_string),
        };
        batch_fe_logs(vec![
            entry(Some("Failed to save shortcuts: {error}")),
            entry(Some("Failed to save shortcuts: /Users/test_user_1/x")),
            entry(None),
        ]);

        let kinds = signatures_for_test().expect("a window");
        assert_eq!((kinds.entries.len(), kinds.unsigned), (1, 2));
        assert_eq!(kinds.entries[0].signature, "e_020f236e27");

        reset_for_test();
    }

    /// Non-error FE log levels must NOT touch the dispatcher: only `Error` reaches the
    /// `log_error!` arm of `batch_fe_logs`. Guards against a future regression where
    /// someone wires every level through the macro by accident.
    #[test]
    fn fe_non_error_entries_do_not_trip_auto_dispatcher() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset_for_test();
        set_enabled(true);

        batch_fe_logs(vec![
            FrontendLogEntry {
                level: LogLevel::Debug,
                category: "viewer".to_string(),
                message: "debug noise".to_string(),
                template: None,
            },
            FrontendLogEntry {
                level: LogLevel::Info,
                category: "viewer".to_string(),
                message: "info noise".to_string(),
                template: None,
            },
            FrontendLogEntry {
                level: LogLevel::Warn,
                category: "viewer".to_string(),
                message: "warn noise".to_string(),
                template: None,
            },
        ]);

        assert!(
            snapshot_for_test().is_none(),
            "non-error FE log levels must not open a debounce window",
        );

        reset_for_test();
    }
}

/// Changes the **stdout** log threshold at runtime (called when the
/// `developer.verboseLogging` setting is toggled).
///
/// Per-output filtering: this only affects the terminal/stderr chain. The file chain
/// stays at Debug regardless, so error report bundles always carry useful context.
#[tauri::command]
#[specta::specta]
pub fn set_log_level(level: String) {
    let filter = match level.as_str() {
        "debug" => log::LevelFilter::Debug,
        "info" => log::LevelFilter::Info,
        "warn" | "warning" => log::LevelFilter::Warn,
        "error" => log::LevelFilter::Error,
        "trace" => log::LevelFilter::Trace,
        _ => log::LevelFilter::Info,
    };
    logging::dispatch::set_stdout_threshold(filter);
    log::info!("Stdout log threshold set to {filter} (file target stays at Debug)");
}
