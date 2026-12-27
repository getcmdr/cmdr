//! macOS: "Send to" in "Open with" (#772). A click on a remembered app opens the rows with it
//! like any pick; a pick that launched and that `send_to::remember::should_remember` keeps goes
//! first in the list. The list itself is `crates/cmdr-file-tools/src/send_to/`.
//!
//! Remembering runs on one queue thread, in pick order, with the time taken at the pick: reading
//! the app's bundle is disk, and two quick picks must end with the second first.

use std::path::PathBuf;
use std::sync::LazyLock;
use std::sync::mpsc::{self, Sender};
use std::time::{SystemTime, UNIX_EPOCH};

use tauri::AppHandle;

use super::super::{Launch, launch_with};
use super::{OPEN_WITH_SEND_TO_ID_PREFIX, OpenWithTarget, PickedFrom};
use crate::file_system::open_rules::platform as rules_platform;
use crate::file_system::send_to::host::note_used_blocking;
use crate::file_system::send_to::remember::should_remember;
use crate::file_system::tool_wiring::send_to::windows_of;

const LOG_TARGET: &str = "send_to";

/// Runs a click on a remembered app (`open-with-send-to:<index>`) on the rows the menu went up
/// over, and answers whether `id` was one. Runs on the main thread, where muda delivers it.
pub(crate) fn handle_send_to_pick(app: &AppHandle<tauri::Wry>, id: &str) -> bool {
    use crate::ignore_poison::IgnorePoison;
    use tauri::Manager as _;

    let Some(index) = id.strip_prefix(OPEN_WITH_SEND_TO_ID_PREFIX) else {
        return false;
    };
    let menu_state = app.state::<crate::menu::MenuState<tauri::Wry>>();
    let ctx = menu_state.context.lock_ignore_poison();
    let app_path = index
        .parse::<usize>()
        .ok()
        .and_then(|index| ctx.macos.send_to_apps.get(index).cloned());
    let rows = ctx.paths.clone();
    let listing_id = ctx.listing_id.clone();
    drop(ctx);
    let Some(app_path) = app_path else {
        log::warn!(target: LOG_TARGET, "Open with: no remembered app for {id}");
        return true;
    };
    if rows.is_empty() {
        log::warn!(target: LOG_TARGET, "Open with: no rows for {id}");
        return true;
    }
    let target = OpenWithTarget::app(app_path);
    if launch_with(app, &rows, target.clone(), listing_id.as_ref()) != Launch::Not {
        remember_pick(app, &target, PickedFrom::SendTo);
    }
    true
}

/// Remembers the app a pick launched, when `should_remember` says so for the native menu's rows.
pub(crate) fn remember_pick(app: &AppHandle<tauri::Wry>, target: &OpenWithTarget, picked: PickedFrom) {
    use crate::ignore_poison::IgnorePoison;
    use tauri::Manager as _;

    let rows_hold_a_folder = app
        .state::<crate::menu::MenuState<tauri::Wry>>()
        .context
        .lock_ignore_poison()
        .macos
        .rows_hold_a_folder;
    remember_pick_for(app, target, picked, rows_hold_a_folder);
}

/// [`remember_pick`] for a menu that knows its own rows: the pane's "Open with" menu.
pub(crate) fn remember_pick_for(
    app: &AppHandle<tauri::Wry>,
    target: &OpenWithTarget,
    picked: PickedFrom,
    rows_hold_a_folder: bool,
) {
    let Some(app_path) = target.app_path().map(std::path::Path::to_path_buf) else {
        return;
    };
    if !should_remember(picked, rows_hold_a_folder) {
        return;
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let queued = QUEUE.as_ref().is_some_and(|queue| {
        queue
            .send(Remembering {
                app: app.clone(),
                app_path,
                now,
            })
            .is_ok()
    });
    if !queued {
        log::warn!(target: LOG_TARGET, "Send to: the remember queue isn't running, so the pick isn't remembered");
    }
}

/// One pick to remember: the app, and when it was picked (Unix seconds).
struct Remembering {
    app: AppHandle<tauri::Wry>,
    app_path: PathBuf,
    now: u64,
}

/// The remember queue: one thread, so picks are noted in the order they were made.
static QUEUE: LazyLock<Option<Sender<Remembering>>> = LazyLock::new(|| {
    let (tx, rx) = mpsc::channel::<Remembering>();
    let spawned = std::thread::Builder::new()
        .name("send_to_remember".into())
        // Reading a bundle is `NSBundle`, which a small stack can't always hold.
        .stack_size(8 * 1024 * 1024)
        .spawn(move || {
            for Remembering { app, app_path, now } in rx {
                note_used_blocking(windows_of(&app), rules_platform::rule_app_at(&app_path), now);
            }
        });
    match spawned {
        Ok(_) => Some(tx),
        Err(e) => {
            log::warn!(target: LOG_TARGET, "Send to: couldn't start the remember queue: {e}");
            None
        }
    }
});
