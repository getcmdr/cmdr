//! "Send to" in the running app: its file, and telling every window when the list changes. Which apps
//! it holds is `file_system::send_to`'s.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Runtime};
use tauri_specta::Event as _;

use super::state_files;
#[cfg(target_os = "macos")]
use crate::file_system::open_rules::RuleApp;
use crate::file_system::send_to::host::Tell;
use crate::file_system::send_to::{SEND_TO, SendToEntry, SendToList, SendToRefusal, host, store};

const LOG_TARGET: &str = "send_to";

/// `send-to-changed`: the list changed (a menu pick, a removal in Settings), so every window
/// showing it reads this one, unless it already has a later revision.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
pub struct SendToChanged {
    /// The list as of this change, as `send_to_list` answers it.
    pub list: SendToList,
}

/// Points the list at the app data dir's file. Call once at startup; reads nothing.
pub(crate) fn attach<R: Runtime>(app: &AppHandle<R>) {
    match crate::config::resolved_app_data_dir(app) {
        Ok(dir) => SEND_TO.attach_at(dir.join(store::FILENAME), state_files::SEND_TO),
        Err(e) => {
            log::warn!(target: LOG_TARGET, "No app data dir for the Send to apps, so they live in memory: {e}")
        }
    }
}

/// Tells every window the list, after the step it's handed.
fn windows_of<R: Runtime>(app: &AppHandle<R>) -> Tell {
    let app = app.clone();
    Arc::new(move |op, list| {
        if let Err(e) = (SendToChanged { list: list.clone() }).emit(&app) {
            log::warn!(target: LOG_TARGET, "Couldn't announce the Send to apps after {op}: {e}");
        }
    })
}

/// Every entry, most recently used first, with where each app is now.
pub(crate) async fn list<R: Runtime>(app: &AppHandle<R>) -> SendToList {
    host::list(windows_of(app)).await
}

/// Changes the list as one step (with `list.rs`' functions), saves it, and when it changed, tells
/// every window (`send-to-changed`). Answers the list after, with its revision.
pub(crate) async fn change<R: Runtime>(
    app: &AppHandle<R>,
    op: &str,
    change: impl FnOnce(&mut Vec<SendToEntry>) -> Result<(), SendToRefusal>,
) -> Result<SendToList, SendToRefusal> {
    host::change(windows_of(app), op, change).await
}

/// Notes `rule_app` as picked from the menu at `now` (Unix seconds, taken at the pick) and tells
/// every window. Blocking: for the menu's remember queue, which runs picks one at a time in the
/// order they were made.
#[cfg(target_os = "macos")]
pub(crate) fn note_used_blocking<R: Runtime>(app: &AppHandle<R>, rule_app: RuleApp, now: u64) {
    host::note_used_blocking(windows_of(app), rule_app, now);
}
