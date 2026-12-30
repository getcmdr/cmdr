//! What this process last put on the clipboard, as far as a paste has to know it.
//!
//! - **A cut of local files**: the paths, and which write put them there. A paste moves only what that
//!   very write holds: the same files copied since, in any app, are a copy.
//! - **An entry of files on a server or a phone** (`remote.rs`): its mark and its write, so a paste can
//!   tell an entry this very process wrote last from an earlier run's, or an old one another app put
//!   back.
//!
//! Both know which of their files Cmdr itself took away since (`left_places.rs`).
//!
//! One value, so each write replaces the other kind, as on the clipboard itself.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, RwLock};

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::name_fold::composed;
use cmdr_operation_log::types::OperationId;

use super::left_places::LeftPlaces;
use super::remote::EntryMark;
use super::{ClipboardFiles, WriteCount};
use crate::ignore_poison::RwLockIgnorePoison;

struct CutFiles {
    paths: Vec<PathBuf>,
    write_count: WriteCount,
    /// A move took the cut over: until its end puts the rest back, a paste copies. The places are still
    /// watched, since a Retry can move the rest before the rest is back on the clipboard.
    handed_over: bool,
    places: LeftPlaces,
}

struct Entry {
    mark: EntryMark,
    write_count: WriteCount,
    /// Some of its files may or may not have moved: a paste asks before it moves any.
    unsure: bool,
    /// How many ended moves of it still ask the source what stayed. Until they know, a paste asks too.
    asking: usize,
    places: LeftPlaces,
}

enum LastWrite {
    CutFiles(CutFiles),
    Entry(Entry),
}

static LAST_WRITE: LazyLock<RwLock<Option<LastWrite>>> = LazyLock::new(|| RwLock::new(None));

/// A native path as the places name it.
fn place_of(path: &Path) -> String {
    super::platform::app_text(path).unwrap_or_else(|| path.to_string_lossy().into_owned())
}

fn same_paths(one: &[PathBuf], other: &[PathBuf]) -> bool {
    one.iter().collect::<HashSet<_>>() == other.iter().collect::<HashSet<_>>()
}

impl CutFiles {
    fn new(paths: Vec<PathBuf>, write_count: WriteCount) -> Self {
        let places: Vec<String> = paths.iter().map(|path| place_of(path)).collect();
        Self {
            places: LeftPlaces::watching_local(places.iter().map(String::as_str)),
            paths,
            write_count,
            handed_over: false,
        }
    }

    /// Whether the clipboard still holds this very cut. ❗ The OS's count of writes decides where a
    /// read has one. Without one the clipboard has to mark the files cut itself (Windows): the same
    /// paths alone can be anybody's copy.
    fn is_on(&self, held: &ClipboardFiles) -> bool {
        let same_write = match held.write_count {
            Some(count) => self.write_count == Some(count),
            None => held.marked_cut,
        };
        same_write && same_paths(&self.paths, &held.paths)
    }
}

/// The write `write_count` just put `paths` on the clipboard as a cut.
pub fn set_cut_state(paths: Vec<PathBuf>, write_count: WriteCount) {
    *LAST_WRITE.write_ignore_poison() = Some(LastWrite::CutFiles(CutFiles::new(paths, write_count)));
}

/// The end of a cut's move just put `rest` back on the clipboard, as a cut. What left its place
/// meanwhile stays off it.
#[allow(
    dead_code,
    reason = "not on Linux: no local files on its clipboard yet, and no count of its writes"
)]
pub(crate) fn leave_cut(rest: Vec<PathBuf>, write_count: WriteCount) {
    let mut last = LAST_WRITE.write_ignore_poison();
    let places = match last.take() {
        Some(LastWrite::CutFiles(cut)) => {
            let known: HashSet<&PathBuf> = cut.paths.iter().collect();
            rest.iter().all(|path| known.contains(path)).then_some(cut.places)
        }
        _ => None,
    };
    let cut = match places {
        Some(places) => CutFiles {
            paths: rest,
            write_count,
            handed_over: false,
            places,
        },
        None => CutFiles::new(rest, write_count),
    };
    *last = Some(LastWrite::CutFiles(cut));
}

/// The move that took over the cut of `paths` ended, and nothing of the cut is on the clipboard now.
#[allow(
    dead_code,
    reason = "not on Linux: no local files on its clipboard yet, and no count of its writes"
)]
pub(crate) fn end_handed_over(paths: &[PathBuf]) {
    let mut last = LAST_WRITE.write_ignore_poison();
    if matches!(&*last, Some(LastWrite::CutFiles(cut)) if cut.handed_over && same_paths(&cut.paths, paths)) {
        *last = None;
    }
}

/// Forgets the cut, and an entry with it.
pub fn clear_cut_state() {
    *LAST_WRITE.write_ignore_poison() = None;
}

