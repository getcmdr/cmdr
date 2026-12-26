//! The list rules: most recently used first, one entry per app, at most [`MAX_APPS`]. Pure, so
//! every OS tests them.

use super::super::open_rules::RuleApp;
use super::super::open_rules::rules::same_app;
use super::{SendToEntry, SendToRefusal};

/// How many apps the list keeps. A short list reads at a glance at the top of a submenu; past it,
/// the least recently used goes.
pub(crate) const MAX_APPS: usize = 5;

/// Notes `app` as used at `now` (Unix seconds): an app already listed moves, with the fresher
/// path and name, to its place among the others by use, which for a pick just made is first. A
/// pick noted late never goes above a newer one. Past [`MAX_APPS`], the least recently used
/// falls off.
pub fn note_used(list: &mut Vec<SendToEntry>, app: RuleApp, now: u64) {
    list.retain(|entry| !same_app(&entry.app, &app));
    let place = list
        .iter()
        .position(|entry| entry.last_used <= now)
        .unwrap_or(list.len());
    list.insert(place, SendToEntry { app, last_used: now });
    list.truncate(MAX_APPS);
}

/// Removes `app`, matched like any other (`rules::same_app`): by identity, so a second click on
/// the same Remove, or a list a menu pick reordered meanwhile, can't take another app.
pub fn remove(list: &mut Vec<SendToEntry>, app: &RuleApp) -> Result<(), SendToRefusal> {
    let index = list
        .iter()
        .position(|entry| same_app(&entry.app, app))
        .ok_or(SendToRefusal::NotListed)?;
    list.remove(index);
    Ok(())
}

/// A list as read from its file, put back in shape: most recently used first, an app listed
/// twice kept once (its most recent use), and no more than [`MAX_APPS`]. Answers how many
/// entries it dropped, for a log line: a hand-edited file isn't a recovery.
pub(crate) fn tidy_loaded(loaded: Vec<SendToEntry>) -> (Vec<SendToEntry>, usize) {
    let before = loaded.len();
    let mut sorted = loaded;
    // Stable: entries used in the same second keep the file's order.
    sorted.sort_by_key(|entry| std::cmp::Reverse(entry.last_used));
    let mut tidy: Vec<SendToEntry> = Vec::with_capacity(sorted.len().min(MAX_APPS));
    for entry in sorted {
        if !tidy.iter().any(|kept| same_app(&kept.app, &entry.app)) {
            tidy.push(entry);
        }
    }
    tidy.truncate(MAX_APPS);
    let dropped = before - tidy.len();
    (tidy, dropped)
}
