//! The paste-as-move of cut files (Explorer's Ctrl+X, Cmdr's own, or an entry of files on a server
//! or a phone, `remote.rs`), followed from the read to the move's end, so the clipboard then holds
//! what's left of the cut.
//!
//! - **Noted** by `read_clipboard_files` when it reads a cut (`note_read`), with what its end owes
//!   the clipboard (`commands/clipboard_rest.rs`).
//! - **Claimed** by the move that starts on exactly those paths (`claim_for_operation`, from
//!   `move_between_volumes`, beside the drop-folder claim).
//! - **Told** by the event sink which sources left their place (`note_gone`).
//! - **Settled** by `host_wiring::operations::terminal_effects` with how the move ended
//!   ([`MoveEnding`]): the cut is used up, or its rest goes back on the clipboard.
//!
//! ❗ Paths compare composed (NFC): a paste from a share names its files as the server spells them
//! (`stored_spellings`), which can be another Unicode form than the clipboard's.
//!
//! The same reports take a file off a cut that still waits for its paste, whichever operation moved or
//! deleted it (`state.rs`): F6, F8, a rename, a Retry.
//!
//! Portable, and pure up to the process-wide ledger.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{LazyLock, Mutex};

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::name_fold::composed;
use cmdr_operation_log::types::OperationId;
use cmdr_operations::FirstTry;

use super::remote::EntryMark;
use crate::ignore_poison::IgnorePoison;

/// A cut the clipboard carried at the last read: the app paths the frontend got (and sends back to
/// start the move), and what its end owes.
#[derive(Debug)]
struct MarkedCut<T> {
    app: HashSet<String>,
    /// Their names, for [`CutPastes::note_gone`].
    names: HashSet<String>,
    owed: T,
    /// What the last paste of this very cut brought, if that one was stopped.
    first_try: Option<FirstTry>,
}

impl<T> MarkedCut<T> {
    /// Whether `sources` are exactly its files, in any order.
    fn is_of(&self, sources: &[AppPathBuf]) -> bool {
        let got: HashSet<String> = sources.iter().map(|s| composed(&s.wire()).into_owned()).collect();
        self.app == got
    }
}

/// How an operation ended, as far as a cut needs it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MoveEnding {
    /// It completed and took every item it was given.
    TookEverything,
    /// It was canceled, it failed, or it left something out.
    LeftSome,
    /// It was canceled, and everything it had moved is back in its old place.
    PutBack,
}

/// What a move left of the cut it claimed.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CutEnd {
    /// Nothing: the cut is used up.
    UsedUp,
    /// Some of it, or all.
    Stopped {
        /// The paths the move reported as gone from their place, as its volume spells them, composed:
        /// ask through [`CutEnd::took`]. ❗ What has such a name now is somebody else's file, ❌ never
        /// part of the cut.
        gone: HashSet<String>,
        /// What it brought, when it was stopped and somebody vouches for that: the next paste of the same
        /// cut goes on from there.
        first_try: Option<FirstTry>,
    },
}

impl CutEnd {
    /// Whether the move reported `path` gone, in either Unicode form.
    pub(crate) fn took(&self, path: &str) -> bool {
        match self {
            Self::UsedUp => true,
            Self::Stopped { gone, .. } => gone.contains(&*composed(path)),
        }
    }

    /// Takes what the move brought, for the cut to keep.
    pub(crate) fn take_first_try(&mut self) -> Option<FirstTry> {
        match self {
            Self::UsedUp => None,
            Self::Stopped { first_try, .. } => first_try.take(),
        }
    }
}

/// One cut of files on a server or a phone, through every entry that held it or its rest. Two pastes
/// can read one entry before the first one's end replaces it, so the second's end has to find the entry
/// that's there now, and neither may name what the other took.
#[derive(Debug)]
struct EntryLine {
    /// Every entry of it so far.
    marks: Vec<EntryMark>,
    /// The one on the clipboard, or `None` once the cut is used up.
    now: Option<EntryMark>,
    /// The cut's paths that are off it for good.
    off: HashSet<String>,
    /// The ones nobody could ask about when a move of them ended: they may have moved.
    unsure: HashSet<String>,
}

/// How many cuts' lines to remember: a paste reads its entry seconds before the move ends, and few
/// cuts are under way at once.
const LINE_MEMORY: usize = 16;

