//! What the app asks of "Send to": the views Settings shows and a change (Settings' removal, a menu
//! pick through `list::note_used`), each carrying the revision it shows. The app hands in whom to
//! tell, which sends `send-to-changed`. Portable: finding an app and its icon is the open rules' seam
//! (`open_rules/platform/`).
//!
//! A lookup that doesn't answer in time shows what the last one found (apps it never saw as "not
//! checked yet"), and when it lands, the list goes out again through `send-to-changed`, so
//! Settings corrects itself without asking.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use super::super::open_rules::rules::same_app;
use super::super::open_rules::{RuleApp, platform};
use super::lookup::{Answer, Lookup};
use super::{SEND_TO, SendToAppStatus, SendToEntry, SendToList, SendToRefusal, SendToView, list};

const LOG_TARGET: &str = "send_to";

/// Tells every window the list after the step the first argument names (the app's `send-to-changed`).
pub type Tell = Arc<dyn Fn(&str, &SendToList) + Send + Sync>;

/// How long Settings waits for the apps to be found and their icons read: the open rules' wait,
/// for the same lookups. Past it, every app reads as not checked yet (one saved on a stalled
/// mount is the lookup that hangs), and when the lookup lands, the list goes out again.
const VIEWS_TIMEOUT: Duration = Duration::from_secs(5);

/// How long the pane's "Open with" menu waits for the same: a person is looking at it, and what
/// the last lookup knew serves meanwhile.
const MENU_TIMEOUT: Duration = Duration::from_millis(500);

/// The views per list revision and set of installed apps (`platform::apps_generation`), so a
/// lookup stuck on a dead mount holds one thread, not one per read.
static VIEWS: LazyLock<Lookup<(u32, u64), Vec<SendToView>>> = LazyLock::new(Lookup::default);

/// Counts the lists built this session (`SendToList::seq`).
static SEQ: AtomicU32 = AtomicU32::new(0);

/// The list as Settings shows it, each app looked up with `find` and drawn with `icon`. Blocking.
pub(super) fn views_with(
    entries: Vec<SendToEntry>,
    find: impl Fn(&RuleApp) -> Option<PathBuf>,
    icon: impl Fn(&Path) -> Option<String>,
) -> Vec<SendToView> {
    entries
        .into_iter()
        .map(|entry| match find(&entry.app) {
            Some(path) => SendToView {
                icon: icon(&path),
                status: SendToAppStatus::Found { path },
                app: entry.app,
                letter: entry.letter,
            },
            None => SendToView {
                app: entry.app,
                status: SendToAppStatus::NotFound,
                icon: None,
                letter: entry.letter,
            },
        })
        .collect()
}

/// Every entry as not checked yet: what a lookup past its time shows.
pub(super) fn not_checked(entries: &[SendToEntry]) -> Vec<SendToView> {
    entries
        .iter()
        .map(|entry| SendToView {
            app: entry.app.clone(),
            status: SendToAppStatus::NotCheckedYet,
            icon: None,
            letter: entry.letter.clone(),
        })
        .collect()
}

/// The list as it is now (`entries`) with what an older lookup knew: an app it found or missed
/// keeps that status, one it never saw reads as not checked yet, and one removed since stays gone.
pub(super) fn carried_over(entries: &[SendToEntry], older: &[SendToView]) -> Vec<SendToView> {
    entries
        .iter()
        .map(
            |entry| match older.iter().find(|view| same_app(&view.app, &entry.app)) {
                Some(known) => SendToView {
                    app: entry.app.clone(),
                    status: known.status.clone(),
                    icon: known.icon.clone(),
                    letter: entry.letter.clone(),
                },
                None => SendToView {
                    app: entry.app.clone(),
                    status: SendToAppStatus::NotCheckedYet,
                    icon: None,
                    letter: entry.letter.clone(),
                },
            },
        )
        .collect()
}

/// `apps` at `revision`, numbered as the next list built.
fn numbered(revision: u32, apps: Vec<SendToView>) -> SendToList {
    SendToList {
        revision,
        seq: SEQ.fetch_add(1, Ordering::Relaxed).wrapping_add(1),
        apps,
    }
}

