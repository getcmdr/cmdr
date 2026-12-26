//! The open rules in the running app: their file, the events a change leads to, and the app the
//! person picks. What a rule is and which app it names is `file_system::open_rules`'.

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Runtime};
use tauri_specta::Event as _;

use super::{app_picker, state_files};
use crate::file_system::open_rules::{OPEN_RULES, OpenRule, OpenRuleRefusal, OpenRuleView, RuleApp, host, store};

const LOG_TARGET: &str = "open_rules";

/// `open-rules-changed`: the rules changed (Settings, the "Cmdr rule for .ext files" menu), so every
/// window showing them reads this list.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
pub struct OpenRulesChanged {
    /// Every rule, in list order, as `open_rules_list` answers it.
    pub rules: Vec<OpenRuleView>,
}

/// `open-rule-set-by-menu`: the context menu's "Cmdr rule for .ext files" (or its "Stop") just
/// changed a rule, so the main window says so in a toast with a way to Settings.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
pub struct OpenRuleSetByMenu {
    /// Lowercase, no dot.
    pub extension: String,
    /// The app now always opening it, or `None` when the rule's Open app was removed.
    pub app_name: Option<String>,
}

/// Points the rules at the app data dir's file. Call once at startup; reads nothing.
pub(crate) fn attach<R: Runtime>(app: &AppHandle<R>) {
    match crate::config::resolved_app_data_dir(app) {
        Ok(dir) => OPEN_RULES.attach_at(dir.join(store::FILENAME), state_files::OPEN_RULES),
        Err(e) => log::warn!(target: LOG_TARGET, "No app data dir for the open rules, so they live in memory: {e}"),
    }
}

/// Changes the rules as one step (with `rules.rs`' functions), saves them, and when they changed,
/// tells every window (`open-rules-changed`). Answers the list after. Settings' commands and the
/// "Cmdr rule for .ext files" menu both come through here.
pub(crate) async fn change<R: Runtime>(
    app: &AppHandle<R>,
    op: &str,
    change: impl FnOnce(&mut Vec<OpenRule>) -> Result<(), OpenRuleRefusal>,
) -> Result<Vec<OpenRuleView>, OpenRuleRefusal> {
    host::change(op, change, |views| {
        if let Err(e) = (OpenRulesChanged { rules: views.to_vec() }).emit(app) {
            log::warn!(target: LOG_TARGET, "Couldn't announce the open rules after {op}: {e}");
        }
    })
    .await
}

/// The "Choose an app" open panel, as a rule app, or `None` for a cancel. No deadline: the person
/// is choosing.
pub(crate) async fn pick_app(app: AppHandle) -> Option<RuleApp> {
    tauri::async_runtime::spawn_blocking(move || app_picker::pick_rule_app(&app))
        .await
        .unwrap_or_else(|e| {
            log::warn!(target: LOG_TARGET, "The open panel's pick didn't come back: {e}");
            None
        })
}
