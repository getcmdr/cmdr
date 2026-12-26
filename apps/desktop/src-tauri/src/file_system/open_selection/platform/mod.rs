//! Each OS's half of opening a selection: the app a file opens in by default, whether it runs,
//! and handing an app its files.
//!
//! - macOS: LaunchServices' app for the file itself (a "Always open with" set in Get Info counts),
//!   and `open -a <app> <files…>`.
//! - Windows: the type's default Shell handler, handed one data object with every file, as "Open
//!   with" hands them over. How many files one start takes is the app's own registration, as in
//!   File Explorer.
//! - Linux: `xdg-open` takes one file, so the app's own desktop entry is started with all of them;
//!   an entry that takes one file is started once per file, as the spec has it.

use std::path::{Path, PathBuf};

use super::plan::{AtPath, Desktop, Launch};
use crate::file_system::default_app::OpenPathError;
use crate::file_system::from_app::SentPaths;
use crate::file_system::open_rules::{RuleOpen, RuleRole, host::rule_open_for};

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "windows", path = "windows.rs")]
mod imp;

#[cfg(any(target_os = "windows", test))]
mod windows_programs;

/// Enter's own open (`default_app.rs`) reads a path and the Shell's answer the way a selection does.
#[cfg(all(target_os = "windows", not(feature = "playwright-e2e")))]
pub(in crate::file_system) use imp::{open_answer, shell_paths_of};

/// Runs `ask` with this OS's [`Desktop`], on the thread and stack its lookups need, and waits for
/// it. `None` when that thread couldn't run. Blocking: call it off the async workers.
pub(super) fn with_desktop<T: Send + 'static>(
    sent: SentPaths,
    ask: impl FnOnce(&dyn Desktop) -> T + Send + 'static,
) -> Option<T> {
    imp::with_desktop(sent, ask)
}

/// Starts one group: `files` are path texts, in the pane's order.
pub(super) async fn launch(launch: Launch, files: Vec<String>, sent: SentPaths) -> Result<(), OpenPathError> {
    #[cfg(feature = "playwright-e2e")]
    {
        let _ = (launch, sent);
        for file in files {
            crate::open_mock::record(file);
        }
        Ok(())
    }
    #[cfg(not(feature = "playwright-e2e"))]
    match launch {
        Launch::Together { app } => imp::launch_together(app, files, sent).await,
        Launch::Alone => {
            for file in files {
                crate::file_system::default_app::launch_alone(file, sent).await?;
            }
            Ok(())
        }
    }
}

/// What's at `path`: a `stat`, following a link to what it names.
fn stat(path: &Path) -> AtPath {
    match std::fs::metadata(path) {
        Ok(meta) if meta.is_file() => AtPath::File,
        Ok(_) => AtPath::Other,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => AtPath::Nothing,
        // Not allowed to look, or a share that says something else: the app's to say.
        Err(_) => AtPath::File,
    }
}

/// Where the symbolic link at `path` ends, `None` for anything that's no link.
fn symlink_target(path: &Path) -> Option<PathBuf> {
    std::fs::symlink_metadata(path).ok()?.is_symlink().then_some(())?;
    std::fs::canonicalize(path).ok()
}

fn rule(path_text: &str) -> RuleOpen {
    rule_open_for(path_text, RuleRole::Open)
}
