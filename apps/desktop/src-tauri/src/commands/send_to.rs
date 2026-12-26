//! "Open with"'s remembered "Send to" apps, for Settings: pass-throughs to
//! `file_system::tool_wiring::send_to`, over `file_system::send_to`'s list rules, file, and lookups. A change
//! answers the list after and broadcasts `send-to-changed`. Registered on every OS; only macOS's
//! menu ever remembers an app, and `openWithRules` hides the Settings card elsewhere.

use tauri::AppHandle;

use crate::file_system::open_rules::RuleApp;
use crate::file_system::send_to::list::remove;
use crate::file_system::send_to::{SendToList, SendToRefusal};
use crate::file_system::tool_wiring::send_to as wiring;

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
