//! What a launch of Cmdr asks for, read off its command line.
//!
//! Pure, so every host tests it. The writers of these command lines are ours: on Windows the NSIS
//! installer's keys (`windows/installer-hooks.nsh`), the MSIX manifest, Explorer's handler, and the
//! jump list; on Linux the desktop entry (`linux/cmdr.desktop.hbs`). Anything else on the line,
//! Tauri's or a person's, reads as a plain launch.
//!
//! ❗ One of them carries text a web page chose: the link after [`LINK_FLAG`]. See
//! [`request_from_args`].

use std::ffi::OsString;

use cmdr_cli::launch_mode::{BACKGROUND_ARG, LINK_FLAG};
use serde::{Deserialize, Serialize};

use crate::settings_link::parse::MAX_LINK_BYTES;
pub(crate) use crate::shell_open::restart_args::{OPEN_FLAG, TASK_FLAG};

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
    /// A `cmdr://` link the OS handed over, raw. ❗ Hostile until
    /// `crate::settings_link::open_settings_link` has judged it, and ❌ never logged.
    Link { link: String },
    /// A launch that wants no window (`--background`): with a Cmdr running, there's nothing to do.
    Background,
    /// A plain launch (Start menu, a pinned button): bring the running Cmdr forward.
    Raise,
}

impl ShellRequest {
    /// The nearest thing to ask of a running Cmdr that refused this request, because it's older
    /// than the request's kind: for a link, Settings itself, where a link this build can't place
    /// lands too. `None` when there's nothing nearer.
    pub(crate) fn for_an_older_cmdr(&self) -> Option<Self> {
        match self {
            Self::Link { .. } => Some(Self::Task {
                task: JumpTask::Settings,
            }),
            Self::Open { .. } | Self::Task { .. } | Self::Background | Self::Raise => None,
        }
    }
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
}

/// Reads a launch's arguments (`std::env::args_os()`, program name first).
///
/// ❗ [`LINK_FLAG`] ends the reading: whatever follows is the link's text, down to the last
/// argument. Windows pastes a link into `"%1"` as is, so a `"` in it ends the argument early and
/// the rest of the link lands on the line as arguments of its own. Read as flags, they'd let a web
/// page open a path or run a task.
///
/// ❗ A new flag also needs its answer in `crate::shell_open::restart_args`: does a restart repeat it?
///
/// A link wins over everything before it, paths over a task, a task over a windowless launch, that
/// over a plain one. A flag with no value, an unknown task, and a value that isn't Unicode are
/// skipped: whatever is left still does what it can.
pub(crate) fn request_from_args(args: impl IntoIterator<Item = OsString>) -> ShellRequest {
    let mut args = args.into_iter().skip(1);
    let mut paths = Vec::new();
    let mut task = None;
    let mut background = false;
    while let Some(arg) = args.next() {
        if arg == LINK_FLAG {
            // A Linux launcher drops `%u` when there's no link, so a flag alone is a plain launch.
            if let Some(link) = link_text(args.by_ref()) {
                return ShellRequest::Link { link };
            }
        } else if arg == OPEN_FLAG {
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
        } else if arg == BACKGROUND_ARG {
            background = true;
        }
    }
    match (paths.is_empty(), task) {
        (false, _) => ShellRequest::Open { paths },
        (true, Some(task)) => ShellRequest::Task { task },
        (true, None) if background => ShellRequest::Background,
        (true, None) => ShellRequest::Raise,
    }
}

/// Everything after [`LINK_FLAG`], as one text for the link parser to judge. A link whose quote
/// split it is put back together, so the parser sees all of it and refuses it, where its first
/// piece alone could pass.
///
/// Cut a little past the parser's own limit, which still refuses it: an endless link must not
/// outgrow the message that carries it to the running Cmdr.
fn link_text(rest: impl Iterator<Item = OsString>) -> Option<String> {
    let pieces: Vec<String> = rest.map(|piece| piece.to_string_lossy().into_owned()).collect();
    let mut text = pieces.join(" ");
    text.truncate(text.ceil_char_boundary(MAX_LINK_BYTES + 1));
    (!text.is_empty()).then_some(text)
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

#[cfg(test)]
#[path = "request_tests.rs"]
pub(super) mod tests;
