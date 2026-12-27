//! The list rules: most recently used first, one entry per app, at most [`MAX_APPS`] without a
//! letter. An app with a letter stays until it's removed or loses the letter. Pure, so every OS
//! tests them.

use super::super::open_rules::RuleApp;
use super::super::open_rules::rules::same_app;
use super::{SendToEntry, SendToRefusal};

/// How many apps without a letter the list keeps. A short list reads at a glance at the top of a submenu; past it,
/// the least recently used goes.
pub(crate) const MAX_APPS: usize = 5;

/// Notes `app` as used at `now` (Unix seconds): an app already listed moves, with the fresher
/// path and name and the letter it has, to its place among the others by use, which for a pick just made is first. A
/// pick noted late never goes above a newer one. Past [`MAX_APPS`], the least recently used
/// falls off.
pub fn note_used(list: &mut Vec<SendToEntry>, app: RuleApp, now: u64) {
    let letter = list
        .iter()
        .position(|entry| same_app(&entry.app, &app))
        .and_then(|index| list.remove(index).letter);
    let place = list
        .iter()
        .position(|entry| entry.last_used <= now)
        .unwrap_or(list.len());
    list.insert(
        place,
        SendToEntry {
            app,
            last_used: now,
            letter,
        },
    );
    trim(list);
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

/// Gives `app` the key `letter` (A–Z, either case), or clears its key with `None`. An app that
/// isn't listed joins at the end, since a letter isn't a use; clearing an unlisted app's key does
/// nothing. A letter another app has moves, and that app counts toward [`MAX_APPS`] again.
pub fn set_letter(list: &mut Vec<SendToEntry>, app: RuleApp, letter: Option<&str>) -> Result<(), SendToRefusal> {
    let letter = match letter {
        Some(key) => Some(as_letter(key).ok_or(SendToRefusal::NotALetter)?),
        None => None,
    };
    if letter.is_some() {
        for entry in list.iter_mut().filter(|entry| entry.letter == letter) {
            entry.letter = None;
        }
    }
    match list.iter_mut().find(|entry| same_app(&entry.app, &app)) {
        Some(entry) => entry.letter = letter,
        None if letter.is_some() => list.push(SendToEntry {
            app,
            last_used: 0,
            letter,
        }),
        None => {}
    }
    trim(list);
    Ok(())
}

/// `key` as a letter key: one letter from A to Z, uppercase.
fn as_letter(key: &str) -> Option<String> {
    match key.as_bytes() {
        [byte] if byte.is_ascii_alphabetic() => Some(key.to_ascii_uppercase()),
        _ => None,
    }
}

/// Keeps every app with a letter and the first [`MAX_APPS`] without one.
fn trim(list: &mut Vec<SendToEntry>) {
    let mut without_letter = 0;
    list.retain(|entry| {
        if entry.letter.is_some() {
            return true;
        }
        without_letter += 1;
        without_letter <= MAX_APPS
    });
}

/// A list as read from its file, put back in shape: most recently used first, an app listed
/// twice kept once (its most recent use, with whichever letter it has), a letter given twice kept
/// by the app used last, and no more than [`MAX_APPS`] without a letter. Answers how many entries
/// it dropped, for a log line: a hand-edited file isn't a recovery.
pub(crate) fn tidy_loaded(loaded: Vec<SendToEntry>) -> (Vec<SendToEntry>, usize) {
    let before = loaded.len();
    let mut sorted = loaded;
    // Stable: entries used in the same second keep the file's order.
    sorted.sort_by_key(|entry| std::cmp::Reverse(entry.last_used));
    let mut tidy: Vec<SendToEntry> = Vec::with_capacity(sorted.len());
    for mut entry in sorted {
        entry.letter = entry
            .letter
            .as_deref()
            .and_then(as_letter)
            .filter(|letter| tidy.iter().all(|kept| kept.letter.as_ref() != Some(letter)));
        match tidy.iter_mut().find(|kept| same_app(&kept.app, &entry.app)) {
            Some(kept) => kept.letter = kept.letter.take().or(entry.letter),
            None => tidy.push(entry),
        }
    }
    trim(&mut tidy);
    let dropped = before - tidy.len();
    (tidy, dropped)
}
