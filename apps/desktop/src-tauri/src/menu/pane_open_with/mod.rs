//! The pane's "Open with" menu (#2019, ⌃O): the apps it lists and what a pick does. The remembered
//! apps and their letters are `file_system::send_to`'s; a pick goes through the right-click menu's
//! `menu::open_with::launch_with`, so archive copies, refusals, and what's remembered are the same.
//! macOS only: elsewhere it lists nothing and opens nothing (`platform/none.rs`).

use cmdr_listing::ListingId;
use serde::Serialize;
use tauri::AppHandle;

use crate::file_system::open_rules::rules::same_app;
use crate::file_system::open_rules::{OpenRuleAppChoice, RuleApp};
use crate::file_system::send_to::SendToList;
use crate::file_system::tool_wiring::send_to::list_for_menu;

pub(crate) mod platform;

#[cfg(test)]
mod pane_open_with_test;

/// What the menu lists for some rows.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OpenWithMenuApps {
    /// The remembered apps, most recently used first, a gone one included.
    pub remembered: SendToList,
    /// The other apps the OS offers for every one of the rows, its default first. Empty when it
    /// didn't answer in time.
    pub suggested: Vec<OpenRuleAppChoice>,
    /// Whether a row is a folder, a package counting as a file. `None` when the OS didn't say in time.
    pub hold_a_folder: Option<bool>,
}

/// The rows a pick opens, as the pane had them when the menu went up.
#[derive(Debug, Clone)]
#[allow(dead_code, reason = "only macOS has this menu, so the others never read them")]
pub(crate) struct OpenWithRows {
    /// The rows' paths, as the pane spells them.
    pub paths: Vec<String>,
    /// The pane's listing, which names the volume and each row's kind. `None` over search results.
    pub listing_id: Option<ListingId>,
    /// Whether a row is a folder, for what "Send to" remembers and the "Other…" panel's words.
    pub hold_a_folder: bool,
}

/// How a pick went.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
#[allow(
    dead_code,
    reason = "only macOS has this menu, so the others never make most of them"
)]
pub enum OpenWithOutcome {
    /// The app has the files, or gets a copy as soon as it's made.
    Opened,
    /// The app is gone, so nothing opened.
    NotInstalled,
    /// Finding the app took too long (one on a disk that isn't answering), so nothing opened.
    NotCheckedInTime,
    /// A row is a folder in an archive, a repo's history, or a backup, which no app can read.
    FolderOnlyCmdrReads,
    /// "Other…" was closed without a pick.
    Cancelled,
    /// Nothing opened, and an event already told the main window why.
    NotOpened,
}

/// What the OS answered about the rows.
pub(crate) struct Offered {
    pub(crate) choices: Vec<OpenRuleAppChoice>,
    pub(crate) hold_a_folder: bool,
}

/// The apps in `offered` that aren't already among `remembered`, in their order, each once: the
/// OS lists every installed copy of an app, and a pick can't tell two apart.
fn not_remembered(offered: Vec<OpenRuleAppChoice>, remembered: &SendToList) -> Vec<OpenRuleAppChoice> {
    let mut kept: Vec<OpenRuleAppChoice> = Vec::new();
    for choice in offered {
        let listed = remembered.apps.iter().map(|view| &view.app);
        if !listed
            .chain(kept.iter().map(|other| &other.app))
            .any(|app| same_app(app, &choice.app))
        {
            kept.push(choice);
        }
    }
    kept
}

/// The menu's apps for `rows`.
pub(crate) async fn apps(app: &AppHandle, rows: Vec<String>) -> OpenWithMenuApps {
    let (remembered, offered) = tokio::join!(list_for_menu(app), platform::offered(rows));
    OpenWithMenuApps {
        hold_a_folder: offered.as_ref().map(|answer| answer.hold_a_folder),
        suggested: offered.map_or_else(Vec::new, |answer| not_remembered(answer.choices, &remembered)),
        remembered,
    }
}

/// Opens `rows` with `picked`, wherever that app is now.
pub(crate) async fn open_with(app: &AppHandle, picked: RuleApp, rows: OpenWithRows) -> OpenWithOutcome {
    platform::open_with(app, picked, rows).await
}

/// Opens `rows` with an app the person picks in a panel.
pub(crate) async fn open_with_other(app: &AppHandle, rows: OpenWithRows) -> OpenWithOutcome {
    platform::open_with_other(app, rows).await
}
