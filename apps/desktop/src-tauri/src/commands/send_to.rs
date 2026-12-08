//! "Open with"'s remembered "Send to" apps, for Settings: pass-throughs to
//! `file_system::send_to::host`, which owns the list rules, the file, and the lookups. A change
//! answers the list after and broadcasts `send-to-changed`. Registered on every OS; only macOS's
//! menu ever remembers an app, and `openWithRules` hides the Settings card elsewhere.

use tauri::AppHandle;

use crate::file_system::open_rules::RuleApp;
use crate::file_system::send_to::list::remove;
use crate::file_system::send_to::{SendToList, SendToRefusal, host};

/// Every remembered app, most recently used first, with where each is now, and the list's
/// revision.
#[tauri::command]
#[specta::specta]
pub async fn send_to_list() -> SendToList {
    host::list().await
}

/// Forgets `app` (matched by bundle id, else path, like every app in the list). Answers the
/// list after; an app no longer listed is `NotListed`, and nothing changes.
#[tauri::command]
#[specta::specta]
pub async fn send_to_remove(app: AppHandle, remembered: RuleApp) -> Result<SendToList, SendToRefusal> {
    host::change(&app, "a remove", |apps| remove(apps, &remembered)).await
}
