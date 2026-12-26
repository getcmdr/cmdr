//! Cmdr's own "open with this app" rules, for Settings: pass-throughs to
//! `file_system::open_rules::host`, which owns the list rules, the file, and each OS's answers, and
//! `file_system::tool_wiring::open_rules`, which tells the windows.
//! Every change answers the list after and broadcasts `open-rules-changed`. Registered on every
//! OS; off macOS the seam finds and lists no apps, and `openWithRules` hides the surfaces.

use tauri::AppHandle;

use crate::file_system::open_rules::host;
use crate::file_system::open_rules::rules::{remove_rule, save_rule};
use crate::file_system::open_rules::{OpenRule, OpenRuleAppChoice, OpenRuleRefusal, OpenRuleView, RuleApp};
use crate::file_system::tool_wiring::open_rules as wiring;

/// Every rule, in list order, with where its app is now.
#[tauri::command]
#[specta::specta]
pub async fn open_rules_list() -> Vec<OpenRuleView> {
    host::list().await
}

/// Saves `rule` at the end (`index` `null`) or over the rule at `index`. Answers the list after.
#[tauri::command]
#[specta::specta]
pub async fn open_rules_save(
    app: AppHandle,
    index: Option<u32>,
    rule: OpenRule,
) -> Result<Vec<OpenRuleView>, OpenRuleRefusal> {
    wiring::change(&app, "a save", |rules| save_rule(rules, index, rule)).await
}

/// Removes the rule at `index`. Answers the list after.
#[tauri::command]
#[specta::specta]
pub async fn open_rules_remove(app: AppHandle, index: u32) -> Result<Vec<OpenRuleView>, OpenRuleRefusal> {
    wiring::change(&app, "a remove", |rules| remove_rule(rules, index)).await
}

/// The apps that open every one of `extensions`, by name, for the rule editor's chooser.
#[tauri::command]
#[specta::specta]
pub async fn open_rules_apps_for_extensions(extensions: Vec<String>) -> Vec<OpenRuleAppChoice> {
    host::apps_for_extensions(extensions).await
}

/// The "Choose an app" open panel, answered as a rule app, or `null` for a cancel.
#[tauri::command]
#[specta::specta]
pub async fn open_rules_pick_app(app: AppHandle) -> Option<RuleApp> {
    wiring::pick_app(app).await
}