/// The cut a paste may claim, and the moves that claimed one. `T` is what the end of the move owes
/// the clipboard.
#[derive(Debug)]
pub(crate) struct CutPastes<T> {
    marked: Option<MarkedCut<T>>,
    /// Operation id → what its end owes.
    claimed: HashMap<OperationId, T>,
    /// Operation id → the sources it reported gone.
    gone: HashMap<OperationId, HashSet<String>>,
    /// Operation id → what it brought, from its stop to its settle right after.
    tries: HashMap<OperationId, FirstTry>,
    /// The last few operations that ended before anything claimed for them, and how: the claim
    /// lands after the start returns, and a one-file rename can finish first (as
    /// `drop_in/folders.rs` meets it).
    ended_unclaimed: VecDeque<(OperationId, CutEnd)>,
    /// The cuts of server and phone files a move took something from, the newest last.
    lines: VecDeque<EntryLine>,
}

/// How many unclaimed endings to remember: far more than can race one claim.
const ENDED_MEMORY: usize = 64;

/// What a claim found.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Claimed<T> {
    /// The move doesn't take the noted cut.
    No,
    /// It does, and it's still running: its end settles it.
    Pending,
    /// It does, and it already ended: what that owes, and what it left.
    AlreadyEnded(T, CutEnd),
}

impl<T> Default for CutPastes<T> {
    fn default() -> Self {
        Self {
            marked: None,
            claimed: HashMap::new(),
            gone: HashMap::new(),
            tries: HashMap::new(),
            ended_unclaimed: VecDeque::new(),
            lines: VecDeque::new(),
        }
    }
}

/// A path's last name.
fn name_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

impl<T> CutPastes<T> {
    /// A clipboard read: remembers its paths when they're cut (`owed`), else
    /// forgets any earlier cut (the clipboard moved on). `first_try` is what the cut's last paste brought.
    pub(crate) fn note_read(&mut self, app: &[String], owed: Option<T>, first_try: Option<FirstTry>) {
        self.marked = owed.filter(|_| !app.is_empty()).map(|owed| MarkedCut {
            app: app.iter().map(|path| composed(path).into_owned()).collect(),
            names: app.iter().map(|path| composed(name_of(path)).into_owned()).collect(),
            owed,
            first_try,
        });
    }

    /// What a paste of `sources` that's about to start goes on from: they're exactly the noted cut.
    pub(crate) fn goes_on_from(&self, sources: &[AppPathBuf]) -> Option<FirstTry> {
        let marked = self.marked.as_ref().filter(|marked| marked.is_of(sources))?;
        marked.first_try.clone()
    }

    /// Whether `operation_id` is or may be a move of a cut, so what it brought matters.
    fn may_be_of_a_cut(&self, operation_id: &OperationId) -> bool {
        self.claimed.contains_key(operation_id) || self.marked.is_some()
    }

    /// A move started on `sources`: it claims the noted cut when it moves exactly those paths
    /// (any order).
    pub(crate) fn claim(&mut self, operation_id: &OperationId, sources: &[AppPathBuf]) -> Claimed<T> {
        let Some(marked) = &self.marked else {
            return Claimed::No;
        };
        if !marked.is_of(sources) {
            return Claimed::No;
        }
        let Some(marked) = self.marked.take() else {
            return Claimed::No;
        };
        if let Some(i) = self.ended_unclaimed.iter().position(|(id, _)| id == operation_id) {
            let Some((_, end)) = self.ended_unclaimed.remove(i) else {
                return Claimed::No;
            };
            return Claimed::AlreadyEnded(marked.owed, end);
        }
        self.claimed.insert(operation_id.clone(), marked.owed);
        Claimed::Pending
    }

    /// The operation reported `source` gone from its place, in whichever spelling its volume uses.
    /// Kept only for an operation that claimed a cut, or may still claim the noted one, which its
    /// sources' names tell well enough: every other operation reports here too.
    pub(crate) fn note_gone(&mut self, operation_id: &OperationId, source: &str) {
        let of_the_cut = self.claimed.contains_key(operation_id)
            || self
                .marked
                .as_ref()
                .is_some_and(|marked| marked.names.contains(&*composed(name_of(source))));
        if of_the_cut {
            self.gone
                .entry(operation_id.clone())
                .or_default()
                .insert(composed(source).into_owned());
        }
    }

    /// The operation ended: what it owes, and what it left of the cut it claimed. An operation
    /// nothing claimed yet is remembered for a claim still on its way.
    pub(crate) fn settle(&mut self, operation_id: &OperationId, ending: MoveEnding) -> Option<(T, CutEnd)> {
        let gone = self.gone.remove(operation_id).unwrap_or_default();
        let first_try = self.tries.remove(operation_id);
        let end = match ending {
            MoveEnding::TookEverything => CutEnd::UsedUp,
            MoveEnding::LeftSome => CutEnd::Stopped { gone, first_try },
            MoveEnding::PutBack => CutEnd::Stopped {
                gone: HashSet::new(),
                first_try: None,
            },
        };
        let Some(owed) = self.claimed.remove(operation_id) else {
            if self.ended_unclaimed.len() == ENDED_MEMORY {
                self.ended_unclaimed.pop_front();
            }
            self.ended_unclaimed.push_back((operation_id.clone(), end));
            return None;
        };
        Some((owed, end))
    }

