//! What this process last put on the clipboard, as far as a paste has to know it.
//!
//! - **A cut of local files**: the paths, and which write put them there. A paste moves only what that
//!   very write holds: the same files copied since, in any app, are a copy.
//! - **An entry of files on a server or a phone** (`remote.rs`): its mark and its write, so a paste can
//!   tell an entry this very process wrote last from an earlier run's, or an old one another app put
//!   back.
//!
//! Both know which of their files Cmdr itself took away since (`left_places.rs`), and what the last paste of
//! them brought when it was stopped (`FirstTry`), for the next one to go on from. ❗ That one goes with the
//! write: a new cut of the same files starts without it.
//!
//! One value, so each write replaces the other kind, as on the clipboard itself.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, RwLock};

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::name_fold::composed;
use cmdr_operation_log::types::OperationId;
use cmdr_operations::FirstTry;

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
    /// The move that did, whose end alone says what it brought.
    taken_over_by: Option<OperationId>,
    first_try: Option<FirstTry>,
    places: LeftPlaces,
}

struct Entry {
    mark: EntryMark,
    write_count: WriteCount,
    /// Some of its files may or may not have moved: a paste asks before it moves any.
    unsure: bool,
    /// How many ended moves of it still ask the source what stayed. Until they know, a paste asks too.
    asking: usize,
    first_try: Option<FirstTry>,
    places: LeftPlaces,
}

enum LastWrite {
    CutFiles(CutFiles),
    Entry(Entry),
}

#[derive(Default)]
struct Written {
    last: Option<LastWrite>,
    /// Whether this process ever put an entry on the clipboard. If not, one found there is from before a
    /// restart.
    wrote_an_entry: bool,
    /// How many times `last` was replaced: whether it still speaks of the clipboard a paste read.
    changes: u64,
}

impl Written {
    fn set_last(&mut self, last: Option<LastWrite>) {
        self.last = last;
        self.changes += 1;
    }
}

static LAST_WRITE: LazyLock<RwLock<Written>> = LazyLock::new(RwLock::default);

/// Why a paste asks before it moves an entry's files, for the dialog to say. ❗ The person reads it, so
/// each claims only what's sure.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum MoveDoubt {
    /// The entry was there before Cmdr started.
    EarlierRun,
    /// It may not be what was cut or copied last: another app put it back, or a newer cut was refused.
    NotLatest,
    /// Every file of the cut already left its place.
    AlreadyMoved,
    /// A move of it ended without taking everything, and its source can't say, or hasn't yet, what stayed.
    LastMoveUnclear,
}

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
            taken_over_by: None,
            first_try: None,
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
    let cut = CutFiles::new(paths, write_count);
    LAST_WRITE
        .write_ignore_poison()
        .set_last(Some(LastWrite::CutFiles(cut)));
}

/// The end of a cut's move just put `rest` back on the clipboard, as a cut. What left its place
/// meanwhile stays off it.
#[allow(
    dead_code,
    reason = "not on Linux: no local files on its clipboard yet, and no count of its writes"
)]
pub(crate) fn leave_cut(rest: Vec<PathBuf>, write_count: WriteCount) {
    let mut written = LAST_WRITE.write_ignore_poison();
    let places = match written.last.take() {
        Some(LastWrite::CutFiles(cut)) => {
            let known: HashSet<&PathBuf> = cut.paths.iter().collect();
            let is_its_rest = rest.iter().all(|path| known.contains(path));
            is_its_rest.then_some((cut.places, cut.first_try))
        }
        _ => None,
    };
    let cut = match places {
        Some((places, first_try)) => CutFiles {
            paths: rest,
            write_count,
            handed_over: false,
            taken_over_by: None,
            first_try,
            places,
        },
        None => CutFiles::new(rest, write_count),
    };
    written.set_last(Some(LastWrite::CutFiles(cut)));
}

/// The move that took over the cut of `paths` ended, and nothing of the cut is on the clipboard now.
#[allow(
    dead_code,
    reason = "not on Linux: no local files on its clipboard yet, and no count of its writes"
)]
pub(crate) fn end_handed_over(paths: &[PathBuf]) {
    let mut written = LAST_WRITE.write_ignore_poison();
    if matches!(&written.last, Some(LastWrite::CutFiles(cut)) if cut.handed_over && same_paths(&cut.paths, paths)) {
        written.set_last(None);
    }
}

