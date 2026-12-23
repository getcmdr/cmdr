//! The frontend's startup registration of its soft dialogs. A command of its own because it reaches
//! past `ui_state`: what a reloaded window left behind is cleared in `tools` too.

use tauri::{AppHandle, Manager};

use crate::ui_state::SoftDialogTracker;
use crate::ui_state::dialog_state::KnownDialog;

/// Tauri command: frontend registers all known soft dialog types at startup.
#[tauri::command]
#[specta::specta]
pub fn register_known_dialogs(app: AppHandle, dialogs: Vec<KnownDialog>) {
    if let Some(tracker) = app.try_state::<SoftDialogTracker>() {
        // Startup means nothing is on screen yet. Clearing here is what stops a
        // reloaded webview's orphaned entry from blocking file operations forever.
        tracker.forget_open();
        tracker.register_known(dialogs);
    }
    // The archive-password mirror is the same shape of orphan: a reload never
    // fires the dismiss half, and a stale prompt would let `unlock`
    // answer a question nobody is asking.
    if let Some(store) = app.try_state::<crate::ui_state::ArchivePasswordPromptStore>() {
        store.clear();
    }
    // The question that window showed can't be answered now, and its wait would otherwise run out
    // the whole expiry.
    crate::tools::ask::window_reloaded(&app);
}