    fn line_of(&mut self, mark: &EntryMark) -> &mut EntryLine {
        let at = match self.lines.iter().position(|line| line.marks.contains(mark)) {
            Some(at) => at,
            None => {
                if self.lines.len() == LINE_MEMORY {
                    self.lines.pop_front();
                }
                self.lines.push_back(EntryLine {
                    marks: vec![*mark],
                    now: Some(*mark),
                    off: HashSet::new(),
                    unsure: HashSet::new(),
                });
                self.lines.len() - 1
            }
        };
        &mut self.lines[at]
    }

    /// `paths` are off the cut the entry `mark` belongs to.
    fn take_off(&mut self, mark: &EntryMark, paths: impl IntoIterator<Item = String>) {
        self.line_of(mark).off.extend(paths);
    }

    /// `paths` without what's off the cut the entry `mark` belongs to.
    fn still_on(&self, mark: &EntryMark, mut paths: Vec<String>) -> Vec<String> {
        if let Some(line) = self.lines.iter().find(|line| line.marks.contains(mark)) {
            paths.retain(|path| !line.off.contains(path));
        }
        paths
    }

    /// Nobody knows of `paths` whether they moved, and of the cut's others somebody does.
    fn note_unsure(&mut self, mark: &EntryMark, paths: impl IntoIterator<Item = String>) {
        self.line_of(mark).unsure = paths.into_iter().collect();
    }

    /// The ones of `paths` nobody knew about.
    fn unsure_of(&self, mark: &EntryMark, paths: &[String]) -> Vec<String> {
        let line = self.lines.iter().find(|line| line.marks.contains(mark));
        line.map_or_else(Vec::new, |line| {
            paths
                .iter()
                .filter(|path| line.unsure.contains(*path))
                .cloned()
                .collect()
        })
    }

    /// The entry that holds what's left of `mark`'s cut now, or `None` once it's used up.
    fn entry_now(&self, mark: &EntryMark) -> Option<EntryMark> {
        match self.lines.iter().find(|line| line.marks.contains(mark)) {
            Some(line) => line.now,
            None => Some(*mark),
        }
    }

    /// `rest` takes the place of the entry `held`, or nothing does. Whether `held` was still the one
    /// there: another paste's end may have come first.
    fn hand_line_on(&mut self, held: &EntryMark, rest: Option<EntryMark>) -> bool {
        let line = self.line_of(held);
        if line.now != Some(*held) {
            return false;
        }
        line.now = rest;
        line.marks.extend(rest);
        true
    }
}

/// What the end of a paste-as-move does for the clipboard. ❗ Never blocks: it runs on the
/// operation's terminal event, so whatever asks a disk, a server, or the OS runs elsewhere. The move
/// is named for the word that its rest is on the clipboard.
pub(crate) type Owed = Box<dyn FnOnce(&OperationId, CutEnd) + Send>;

static CUT_PASTES: LazyLock<Mutex<CutPastes<Owed>>> = LazyLock::new(|| Mutex::new(CutPastes::default()));

/// [`CutPastes::note_read`] on the process-wide ledger.
pub(crate) fn note_read(app: &[String], owed: Option<Owed>, first_try: Option<FirstTry>) {
    CUT_PASTES.lock_ignore_poison().note_read(app, owed, first_try);
}

/// [`CutPastes::goes_on_from`] on the process-wide ledger.
pub(crate) fn goes_on_from(sources: &[AppPathBuf]) -> Option<FirstTry> {
    CUT_PASTES.lock_ignore_poison().goes_on_from(sources)
}

/// The operation was stopped, and [`settle_for_operation`] follows at once: `brought` answers what it
/// brought, which costs it a walk over all of that, so it's asked only for a move that may be a cut's.
pub(crate) fn note_first_try(operation_id: &OperationId, brought: impl FnOnce() -> Option<FirstTry>) {
    if !CUT_PASTES.lock_ignore_poison().may_be_of_a_cut(operation_id) {
        return;
    }
    if let Some(first_try) = brought() {
        CUT_PASTES
            .lock_ignore_poison()
            .tries
            .insert(operation_id.clone(), first_try);
    }
}