/// The files of a cut that waits for its paste.
pub fn get_cut_state() -> Option<Vec<PathBuf>> {
    match &*LAST_WRITE.read_ignore_poison() {
        Some(LastWrite::CutFiles(cut)) if !cut.handed_over => Some(cut.paths.clone()),
        _ => None,
    }
}

/// Cmdr's own cut, as a paste found it on the clipboard.
pub(crate) struct HeldCut {
    /// Whether it still waits for its paste, ❌ not while a move that took it over runs.
    pub(crate) waits: bool,
    /// Index-aligned with the paths read: whether the file is still the one that was cut, as far as
    /// Cmdr's own operations go.
    pub(crate) stays: Vec<bool>,
}

/// Cmdr's own cut, if that's what the clipboard holds. ❗ If not, the cut is over: another write came
/// since.
pub(crate) fn held_cut(held: &ClipboardFiles) -> Option<HeldCut> {
    let mut last = LAST_WRITE.write_ignore_poison();
    let Some(LastWrite::CutFiles(cut)) = &*last else {
        return None;
    };
    if cut.is_on(held) {
        return Some(HeldCut {
            waits: !cut.handed_over,
            stays: held
                .paths
                .iter()
                .map(|path| !cut.places.has_left(&place_of(path)))
                .collect(),
        });
    }
    if !cut.handed_over {
        *last = None;
    }
    None
}

/// A move of `sources` took over the cut of exactly those files: while it runs, another paste copies
/// them. A cut of other files stays. In either Unicode form, as `cut_paste.rs` claims it.
pub(super) fn hand_over_cut_files(sources: &[AppPathBuf]) {
    let mut last = LAST_WRITE.write_ignore_poison();
    if let Some(LastWrite::CutFiles(cut)) = &mut *last {
        let taken: HashSet<String> = sources.iter().map(|path| composed(&path.wire()).into_owned()).collect();
        let places: HashSet<String> = cut
            .paths
            .iter()
            .map(|path| composed(&place_of(path)).into_owned())
            .collect();
        // ❗ What the cut has beyond the move is only what left before the paste read it.
        if taken.is_subset(&places)
            && places
                .iter()
                .all(|place| taken.contains(place) || cut.places.has_left(place))
        {
            cut.handed_over = true;
        }
    }
}

fn places_of(last: &mut Option<LastWrite>) -> Option<&mut LeftPlaces> {
    match last {
        Some(LastWrite::CutFiles(cut)) => Some(&mut cut.places),
        Some(LastWrite::Entry(entry)) => Some(&mut entry.places),
        None => None,
    }
}

/// Cmdr moved or deleted what was at `place`, as its volume spells it. `operation_id` when that
/// operation runs still, and can put it back. Whether a file of the last write was there.
pub(super) fn note_left(operation_id: Option<&OperationId>, place: &str) -> bool {
    places_of(&mut LAST_WRITE.write_ignore_poison()).is_some_and(|places| places.note(place, operation_id))
}

/// The operation ended with everything back in its old place.
pub(super) fn note_put_back(operation_id: &OperationId) {
    if let Some(places) = places_of(&mut LAST_WRITE.write_ignore_poison()) {
        places.put_back(operation_id);
    }
}

/// The operation ended, and what it took stays gone. Whether it took a file of the last write.
pub(super) fn note_settled(operation_id: &OperationId) -> bool {
    places_of(&mut LAST_WRITE.write_ignore_poison()).is_some_and(|places| places.settle(operation_id))
}

/// The files of the waiting cut of local files, and the ones that are still its own: some left for good.
/// `None` when all of them are, or nothing waits.
pub(super) fn shrunk_cut() -> Option<(Vec<PathBuf>, Vec<PathBuf>)> {
    let last = LAST_WRITE.read_ignore_poison();
    let Some(LastWrite::CutFiles(cut)) = &*last else {
        return None;
    };
    if cut.handed_over {
        return None;
    }
    let rest: Vec<PathBuf> = cut
        .paths
        .iter()
        .filter(|path| !cut.places.has_left_for_good(&place_of(path)))
        .cloned()
        .collect();
    (rest.len() < cut.paths.len()).then(|| (cut.paths.clone(), rest))
}

/// The clipboard no longer holds the waiting cut of `paths`, which lost files for good: it's over. ❗ Else
/// another app's cut of newcomers under the same names would be taken for it, and lose them.
#[allow(
    dead_code,
    reason = "Windows only: elsewhere no other app's cut can be taken for Cmdr's"
)]
pub(crate) fn end_shrunk(paths: &[PathBuf]) {
    let mut last = LAST_WRITE.write_ignore_poison();
    if matches!(&*last, Some(LastWrite::CutFiles(cut)) if !cut.handed_over
        && same_paths(&cut.paths, paths)
        && cut.paths.iter().any(|path| cut.places.has_left_for_good(&place_of(path))))
    {
        *last = None;
    }
}

