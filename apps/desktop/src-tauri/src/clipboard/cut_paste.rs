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
//! Portable and pure.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{LazyLock, Mutex};

use cmdr_fs::app_path::AppPathBuf;
use cmdr_operation_log::types::OperationId;

use crate::ignore_poison::IgnorePoison;

/// A cut the clipboard carried at the last read: the app paths the frontend got (and sends back to
/// start the move), and what its end owes.
#[derive(Debug)]
struct MarkedCut<T> {
    app: HashSet<String>,
    /// Their names, for [`CutPastes::note_gone`].
    names: HashSet<String>,
    owed: T,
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
        /// The paths the move reported as gone from their place, as its volume spells them. ❗ What has such a name now is
        /// somebody else's file, ❌ never part of the cut.
        gone: HashSet<String>,
    },
}

/// The cut a paste may claim, and the moves that claimed one. `T` is what the end of the move owes
/// the clipboard.
#[derive(Debug)]
pub(crate) struct CutPastes<T> {
    marked: Option<MarkedCut<T>>,
    /// Operation id → what its end owes.
    claimed: HashMap<OperationId, T>,
    /// Operation id → the sources it reported gone.
    gone: HashMap<OperationId, HashSet<String>>,
    /// The last few operations that ended before anything claimed for them, and how: the claim
    /// lands after the start returns, and a one-file rename can finish first (as
    /// `drop_in/folders.rs` meets it).
    ended_unclaimed: VecDeque<(OperationId, CutEnd)>,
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
            ended_unclaimed: VecDeque::new(),
        }
    }
}

/// A path's last name.
fn name_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

impl<T> CutPastes<T> {
    /// A clipboard read: remembers its paths when they're cut (`owed`), else
    /// forgets any earlier cut (the clipboard moved on).
    pub(crate) fn note_read(&mut self, app: &[String], owed: Option<T>) {
        self.marked = owed.filter(|_| !app.is_empty()).map(|owed| MarkedCut {
            app: app.iter().cloned().collect(),
            names: app.iter().map(|path| name_of(path).to_string()).collect(),
            owed,
        });
    }

    /// A move started on `sources`: it claims the noted cut when it moves exactly those paths
    /// (any order).
    pub(crate) fn claim(&mut self, operation_id: &OperationId, sources: &[AppPathBuf]) -> Claimed<T> {
        let Some(marked) = &self.marked else {
            return Claimed::No;
        };
        let got: HashSet<String> = sources.iter().map(|s| s.wire().into_owned()).collect();
        if marked.app != got {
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
                .is_some_and(|marked| marked.names.contains(name_of(source)));
        if of_the_cut {
            self.gone
                .entry(operation_id.clone())
                .or_default()
                .insert(source.to_string());
        }
    }

    /// The operation ended: what it owes, and what it left of the cut it claimed. An operation
    /// nothing claimed yet is remembered for a claim still on its way.
    pub(crate) fn settle(&mut self, operation_id: &OperationId, ending: MoveEnding) -> Option<(T, CutEnd)> {
        let gone = self.gone.remove(operation_id).unwrap_or_default();
        let end = match ending {
            MoveEnding::TookEverything => CutEnd::UsedUp,
            MoveEnding::LeftSome => CutEnd::Stopped { gone },
            MoveEnding::PutBack => CutEnd::Stopped { gone: HashSet::new() },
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
}

/// What the end of a paste-as-move does for the clipboard. ❗ Never blocks: it runs on the
/// operation's terminal event, so whatever asks a disk, a server, or the OS runs elsewhere.
pub(crate) type Owed = Box<dyn FnOnce(CutEnd) + Send>;

static CUT_PASTES: LazyLock<Mutex<CutPastes<Owed>>> = LazyLock::new(|| Mutex::new(CutPastes::default()));

/// [`CutPastes::note_read`] on the process-wide ledger.
pub(crate) fn note_read(app: &[String], owed: Option<Owed>) {
    CUT_PASTES.lock_ignore_poison().note_read(app, owed);
}

/// [`CutPastes::claim`] on the process-wide ledger; a move that already ended settles here.
/// Returns whether it claimed the cut.
pub(crate) fn claim_for_operation(operation_id: &OperationId, sources: &[AppPathBuf]) -> bool {
    let claimed = CUT_PASTES.lock_ignore_poison().claim(operation_id, sources);
    if matches!(claimed, Claimed::No) {
        return false;
    }
    // ❗ Before the end can put the rest back as a cut.
    super::state::hand_over_cut_files(sources);
    if let Claimed::AlreadyEnded(owed, end) = claimed {
        owed(end);
    }
    true
}

/// [`CutPastes::note_gone`] on the process-wide ledger.
pub(crate) fn note_gone(operation_id: &OperationId, source: &str) {
    CUT_PASTES.lock_ignore_poison().note_gone(operation_id, source);
}

/// [`CutPastes::settle`] on the process-wide ledger, then what the end owes.
pub(crate) fn settle_for_operation(operation_id: &OperationId, ending: MoveEnding) {
    let settled = CUT_PASTES.lock_ignore_poison().settle(operation_id, ending);
    if let Some((owed, end)) = settled {
        owed(end);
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
        ledger.note_read(&texts(paths), Some(OWED));
        ledger
    }

    fn op(id: &str) -> OperationId {
        OperationId::from_wire(id)
    }

    fn stopped(gone: &[&str]) -> CutEnd {
        CutEnd::Stopped {
            gone: texts(gone).into_iter().collect(),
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
        ledger.note_read(&texts(&["/a/x"]), None);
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