/// [`CutPastes::claim`] on the process-wide ledger; a move that already ended settles here.
/// Returns whether it claimed the cut.
pub(crate) fn claim_for_operation(operation_id: &OperationId, sources: &[AppPathBuf]) -> bool {
    let claimed = CUT_PASTES.lock_ignore_poison().claim(operation_id, sources);
    if matches!(claimed, Claimed::No) {
        return false;
    }
    // ❗ Before the end can put the rest back as a cut.
    super::state::hand_over_cut_files(operation_id, sources);
    super::state::forget_first_try();
    if let Claimed::AlreadyEnded(owed, end) = claimed {
        owed(operation_id, end);
    }
    true
}

/// [`CutPastes::note_gone`] on the process-wide ledger, and off the cut that waits, whoever moves it.
pub(crate) fn note_gone(operation_id: &OperationId, source: &str) {
    super::state::note_left(Some(operation_id), source);
    CUT_PASTES.lock_ignore_poison().note_gone(operation_id, source);
}

/// What was at `place` went to the trash outside any operation that reports it (the single trash):
/// it's off a waiting cut.
pub(crate) fn note_moved_away(place: &str) {
    note_left_for_good(place);
    shrink_waiting_cut();
}

/// [`note_moved_away`] for an operation that says it item by item and then settles (a rename, a
/// rollback): [`shrink_waiting_cut`] follows once.
pub(crate) fn note_left_for_good(place: &str) {
    super::state::note_left(None, place);
}

/// The clipboard names only what's still on the waiting cut, where other apps read its mark.
pub(crate) fn shrink_waiting_cut() {
    if let Some((was, rest)) = super::state::shrunk_cut() {
        // ❗ A unit test's clipboard is in memory. The computer's own never held its cut, which Windows' arm
        // rightly reads as "the clipboard moved on" and ends the cut. `platform/windows.rs`'s CI test
        // covers the real one.
        if cfg!(test) {
            return;
        }
        super::platform::take_off_cut(was, rest);
    }
}

/// [`CutPastes::note_unsure`] on the process-wide ledger.
pub(crate) fn note_unsure(mark: &EntryMark, paths: impl IntoIterator<Item = String>) {
    CUT_PASTES.lock_ignore_poison().note_unsure(mark, paths);
}

/// [`CutPastes::unsure_of`] on the process-wide ledger.
pub(crate) fn unsure_of(mark: &EntryMark, paths: &[String]) -> Vec<String> {
    CUT_PASTES.lock_ignore_poison().unsure_of(mark, paths)
}

/// [`CutPastes::take_off`] on the process-wide ledger.
pub(crate) fn take_off(mark: &EntryMark, paths: impl IntoIterator<Item = String>) {
    CUT_PASTES.lock_ignore_poison().take_off(mark, paths);
}

/// [`CutPastes::still_on`] on the process-wide ledger.
pub(crate) fn still_on(mark: &EntryMark, paths: Vec<String>) -> Vec<String> {
    CUT_PASTES.lock_ignore_poison().still_on(mark, paths)
}

/// [`CutPastes::entry_now`] on the process-wide ledger.
pub(crate) fn entry_now(mark: &EntryMark) -> Option<EntryMark> {
    CUT_PASTES.lock_ignore_poison().entry_now(mark)
}

/// [`CutPastes::hand_line_on`] on the process-wide ledger.
pub(crate) fn hand_line_on(held: &EntryMark, rest: Option<EntryMark>) -> bool {
    CUT_PASTES.lock_ignore_poison().hand_line_on(held, rest)
}

