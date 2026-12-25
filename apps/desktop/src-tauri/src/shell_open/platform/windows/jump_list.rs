//! The jump list on Cmdr's taskbar button, as data: a "Recent paths" category from the
//! Go to path dialog's recents (`crate::go_to_path::history`, the backend's one list of
//! places), plus the tasks. Pure, so every host tests it; the Windows half that hands it to
//! the shell is `super::platform`.
//!
//! Each item is a shell link back to `Cmdr.exe` with an argument line `super::request`
//! reads, so a click goes through the same door as "Open in Cmdr".

use cmdr_fs::app_path::{AppPathBuf, PathFlavor};

use super::request::{JumpTask, OPEN_FLAG, TASK_FLAG};

impl JumpTask {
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

/// The most recent paths the category lists. Windows shows 10 by default
/// (`ICustomDestinationList::BeginList`'s slot count) and the recents list keeps 10.
pub(crate) const MAX_RECENT_ITEMS: usize = 10;

/// One shell link in the jump list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct JumpItem {
    /// What the row reads.
    pub title: String,
    /// Its tooltip: the full path for a place, so two `src` rows tell apart.
    pub tooltip: String,
    /// The argument line `Cmdr.exe` gets.
    pub arguments: String,
}

/// The whole list, ready for the shell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct JumpList {
    /// The category's title.
    pub recent_title: String,
    pub recent: Vec<JumpItem>,
    pub tasks: Vec<JumpItem>,
}

/// Builds the list from the recents (app path text, newest first). `label` resolves a
/// catalog key (`crate::intl::menu_t`). A recent that isn't a local Windows path (a server
/// the app's own backend reaches, a phone) is left out: a shell link can't name it, and a
/// path the plain Win32 form would misname (`dup.`, `nul.txt`) is left out with it.
pub(crate) fn build(recents: &[String], label: &dyn Fn(&str) -> String) -> JumpList {
    let recent = recents
        .iter()
        .filter_map(|text| native_plain(text))
        .map(|native| JumpItem {
            title: title_of(&native),
            arguments: format!("{OPEN_FLAG} {}", quote_arg(&native)),
            tooltip: native,
        })
        .take(MAX_RECENT_ITEMS)
        .collect();
    let tasks = JumpTask::ALL
        .into_iter()
        .map(|task| {
            let title = label(task.label_key());
            JumpItem {
                tooltip: title.clone(),
                title,
                arguments: format!("{TASK_FLAG} {}", task.arg()),
            }
        })
        .collect();
    JumpList {
        recent_title: label(RECENT_TITLE_KEY),
        recent,
        tasks,
    }
}

/// The category title's catalog key.
pub(crate) const RECENT_TITLE_KEY: &str = "menu.jumpList.recentPaths";

/// Drops the items the person removed from the jump list (by their argument line).
///
/// ❗ Required, not polite: `AppendCategory` refuses the WHOLE category with
/// `E_ACCESSDENIED` when it holds an item the person removed since the last list.
pub(crate) fn without_removed(mut list: JumpList, removed_arguments: &[String]) -> JumpList {
    list.recent.retain(|item| !removed_arguments.contains(&item.arguments));
    list
}

/// The plain native spelling of an app path (`C:\Users\x`), or `None` when it has none.
fn native_plain(text: &str) -> Option<String> {
    let app = AppPathBuf::parse(text, PathFlavor::Windows).ok()?;
    let units = app.to_native_windows_plain().ok()?;
    String::from_utf16(&units).ok()
}

/// What a row reads: the last name, or the whole root (`C:\`, `\\server\share`).
fn title_of(native: &str) -> String {
    let trimmed = native.trim_end_matches('\\');
    let is_drive_root = trimmed.len() == 2 && trimmed.ends_with(':');
    let is_share_root = trimmed.starts_with(r"\\") && trimmed[2..].matches('\\').count() <= 1;
    if is_drive_root {
        return format!(r"{trimmed}\");
    }
    if is_share_root {
        return trimmed.to_string();
    }
    trimmed.rsplit('\\').next().unwrap_or(trimmed).to_string()
}

/// One argument, quoted the way the C runtime reads it back: no Windows path holds a `"`,
/// so only the backslashes before the closing quote need doubling (`"C:\\"` reads `C:\`).
fn quote_arg(value: &str) -> String {
    let trailing = value.len() - value.trim_end_matches('\\').len();
    format!("\"{value}{}\"", "\\".repeat(trailing))
}

#[cfg(test)]
#[path = "jump_list_tests.rs"]
mod tests;
