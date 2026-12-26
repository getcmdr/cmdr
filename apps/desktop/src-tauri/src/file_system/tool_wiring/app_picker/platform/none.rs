//! No panel of Cmdr's own here.

use crate::file_system::open_rules::RuleApp;

/// No rules here, so no panel.
pub(crate) fn pick_rule_app(_app: &tauri::AppHandle) -> Option<RuleApp> {
    None
}