/// The list at `revision` with each app looked up, within `wait`. Past it, or while
/// another lookup is out, the last lookup's answer laid over the list ([`carried_over`]), or every
/// app not checked yet before any lookup landed; once the lookup lands, [`announce_current`] tells
/// every window. Blocking.
fn list_at(tell: &Tell, revision: u32, entries: Vec<SendToEntry>, wait: Duration) -> SendToList {
    let key = (revision, platform::apps_generation());
    let landed = {
        let tell = Arc::clone(tell);
        move || announce_current(&tell)
    };
    let looked_up = entries.clone();
    let apps = match VIEWS.get_or_call_back(
        key,
        wait,
        move || views_with(looked_up, platform::find_app, platform::app_icon),
        landed,
    ) {
        Answer::Fresh(views) => views,
        Answer::Stale(older) => carried_over(&entries, &older),
        Answer::Pending => {
            log::warn!(target: LOG_TARGET, "Finding the Send to apps took over {wait:?}, so they show as not checked yet");
            not_checked(&entries)
        }
    };
    numbered(revision, apps)
}

/// A lookup that was out has landed: reads the list as it is now (its answer is cached, so this
/// is quick unless the list changed meanwhile) and tells every window. Blocking, on the lookup's
/// own thread.
fn announce_current(tell: &Tell) {
    let (revision, entries) = SEND_TO.snapshot();
    tell("a late lookup", &list_at(tell, revision, entries, VIEWS_TIMEOUT));
}

/// [`list_at`] off the async workers. A lookup that stopped reads as not checked yet.
async fn list_at_async(tell: Tell, revision: u32, entries: Vec<SendToEntry>, wait: Duration) -> SendToList {
    let fallback = not_checked(&entries);
    tokio::task::spawn_blocking(move || list_at(&tell, revision, entries, wait))
        .await
        .unwrap_or_else(|e| {
            log::warn!(target: LOG_TARGET, "Finding the Send to apps stopped: {e}");
            numbered(revision, fallback)
        })
}

/// Every entry, most recently used first, with where each app is now.
pub async fn list(tell: Tell) -> SendToList {
    list_within(tell, VIEWS_TIMEOUT).await
}

/// [`list()`] for the pane's "Open with" menu, which waits only [`MENU_TIMEOUT`].
pub async fn list_for_menu(tell: Tell) -> SendToList {
    list_within(tell, MENU_TIMEOUT).await
}

async fn list_within(tell: Tell, wait: Duration) -> SendToList {
    // The first use reads the file: off the async workers, like the views.
    let (revision, entries) = tokio::task::spawn_blocking(|| SEND_TO.snapshot())
        .await
        .unwrap_or_else(|e| {
            log::warn!(target: LOG_TARGET, "Reading the Send to apps stopped: {e}");
            (0, Vec::new())
        });
    list_at_async(tell, revision, entries, wait).await
}

/// Changes the list as one step (with `list.rs`' functions), saves it, and when it changed, hands
/// the list after to `tell`. Answers the list after, with its revision.
pub async fn change(
    tell: Tell,
    op: &str,
    change: impl FnOnce(&mut Vec<SendToEntry>) -> Result<(), SendToRefusal>,
) -> Result<SendToList, SendToRefusal> {
    // A small local file, written under the store's lock: no wait worth a deadline.
    let edited = SEND_TO.edit(op, change)?;
    let list = list_at_async(Arc::clone(&tell), edited.revision, edited.apps, VIEWS_TIMEOUT).await;
    if edited.changed {
        tell(op, &list);
    }
    Ok(list)
}

/// Notes `rule_app` as picked from the menu at `now` (Unix seconds, taken at the pick) and hands
/// the list after to `tell`. Blocking: for the menu's remember queue, which runs picks one at a time in the
/// order they were made.
pub fn note_used_blocking(tell: Tell, rule_app: RuleApp, now: u64) {
    let op = "a menu pick";
    let noted = SEND_TO.edit(op, |apps| {
        list::note_used(apps, rule_app, now);
        Ok(())
    });
    match noted {
        Ok(edited) => {
            let list = list_at(&tell, edited.revision, edited.apps, VIEWS_TIMEOUT);
            if edited.changed {
                tell(op, &list);
            }
        }
        Err(refusal) => log::warn!(target: LOG_TARGET, "The menu's pick wasn't remembered: {refusal:?}"),
    }
}
