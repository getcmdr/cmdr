//! "Open with"'s remembered "Send to" apps, for Settings and the pane's own "Open with" menu
//! (#2019): pass-throughs to `file_system::tool_wiring::send_to`, over `file_system::send_to`'s list
//! rules, file, and lookups, and to `tool_wiring::open_with_menu` for that menu's apps and picks. A
//! change answers the list after and broadcasts `send-to-changed`. Registered on every OS; only
//! macOS's menus ever remember an app, and `openWithRules` hides the surfaces elsewhere.

use cmdr_listing::ListingId;
use tauri::AppHandle;

use crate::file_system::open_rules::RuleApp;
use crate::file_system::send_to::list::{remove, set_letter};
use crate::file_system::send_to::{SendToList, SendToRefusal};
use crate::file_system::tool_wiring::send_to as wiring;
use crate::menu::pane_open_with::{self, OpenWithMenuApps, OpenWithOutcome};

/// The rows a pick opens, as the pane had them when the menu went up.
#[derive(Debug, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OpenWithMenuRows {
    /// The rows' paths, as the pane spells them.
    pub paths: Vec<String>,
    /// The pane's listing, or `null` over search results, which have none.
    pub listing_id: Option<String>,
    /// Whether a row is a folder.
    pub hold_a_folder: bool,
}

impl OpenWithMenuRows {
    fn into_rows(self) -> pane_open_with::OpenWithRows {
        pane_open_with::OpenWithRows {
            paths: self.paths,
            listing_id: self.listing_id.map(ListingId::from_wire),
            hold_a_folder: self.hold_a_folder,
        }
    }
}

/// Every remembered app, most recently used first, with where each is now, and the list's
/// revision.
#[tauri::command]
#[specta::specta]
pub async fn send_to_list(app: AppHandle) -> SendToList {
    wiring::list(&app).await
}

/// Forgets `app` (matched by bundle id, else path, like every app in the list). Answers the
/// list after; an app no longer listed is `NotListed`, and nothing changes.
#[tauri::command]
#[specta::specta]
pub async fn send_to_remove(app: AppHandle, remembered: RuleApp) -> Result<SendToList, SendToRefusal> {
    wiring::change(&app, "a remove", |apps| remove(apps, &remembered)).await
}

/// Gives `picked` the key `letter` (A–Z) in the pane's "Open with" menu, or clears it with `null`. An
/// app that isn't remembered yet joins at the end, and a letter another app has moves. Answers the
/// list after.
#[tauri::command]
#[specta::specta]
pub async fn send_to_set_letter(
    app: AppHandle,
    picked: RuleApp,
    letter: Option<String>,
) -> Result<SendToList, SendToRefusal> {
    wiring::change(&app, "a letter", |apps| set_letter(apps, picked, letter.as_deref())).await
}

/// The apps the pane's "Open with" menu lists for the rows at `paths`.
#[tauri::command]
#[specta::specta]
pub async fn open_with_menu_apps(app: AppHandle, paths: Vec<String>) -> OpenWithMenuApps {
    pane_open_with::apps(&app, paths).await
}

/// Opens `rows` with `picked`, found again first: one that's gone opens nothing.
#[tauri::command]
#[specta::specta]
pub async fn open_with_menu_pick(app: AppHandle, picked: RuleApp, rows: OpenWithMenuRows) -> OpenWithOutcome {
    pane_open_with::open_with(&app, picked, rows.into_rows()).await
}

/// Opens `rows` with an app the person picks in macOS's panel ("Other…").
#[tauri::command]
#[specta::specta]
pub async fn open_with_menu_pick_other(app: AppHandle, rows: OpenWithMenuRows) -> OpenWithOutcome {
    pane_open_with::open_with_other(&app, rows.into_rows()).await
}
