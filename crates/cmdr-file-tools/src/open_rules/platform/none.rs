//! Linux and Windows: no open rules (`openWithRules` is off), so no rule app is ever found and
//! none listed. Linux has no Open with to hang them on. TODO(#729, O4): Windows finds a rule app
//! through the Shell's handlers (`shell_handlers_windows::handlers`, as `open_with_windows.rs`
//! does) and lists them per extension, in a `windows.rs` of its own; the app's
//! `tool_wiring/app_picker` picks with "Choose another app".

use std::path::{Path, PathBuf};

use super::super::{OpenRuleAppChoice, RuleApp};

/// What the app answers here to `FromApp::offers_open_rules`, for this crate's own tests.
#[cfg(test)]
pub(crate) const OFFERED: bool = false;

/// [`super::find_app`].
pub fn find_app(_app: &RuleApp) -> Option<PathBuf> {
    None
}

/// [`super::app_icon`].
pub(crate) fn app_icon(_app_path: &Path) -> Option<String> {
    None
}

/// [`super::apps_generation`].
pub(crate) fn apps_generation() -> u64 {
    0
}

/// [`super::app_choices`].
pub(crate) fn app_choices(_extensions: &[String]) -> Vec<OpenRuleAppChoice> {
    Vec::new()
}