/// The write `write_count` just put the entry `mark` names on the clipboard. `cut_places`: where its
/// files are, in every spelling an operation may report them by; none for a copy.
pub(crate) fn set_entry(mark: EntryMark, write_count: WriteCount, cut_places: &[String]) {
    *LAST_WRITE.write_ignore_poison() = Some(LastWrite::Entry(Entry {
        mark,
        write_count,
        unsure: false,
        asking: 0,
        places: LeftPlaces::watching_remote(cut_places.iter().map(String::as_str)),
    }));
}

/// Whether the clipboard, which holds `held` (`None` for no entry at all), still has the entry this
/// process wrote last, from that very write, and knows where all its files are. ❗ If it's another
/// entry or another write, ours is over: the same bytes turning up later are somebody's replay.
pub(crate) fn still_holds_entry(held: Option<(&EntryMark, WriteCount)>) -> bool {
    let mut last = LAST_WRITE.write_ignore_poison();
    match &*last {
        Some(LastWrite::Entry(ours)) if Some((&ours.mark, ours.write_count)) == held => {
            !ours.unsure && ours.asking == 0
        }
        Some(LastWrite::Entry(_)) => {
            *last = None;
            false
        }
        _ => false,
    }
}

/// Of the files of the entry `mark` names, each by its two spellings: whether it left its place since
/// the cut. All `false` for an entry this process didn't write last.
pub(crate) fn left_the_entry<'a>(mark: &EntryMark, files: impl Iterator<Item = (&'a String, &'a String)>) -> Vec<bool> {
    let last = LAST_WRITE.read_ignore_poison();
    let places = match &*last {
        Some(LastWrite::Entry(ours)) if ours.mark == *mark => Some(&ours.places),
        _ => None,
    };
    files
        .map(|(path, row)| places.is_some_and(|places| places.has_left(path) || places.has_left(row)))
        .collect()
}

/// Nobody could say whether some of the entry's files moved: the next paste of it asks first.
pub(crate) fn entry_is_unsure(mark: &EntryMark) {
    if let Some(LastWrite::Entry(ours)) = &mut *LAST_WRITE.write_ignore_poison()
        && ours.mark == *mark
    {
        ours.unsure = true;
    }
}

/// A move of the entry stopped, and its source is asked what stayed. ❗ From the terminal event on: the
/// answer can take a phone minutes. [`entry_is_known`] follows.
pub(crate) fn entry_is_asked_about(mark: &EntryMark) {
    if let Some(LastWrite::Entry(ours)) = &mut *LAST_WRITE.write_ignore_poison()
        && ours.mark == *mark
    {
        ours.asking += 1;
    }
}

/// The source answered, or can't ([`entry_is_unsure`] comes first then).
pub(crate) fn entry_is_known(mark: &EntryMark) {
    if let Some(LastWrite::Entry(ours)) = &mut *LAST_WRITE.write_ignore_poison()
        && ours.mark == *mark
    {
        ours.asking = ours.asking.saturating_sub(1);
    }
}

/// A move took everything the entry `mark` names, so the entry is over. One written since stays.
pub(crate) fn use_up_entry(mark: &EntryMark) {
    let mut last = LAST_WRITE.write_ignore_poison();
    if matches!(&*last, Some(LastWrite::Entry(ours)) if ours.mark == *mark) {
        *last = None;
    }
}

/// The clipboard is about to hold `rest` in place of the entry `mark` names. ❗ Only this process's
/// own last write hands its standing on: the rest of any other cut asks before it moves, as that did.
/// [`entry_rewritten`] follows once it's there.
pub(crate) fn hand_entry_on(mark: &EntryMark, rest: EntryMark) {
    if let Some(LastWrite::Entry(ours)) = &mut *LAST_WRITE.write_ignore_poison()
        && ours.mark == *mark
    {
        ours.mark = rest;
    }
}

/// The write `now` put the entry `rest` on the clipboard, in place of the one the write `before` had
/// put there. ❗ Its standing ends if that wasn't this process's own write: another app put the entry
/// back while the move ran.
#[allow(
    dead_code,
    reason = "not on Linux: no local files on its clipboard yet, and no count of its writes"
)]
pub(crate) fn entry_rewritten(rest: &EntryMark, before: WriteCount, now: WriteCount) {
    let mut last = LAST_WRITE.write_ignore_poison();
    if let Some(LastWrite::Entry(ours)) = &mut *last
        && ours.mark == *rest
    {
        if ours.write_count == before {
            ours.write_count = now;
        } else {
            *last = None;
        }
    }
}