/// The move of the cut of `was` ended with `rest` left, but the clipboard couldn't be reached and can still
/// mark all of `was` cut. ❗ So the cut waits on without what left: else that mark alone would let the next
/// paste move whatever has those names by then. A newer write stays.
#[allow(
    dead_code,
    reason = "Windows only: another app can hold its clipboard, and a cut's mark is on it"
)]
pub(crate) fn keep_ended_cut(was: Vec<PathBuf>, rest: &[PathBuf]) {
    let mut written = LAST_WRITE.write_ignore_poison();
    let mut cut = match written.last.take() {
        Some(LastWrite::CutFiles(cut)) if cut.handed_over && same_paths(&cut.paths, &was) => cut,
        // Another app's cut.
        None => CutFiles::new(was, None),
        newer => {
            written.last = newer;
            return;
        }
    };
    let rest: HashSet<&PathBuf> = rest.iter().collect();
    for path in cut.paths.iter().filter(|path| !rest.contains(path)) {
        cut.places.note(&place_of(path), None);
    }
    cut.handed_over = false;
    written.set_last(Some(LastWrite::CutFiles(cut)));
}

/// Forgets the cut, and an entry with it.
pub fn clear_cut_state() {
    LAST_WRITE.write_ignore_poison().set_last(None);
}

/// What a restart leaves: nothing.
#[cfg(test)]
pub(crate) fn forget_as_a_restart_does() {
    *LAST_WRITE.write_ignore_poison() = Written::default();
}

/// The files of a cut that waits for its paste.
pub fn get_cut_state() -> Option<Vec<PathBuf>> {
    match &LAST_WRITE.read_ignore_poison().last {
        Some(LastWrite::CutFiles(cut)) if !cut.handed_over => Some(cut.paths.clone()),
        _ => None,
    }
}

/// Whether a paste of `rest`, a cut of local files just put back, would move any of it: ❌ not once Cmdr
/// took all of it another way, nor when a newer cut waits by now.
pub(crate) fn cut_waits(rest: &[PathBuf]) -> bool {
    match &LAST_WRITE.read_ignore_poison().last {
        Some(LastWrite::CutFiles(cut)) if !cut.handed_over => {
            let rest: HashSet<&PathBuf> = rest.iter().collect();
            cut.paths
                .iter()
                .any(|path| rest.contains(path) && !cut.places.has_left(&place_of(path)))
        }
        _ => false,
    }
}

/// Cmdr's own cut, as a paste found it on the clipboard.
pub(crate) struct HeldCut {
    /// Whether it still waits for its paste, ❌ not while a move that took it over runs.
    pub(crate) waits: bool,
    /// Index-aligned with the paths read: whether the file is still the one that was cut, as far as
    /// Cmdr's own operations go.
    pub(crate) stays: Vec<bool>,
    /// What the last paste of it brought, if that one was stopped.
    pub(crate) first_try: Option<FirstTry>,
}

/// What was read off the clipboard may be gone from it: Cmdr's last write changed since.
#[derive(Debug)]
pub(crate) struct ReadAgain;

/// How many times this process's last write changed. A paste takes it before it reads the clipboard, for
/// [`held_cut`].
pub(crate) fn changes() -> u64 {
    LAST_WRITE.read_ignore_poison().changes
}

/// Cmdr's own cut, if that's what the clipboard holds. ❗ If not, the cut is over: another write came
/// since. `before`: [`changes`] from before `held` was read. ❗ After another change `held` can be a cut
/// Cmdr has taken a file off, and Windows' mark on it would move a newcomer with that name.
pub(crate) fn held_cut(held: &ClipboardFiles, before: u64) -> Result<Option<HeldCut>, ReadAgain> {
    let mut written = LAST_WRITE.write_ignore_poison();
    if written.changes != before {
        return Err(ReadAgain);
    }
    let Some(LastWrite::CutFiles(cut)) = &written.last else {
        return Ok(None);
    };
    if cut.is_on(held) {
        return Ok(Some(HeldCut {
            waits: !cut.handed_over,
            stays: held
                .paths
                .iter()
                .map(|path| !cut.places.has_left(&place_of(path)))
                .collect(),
            first_try: cut.first_try.clone(),
        }));
    }
    if !cut.handed_over {
        written.set_last(None);
    }
    Ok(None)
}

