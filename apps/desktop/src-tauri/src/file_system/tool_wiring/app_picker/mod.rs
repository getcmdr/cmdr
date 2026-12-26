//! The panel a person picks an app in: "Open with"'s "Other…", and the rule editor's "Choose an app…".

mod platform;

/// Shows the "Choose an app" open panel and answers the pick, or `None` for a cancel. Blocking
/// until the person chooses: call it off the main thread, since the panel runs on it.
pub(crate) use platform::pick_rule_app;
#[cfg(target_os = "macos")]
pub(crate) use platform::{OpenPanelFor, pick_app_via_open_panel};
