//! What the app asks of "Send to": the views Settings shows and a change with its
//! `send-to-changed` broadcast (Settings' removal, a menu pick through `list::note_used`), each
//! carrying the revision it shows. Portable: finding an app and its icon is the open rules' seam
//! (`open_rules/platform/`).

use std::sync::LazyLock;
use std::time::Duration;

use tauri::{AppHandle, Runtime};
use tauri_specta::Event as _;

use super::super::open_rules::{RuleApp, platform};
use super::lookup::Lookup;
use super::{SEND_TO, SendToChanged, SendToEntry, SendToList, SendToRefusal, SendToView, list};

const LOG_TARGET: &str = "send_to";

/// How long Settings waits for the apps to be found and their icons read: the open rules' wait,
/// for the same lookups. Past it, every app reads as not found (one saved on a stalled mount is
/// the lookup that hangs, and it couldn't launch either), and the lookup's answer, once it
/// lands, serves the next read.
const VIEWS_TIMEOUT: Duration = Duration::from_secs(5);

/// The views per list revision and set of installed apps (`platform::apps_generation`), so a
/// lookup stuck on a dead mount holds one thread, not one per read.
static VIEWS: LazyLock<Lookup<(u32, u64), Vec<SendToView>>> = LazyLock::new(Lookup::default);

/// The list as Settings shows it: each app found and drawn. Blocking.
fn views(entries: Vec<SendToEntry>) -> Vec<SendToView> {
    entries
        .into_iter()
        .map(|entry| {
            let resolved_path = platform::find_app(&entry.app);
            SendToView {
                icon: resolved_path.as_deref().and_then(platform::app_icon),
                resolved_path,
                app: entry.app,
            }
        })
        .collect()
}

/// Every entry with its app not found: what a lookup past its time shows.
fn not_found(entries: &[SendToEntry]) -> Vec<SendToView> {
    entries
        .iter()
        .map(|entry| SendToView {
            app: entry.app.clone(),
            resolved_path: None,
            icon: None,
        })
        .collect()
}

/// The list at `revision` as Settings shows it, within [`VIEWS_TIMEOUT`]. Blocking.
fn list_at(revision: u32, entries: Vec<SendToEntry>) -> SendToList {
    let fallback = not_found(&entries);
    let key = (revision, platform::apps_generation());
    let apps = VIEWS.get(key, VIEWS_TIMEOUT, move || views(entries)).unwrap_or_else(|| {
        log::warn!(target: LOG_TARGET, "Finding the Send to apps took over {VIEWS_TIMEOUT:?}, so none show as found");
        fallback
    });
    SendToList { revision, apps }
}

/// [`list_at`] off the async workers. A lookup that stopped reads as "not found".
async fn list_at_async(revision: u32, entries: Vec<SendToEntry>) -> SendToList {
    let fallback = SendToList {
        revision,
        apps: not_found(&entries),
    };
    tauri::async_runtime::spawn_blocking(move || list_at(revision, entries))
        .await
        .unwrap_or_else(|e| {
            log::warn!(target: LOG_TARGET, "Finding the Send to apps stopped: {e}");
            fallback
        })
}

/// Every entry, most recently used first, with where each app is now.
pub async fn list() -> SendToList {
    // The first use reads the file: off the async workers, like the views.
    let (revision, entries) = tauri::async_runtime::spawn_blocking(|| SEND_TO.snapshot())
        .await
        .unwrap_or_else(|e| {
            log::warn!(target: LOG_TARGET, "Reading the Send to apps stopped: {e}");
            (0, Vec::new())
        });
    list_at_async(revision, entries).await
}

/// Changes the list as one step (with `list.rs`' functions), saves it, and when it changed, tells
/// every window (`send-to-changed`). Answers the list after, with its revision.
pub async fn change<R: Runtime>(
    app: &AppHandle<R>,
    op: &str,
    change: impl FnOnce(&mut Vec<SendToEntry>) -> Result<(), SendToRefusal>,
) -> Result<SendToList, SendToRefusal> {
    // A small local file, written under the store's lock: no wait worth a deadline.
    let edited = SEND_TO.edit(op, change)?;
    let list = list_at_async(edited.revision, edited.apps).await;
    announce(app, op, edited.changed, &list);
    Ok(list)
}

/// Notes `rule_app` as picked from the menu at `now` (Unix seconds, taken at the pick) and tells
/// every window. Blocking: for the menu's remember queue, which runs picks one at a time in the
/// order they were made.
pub fn note_used_blocking<R: Runtime>(app: &AppHandle<R>, rule_app: RuleApp, now: u64) {
    let op = "a menu pick";
    let noted = SEND_TO.edit(op, |apps| {
        list::note_used(apps, rule_app, now);
        Ok(())
    });
    match noted {
        Ok(edited) => announce(app, op, edited.changed, &list_at(edited.revision, edited.apps)),
        Err(refusal) => log::warn!(target: LOG_TARGET, "The menu's pick wasn't remembered: {refusal:?}"),
    }
}

/// Tells every window the list after a change, when it changed.
fn announce<R: Runtime>(app: &AppHandle<R>, op: &str, changed: bool, list: &SendToList) {
    if changed && let Err(e) = (SendToChanged { list: list.clone() }).emit(app) {
        log::warn!(target: LOG_TARGET, "Couldn't announce the Send to apps after {op}: {e}");
    }
}