/// The move `operation_id` of `sources` took over the cut of exactly those files: while it runs, another
/// paste copies them. A cut of other files stays. In either Unicode form, as `cut_paste.rs` claims it.
pub(super) fn hand_over_cut_files(operation_id: &OperationId, sources: &[AppPathBuf]) {
    let last = &mut LAST_WRITE.write_ignore_poison().last;
    if let Some(LastWrite::CutFiles(cut)) = last {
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
            cut.taken_over_by = Some(operation_id.clone());
        }
    }
}

/// A paste of the last write started: what an earlier one brought is that one's to go on from, and no other's.
pub(super) fn forget_first_try() {
    match &mut LAST_WRITE.write_ignore_poison().last {
        Some(LastWrite::CutFiles(cut)) => cut.first_try = None,
        Some(LastWrite::Entry(entry)) => entry.first_try = None,
        None => {}
    }
}

/// The move `operation_id`, which took the cut of local files over, was stopped, and brought `first_try`.
/// ❗ Before its rest is back on the clipboard. A newer cut isn't that move's, the same files included.
pub(crate) fn note_first_try_of_cut(operation_id: &OperationId, first_try: FirstTry) {
    if let Some(LastWrite::CutFiles(cut)) = &mut LAST_WRITE.write_ignore_poison().last
        && cut.handed_over
        && cut.taken_over_by.as_ref() == Some(operation_id)
    {
        cut.first_try = Some(first_try);
    }
}

/// [`note_first_try_of_cut`] for a move of the entry `mark` names.
pub(crate) fn note_first_try_of_entry(mark: &EntryMark, first_try: FirstTry) {
    if let Some(LastWrite::Entry(ours)) = &mut LAST_WRITE.write_ignore_poison().last
        && ours.mark == *mark
    {
        ours.first_try = Some(first_try);
    }
}