/// [`CutPastes::settle`] on the process-wide ledger, then what the end owes.
pub(crate) fn settle_for_operation(operation_id: &OperationId, ending: MoveEnding) {
    if ending == MoveEnding::PutBack {
        super::state::note_put_back(operation_id);
    } else if super::state::note_settled(operation_id) {
        shrink_waiting_cut();
    }
    let settled = CUT_PASTES.lock_ignore_poison().settle(operation_id, ending);
    if let Some((owed, end)) = settled {
        owed(operation_id, end);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// POSIX-shaped app paths on every host: the ledger compares text, whatever its flavor.
    fn app(paths: &[&str]) -> Vec<AppPathBuf> {
        paths
            .iter()
            .map(|p| AppPathBuf::parse(p, cmdr_fs::app_path::PathFlavor::Posix).expect("an app path"))
            .collect()
    }

    fn texts(paths: &[&str]) -> Vec<String> {
        paths.iter().map(|p| (*p).to_string()).collect()
    }

    /// What the end owes, as the ledger sees it: something it only carries.
    const OWED: &str = "the rest";

    fn noted(paths: &[&str]) -> CutPastes<&'static str> {
        let mut ledger = CutPastes::default();
        ledger.note_read(&texts(paths), Some(OWED), None);
        ledger
    }

    fn op(id: &str) -> OperationId {
        OperationId::from_wire(id)
    }

    fn stopped(gone: &[&str]) -> CutEnd {
        CutEnd::Stopped {
            gone: texts(gone).into_iter().collect(),
            first_try: None,
        }
    }

    #[test]
    fn a_move_of_the_cut_paths_claims_them_and_settles_with_what_it_owes() {
        let mut ledger = noted(&["/a/x", "/a/y"]);
        assert_eq!(ledger.claim(&op("op-1"), &app(&["/a/y", "/a/x"])), Claimed::Pending);
        assert_eq!(
            ledger.settle(&op("op-1"), MoveEnding::TookEverything),
            Some((OWED, CutEnd::UsedUp))
        );
        assert_eq!(
            ledger.settle(&op("op-1"), MoveEnding::TookEverything),
            None,
            "settles once"
        );
    }

    #[test]
    fn a_move_of_other_paths_claims_nothing() {
        let mut ledger = noted(&["/a/x", "/a/y"]);
        assert_eq!(
            ledger.claim(&OperationId::from_wire("op-1"), &app(&["/a/x"])),
            Claimed::No
        );
        assert_eq!(
            ledger.claim(&OperationId::from_wire("op-2"), &app(&["/a/x", "/a/y"])),
            Claimed::Pending,
            "the cut stays claimable"
        );
    }

    #[test]
    fn a_copy_on_the_clipboard_is_nothing_to_claim() {
        let mut ledger = noted(&["/a/x"]);
        ledger.note_read(&texts(&["/a/x"]), None, None);
        assert_eq!(
            ledger.claim(&OperationId::from_wire("op-1"), &app(&["/a/x"])),
            Claimed::No
        );
    }

    #[test]
    fn one_cut_is_claimed_by_one_move() {
        let mut ledger = noted(&["/a/x"]);
        assert_eq!(
            ledger.claim(&OperationId::from_wire("op-1"), &app(&["/a/x"])),
            Claimed::Pending
        );
        assert_eq!(
            ledger.claim(&OperationId::from_wire("op-2"), &app(&["/a/x"])),
            Claimed::No
        );
    }

    /// Whatever the move reported before its claim landed counts too.
    #[test]
    fn a_move_that_stopped_says_what_it_took() {
        let mut ledger = noted(&["/a/x", "/a/y", "/a/z"]);
        ledger.note_gone(&op("op-1"), "/a/x");
        assert_eq!(
            ledger.claim(&op("op-1"), &app(&["/a/x", "/a/y", "/a/z"])),
            Claimed::Pending
        );
        ledger.note_gone(&op("op-1"), "/a/y");
        ledger.note_gone(&op("op-2"), "/b/other");
        assert_eq!(
            ledger.settle(&op("op-1"), MoveEnding::LeftSome),
            Some((OWED, stopped(&["/a/x", "/a/y"])))
        );
    }

    /// A rollback that undid everything put the files back where they were cut.
    #[test]
    fn a_move_put_back_took_nothing() {
        let mut ledger = noted(&["/a/x"]);
        assert_eq!(ledger.claim(&op("op-1"), &app(&["/a/x"])), Claimed::Pending);
        ledger.note_gone(&op("op-1"), "/a/x");
        assert_eq!(
            ledger.settle(&op("op-1"), MoveEnding::PutBack),
            Some((OWED, stopped(&[])))
        );
    }

    /// A one-file rename can end before its start returns and claims.
    #[test]
    fn a_move_that_ended_before_its_claim_settles_at_the_claim() {
        let mut ledger = noted(&["/a/x"]);
        assert_eq!(ledger.settle(&op("op-1"), MoveEnding::TookEverything), None);
        assert_eq!(
            ledger.claim(&op("op-1"), &app(&["/a/x"])),
            Claimed::AlreadyEnded(OWED, CutEnd::UsedUp)
        );

        let mut ledger = noted(&["/a/x", "/a/y"]);
        ledger.note_gone(&op("op-2"), "/a/x");
        assert_eq!(ledger.settle(&op("op-2"), MoveEnding::LeftSome), None);
        assert_eq!(
            ledger.claim(&op("op-2"), &app(&["/a/x", "/a/y"])),
            Claimed::AlreadyEnded(OWED, stopped(&["/a/x"]))
        );
    }
}
