//! What a launch of `Cmdr.exe` asks for, read off its command line, and the paths it names
//! turned into what the reveal door takes.
//!
//! Pure, so every host tests it. The writers of these command lines are ours: the NSIS
//! installer's Explorer verbs (`windows/hooks.nsh`) and the jump list (`super::jump_list`).
//! Anything else on the line, Tauri's or a person's, reads as a plain launch.

use std::ffi::OsString;
use std::path::PathBuf;

use cmdr_fs::app_path::{AppPathBuf, PathFlavor};
use serde::{Deserialize, Serialize};

/// Show the path that follows. Repeatable.
pub(crate) const OPEN_FLAG: &str = "--open";

/// Run the jump-list task named next (`JumpTask::arg`).
pub(crate) const TASK_FLAG: &str = "--task";

/// The most paths one launch carries. Explorer starts one process per selected folder, so a
/// real launch has one; the cap only bounds a hand-made command line.
pub(crate) const MAX_PATHS: usize = 64;

/// What one launch asks the running Cmdr (or itself, on a cold launch) to do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum ShellRequest {
    /// Show these native paths: "Open in Cmdr" in Explorer, or a jump list's recent path.
    Open { paths: Vec<String> },
    /// Run a jump-list task.
    Task { task: JumpTask },
    /// A plain launch (Start menu, a pinned button): bring the running Cmdr forward.
    Raise,
}

/// A jump list's task: an existing app command, run in the main window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum JumpTask {
    Settings,
    LatestDownload,
}

impl JumpTask {
    /// Every task, in the order the jump list shows them.
    pub(crate) const ALL: [JumpTask; 2] = [JumpTask::LatestDownload, JumpTask::Settings];

    /// The command-line spelling after [`TASK_FLAG`].
    pub(crate) fn arg(self) -> &'static str {
        match self {
            Self::Settings => "settings",
            Self::LatestDownload => "latest-download",
        }
    }

    fn from_arg(arg: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|task| task.arg() == arg)
    }

    /// The command id the main window runs (`execute-command`, `cmdr_menu::ids`).
    pub(crate) fn command_id(self) -> &'static str {
        match self {
            Self::Settings => "app.settings",
            Self::LatestDownload => "downloads.goToLatest",
        }
    }

    /// The label, from the menu bar's own catalog key, so the task reads like the menu item.
    pub(crate) fn label_key(self) -> &'static str {
        match self {
            Self::Settings => "menu.app.settings",
            Self::LatestDownload => "menu.go.goToLatestDownload",
        }
    }
}

/// Reads a launch's arguments (`std::env::args_os()`, program name first).
///
/// Paths win over a task, a task over a plain launch. A flag with no value, an unknown task,
/// and a value that isn't Unicode are skipped: whatever is left still does what it can.
pub(crate) fn request_from_args(args: impl IntoIterator<Item = OsString>) -> ShellRequest {
    let mut args = args.into_iter().skip(1);
    let mut paths = Vec::new();
    let mut task = None;
    while let Some(arg) = args.next() {
        if arg == OPEN_FLAG {
            if let Some(path) = args.next().and_then(|value| value.into_string().ok()) {
                let path = repair_trailing_quote(path);
                if !path.is_empty() && paths.len() < MAX_PATHS {
                    paths.push(path);
                }
            }
        } else if arg == TASK_FLAG {
            task = args
                .next()
                .and_then(|value| value.to_str().and_then(JumpTask::from_arg))
                .or(task);
        }
    }
    match (paths.is_empty(), task) {
        (false, _) => ShellRequest::Open { paths },
        (true, Some(task)) => ShellRequest::Task { task },
        (true, None) => ShellRequest::Raise,
    }
}

/// Undoes the C runtime's reading of a quoted root.
///
/// ❗ Explorer fills `"%1"` / `"%V"` with a drive root as `"C:\"`, and the C runtime's rules
/// (which Rust's `args_os` follow) read `\"` as an escaped quote: the value arrives as `C:"`.
/// No Windows name holds a `"`, so a trailing one can only be that backslash.
fn repair_trailing_quote(mut value: String) -> String {
    if value.ends_with('"') {
        value.pop();
        value.push('\\');
    }
    value
}

/// The paths of an [`ShellRequest::Open`], as the reveal door takes them: native, as Explorer
/// handed them over (the door crosses each to an app path when it moves the pane). Only a path
/// that names a place as an app path would is kept: a relative or drive-relative one, or a
/// device namespace, is dropped, and the count dropped comes back for the log.
pub(crate) fn reveal_paths(native: &[String]) -> (Vec<PathBuf>, usize) {
    let mut refused = 0;
    let paths = native
        .iter()
        .filter_map(|native| {
            let units: Vec<u16> = native.encode_utf16().collect();
            if AppPathBuf::from_native_windows(&units, PathFlavor::Windows).is_ok() {
                Some(PathBuf::from(native))
            } else {
                refused += 1;
                None
            }
        })
        .collect();
    (paths, refused)
}

#[cfg(test)]
#[path = "request_tests.rs"]
mod tests;
