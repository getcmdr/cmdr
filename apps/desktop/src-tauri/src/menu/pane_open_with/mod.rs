//! The pane's "Open with" menu (#2019, ⌃O): the apps it lists and what a pick does. The remembered
//! apps and their letters are `file_system::send_to`'s; a pick goes through the right-click menu's
//! `menu::open_with::launch_with`, so archive copies, refusals, and what's remembered are the same.
//! macOS only: elsewhere it lists nothing and opens nothing (`platform/none.rs`).

use cmdr_listing::{ListingId, Listings};
use serde::Serialize;
use tauri::AppHandle;

use crate::file_system::open_rules::rules::same_app;
use crate::file_system::open_rules::{OpenRuleAppChoice, RuleApp};

pub(crate) mod platform;

#[cfg(test)]
mod pane_open_with_test;

/// What macOS answers about some rows. The remembered apps come on their own, since this can take a
/// while on a slow disk.
#[derive(Debug, Clone, Default, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OpenWithMenuApps {
    /// The apps the OS offers for every one of the rows, its default first, remembered ones
    /// included. Empty when it didn't answer in time.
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
    /// A row is a folder that no other app can be handed: in an archive, a repo's history, a
    /// backup, or on a server.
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

/// `offered` in its order, each app once: the OS lists every installed copy of an app, and a pick
/// can't tell two apart.
fn each_once(offered: Vec<OpenRuleAppChoice>) -> Vec<OpenRuleAppChoice> {
    let mut kept: Vec<OpenRuleAppChoice> = Vec::new();
    for choice in offered {
        if !kept.iter().any(|other| same_app(&other.app, &choice.app)) {
            kept.push(choice);
        }
    }
    kept
}

/// The OS's apps for `rows`.
pub(crate) async fn apps(app: &AppHandle, listings: &Listings, rows: OpenWithRows) -> OpenWithMenuApps {
    platform::offered(app, listings, rows)
        .await
        .map_or_else(OpenWithMenuApps::default, |answer| OpenWithMenuApps {
            suggested: each_once(answer.choices),
            hold_a_folder: Some(answer.hold_a_folder),
        })
}

/// Opens `rows` with `picked`, wherever that app is now.
pub(crate) async fn open_with(
    app: &AppHandle,
    listings: &Listings,
    picked: RuleApp,
    rows: OpenWithRows,
) -> OpenWithOutcome {
    platform::open_with(app, listings, picked, rows).await
}

/// Opens `rows` with an app the person picks in a panel.
pub(crate) async fn open_with_other(app: &AppHandle, listings: &Listings, rows: OpenWithRows) -> OpenWithOutcome {
    platform::open_with_other(app, listings, rows).await
}
