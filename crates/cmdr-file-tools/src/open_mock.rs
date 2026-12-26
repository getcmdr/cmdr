//! In-process record of external-open requests for the `playwright-e2e` build.
//!
//! Every action that hands a path to another app records here instead of
//! launching it: `open_path` (`file_system/default_app.rs`), `view_in_app`
//! (`file_system/view_in_app.rs`), `open_in_editor`
//! (`file_system/text_editor/` on macOS, the command's own arm elsewhere), and
//! "open terminal here" (`file_system/terminal/`). The suite creates files and
//! opens them, and it has no way to close a TextEdit or terminal window, so real
//! launches would pile up unbounded across runs.
//!
//! Mirrors the clipboard mock (`crate::clipboard`): compiled only under the
//! feature, so prod and dev binaries never link it, and it never touches the OS.
//! Specs read it back through the `e2e_opened_paths` command.

use std::sync::{LazyLock, Mutex};

use cmdr_fs::ignore_poison::IgnorePoison;

/// The text each action would hand the other app, as it handed it over: a pane's app path for
/// `open_path` and a reveal, the native spelling for the editor and terminal. Never read as a
/// path here, so no crossing.
static OPENED: LazyLock<Mutex<Vec<String>>> = LazyLock::new(|| Mutex::new(Vec::new()));

/// Records an open request without launching anything.
pub fn record(path: String) {
    log::info!(
        target: "file_actions",
        "[mock] external open recorded (not launched): {path}",
        path = cmdr_fs::log_private::LogPrivate::path(&path)
    );
    OPENED.lock_ignore_poison().push(path);
}

/// Returns the paths opened so far, oldest first.
pub fn snapshot() -> Vec<String> {
    OPENED.lock_ignore_poison().clone()
}

/// Clears the recorded open requests (per-test reset).
pub fn clear() {
    OPENED.lock_ignore_poison().clear();
}