/// What the last paste of the entry `mark` names brought, if that one was stopped.
pub(crate) fn first_try_of_entry(mark: &EntryMark) -> Option<FirstTry> {
    match &LAST_WRITE.read_ignore_poison().last {
        Some(LastWrite::Entry(ours)) if ours.mark == *mark => ours.first_try.clone(),
        _ => None,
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
    places_of(&mut LAST_WRITE.write_ignore_poison().last).is_some_and(|places| places.note(place, operation_id))
}

/// The operation ended with everything back in its old place.
pub(super) fn note_put_back(operation_id: &OperationId) {
    if let Some(places) = places_of(&mut LAST_WRITE.write_ignore_poison().last) {
        places.put_back(operation_id);
    }
}

/// The operation ended, and what it took stays gone. Whether it took a file of the last write.
pub(super) fn note_settled(operation_id: &OperationId) -> bool {
    places_of(&mut LAST_WRITE.write_ignore_poison().last).is_some_and(|places| places.settle(operation_id))
}

/// The files of the waiting cut of local files, and the ones that are still its own: some left for good.
/// `None` when all of them are, or nothing waits.
pub(super) fn shrunk_cut() -> Option<(Vec<PathBuf>, Vec<PathBuf>)> {
    let last = &LAST_WRITE.read_ignore_poison().last;
    let Some(LastWrite::CutFiles(cut)) = last else {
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
    let mut written = LAST_WRITE.write_ignore_poison();
    if matches!(&written.last, Some(LastWrite::CutFiles(cut)) if !cut.handed_over
        && same_paths(&cut.paths, paths)
        && cut.paths.iter().any(|path| cut.places.has_left_for_good(&place_of(path))))
    {
        written.set_last(None);
    }
}

/// The write `write_count` just put the entry `mark` names on the clipboard. `cut_places`: where its
/// files are, in every spelling an operation may report them by; none for a copy.
pub(crate) fn set_entry(mark: EntryMark, write_count: WriteCount, cut_places: &[String]) {
    let mut written = LAST_WRITE.write_ignore_poison();
    written.wrote_an_entry = true;
    written.set_last(Some(LastWrite::Entry(Entry {
        mark,
        write_count,
        unsure: false,
        asking: 0,
        first_try: None,
        places: LeftPlaces::watching_remote(cut_places.iter().map(String::as_str)),
    })));
}

/// Why a move of what the clipboard holds, `held` (`None` for no entry at all), has to ask first. `None`
/// when it's the entry this process wrote last, from that very write, and it knows where all its files
/// are. ❗ If it's another entry or another write, ours is over: the same bytes turning up later are
/// somebody's replay.
pub(crate) fn doubt_about_entry(held: Option<(&EntryMark, WriteCount)>) -> Option<MoveDoubt> {
    let written = &mut *LAST_WRITE.write_ignore_poison();
    match &written.last {
        Some(LastWrite::Entry(ours)) if Some((&ours.mark, ours.write_count)) == held => {
            (ours.unsure || ours.asking > 0).then_some(MoveDoubt::LastMoveUnclear)
        }
        Some(LastWrite::Entry(_)) => {
            written.last = None;
            Some(MoveDoubt::NotLatest)
        }
        _ if written.wrote_an_entry => Some(MoveDoubt::NotLatest),
        _ => Some(MoveDoubt::EarlierRun),
    }
}

/// Of the files of the entry `mark` names, each by its two spellings: whether it left its place since
/// the cut. All `false` for an entry this process didn't write last.
pub(crate) fn left_the_entry<'a>(mark: &EntryMark, files: impl Iterator<Item = (&'a String, &'a String)>) -> Vec<bool> {
    let last = &LAST_WRITE.read_ignore_poison().last;
    let places = match last {
        Some(LastWrite::Entry(ours)) if ours.mark == *mark => Some(&ours.places),
        _ => None,
    };
    files
        .map(|(path, row)| places.is_some_and(|places| places.has_left(path) || places.has_left(row)))
        .collect()
}

/// Nobody could say whether some of the entry's files moved: the next paste of it asks first.
pub(crate) fn entry_is_unsure(mark: &EntryMark) {
    if let Some(LastWrite::Entry(ours)) = &mut LAST_WRITE.write_ignore_poison().last
        && ours.mark == *mark
    {
        ours.unsure = true;
    }
}

/// A move of the entry stopped, and its source is asked what stayed. ❗ From the terminal event on: the
/// answer can take a phone minutes. [`entry_is_known`] follows.
pub(crate) fn entry_is_asked_about(mark: &EntryMark) {
    if let Some(LastWrite::Entry(ours)) = &mut LAST_WRITE.write_ignore_poison().last
        && ours.mark == *mark
    {
        ours.asking += 1;
    }
}

/// The source answered, or can't ([`entry_is_unsure`] comes first then).
pub(crate) fn entry_is_known(mark: &EntryMark) {
    if let Some(LastWrite::Entry(ours)) = &mut LAST_WRITE.write_ignore_poison().last
        && ours.mark == *mark
    {
        ours.asking = ours.asking.saturating_sub(1);
    }
}

/// A move took everything the entry `mark` names, so the entry is over. One written since stays.
pub(crate) fn use_up_entry(mark: &EntryMark) {
    let last = &mut LAST_WRITE.write_ignore_poison().last;
    if matches!(last, Some(LastWrite::Entry(ours)) if ours.mark == *mark) {
        *last = None;
    }
}

/// The clipboard is about to hold `rest` in place of the entry `mark` names. ❗ Only this process's
/// own last write hands its standing on: the rest of any other cut asks before it moves, as that did.
/// [`entry_rewritten`] follows once it's there.
pub(crate) fn hand_entry_on(mark: &EntryMark, rest: EntryMark) {
    if let Some(LastWrite::Entry(ours)) = &mut LAST_WRITE.write_ignore_poison().last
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
    let last = &mut LAST_WRITE.write_ignore_poison().last;
    if let Some(LastWrite::Entry(ours)) = last
        && ours.mark == *rest
    {
        if ours.write_count == before {
            ours.write_count = now;
        } else {
            *last = None;
        }
    }
}
