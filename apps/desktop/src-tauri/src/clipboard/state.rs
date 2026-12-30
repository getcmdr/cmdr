//! What this process last put on the clipboard, as far as a paste has to know it.
//!
//! - **A cut of local files**: we write them as a copy and record the source paths here. On paste,
//!   we check whether the clipboard still matches the cut set to decide between copy and move.
//! - **An entry of files on a server or a phone** (`remote.rs`): its mark, so a paste can tell an
//!   entry this very process wrote last from an earlier run's, or an old one another app put back.
//!
//! One value, so each write replaces the other kind, as on the clipboard itself.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{LazyLock, RwLock};

use cmdr_fs::app_path::AppPathBuf;

use super::remote::EntryMark;
use crate::ignore_poison::RwLockIgnorePoison;

enum LastWrite {
    CutFiles(Vec<PathBuf>),
    Entry(EntryMark),
}

static LAST_WRITE: LazyLock<RwLock<Option<LastWrite>>> = LazyLock::new(|| RwLock::new(None));

pub fn set_cut_state(paths: Vec<PathBuf>) {
    *LAST_WRITE.write_ignore_poison() = Some(LastWrite::CutFiles(paths));
}

/// Forgets the cut, and an entry with it.
pub fn clear_cut_state() {
    *LAST_WRITE.write_ignore_poison() = None;
}

pub fn get_cut_state() -> Option<Vec<PathBuf>> {
    match &*LAST_WRITE.read_ignore_poison() {
        Some(LastWrite::CutFiles(paths)) => Some(paths.clone()),
        _ => None,
    }
}

/// A move of `sources` took over the cut of exactly those files: while it runs, another paste copies
/// them. A cut of other files stays.
pub(super) fn hand_over_cut_files(sources: &[AppPathBuf]) {
    let mut last = LAST_WRITE.write_ignore_poison();
    if let Some(LastWrite::CutFiles(paths)) = &*last {
        let cut: HashSet<Option<String>> = paths.iter().map(|path| super::platform::app_text(path)).collect();
        if cut == sources.iter().map(|path| Some(path.wire().into_owned())).collect() {
            *last = None;
        }
    }
}

/// This process just wrote the entry `mark` names.
pub(crate) fn set_entry(mark: EntryMark) {
    *LAST_WRITE.write_ignore_poison() = Some(LastWrite::Entry(mark));
}

/// Whether the clipboard, which holds `held` (`None` for no entry at all), still has the entry this
/// process wrote last. ❗ If not, that entry is over: the same bytes turning up later are somebody's
/// replay.
pub(crate) fn still_holds_entry(held: Option<&EntryMark>) -> bool {
    let mut last = LAST_WRITE.write_ignore_poison();
    match &*last {
        Some(LastWrite::Entry(ours)) if Some(ours) == held => true,
        Some(LastWrite::Entry(_)) => {
            *last = None;
            false
        }
        _ => false,
    }
}

/// A move took everything the entry `mark` names, so the entry is over. One written since stays.
pub(crate) fn use_up_entry(mark: &EntryMark) {
    let mut last = LAST_WRITE.write_ignore_poison();
    if matches!(&*last, Some(LastWrite::Entry(ours)) if ours == mark) {
        *last = None;
    }
}

/// The clipboard is about to hold `rest` in place of the entry `mark` names. ❗ Only this process's
/// own last write hands its standing on: the rest of any other cut asks before it moves, as that did.
pub(crate) fn hand_entry_on(mark: &EntryMark, rest: EntryMark) {
    let mut last = LAST_WRITE.write_ignore_poison();
    if matches!(&*last, Some(LastWrite::Entry(ours)) if ours == mark) {
        *last = Some(LastWrite::Entry(rest));
    }
}
