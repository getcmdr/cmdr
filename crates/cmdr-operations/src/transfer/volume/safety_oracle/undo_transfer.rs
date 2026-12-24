//! Clauses U1–U3: what an undo of a copy or move may do, off what the disk
//! held around the operation it undoes and around the undo itself. The
//! contract: `crates/cmdr-operation-log/DETAILS.md` § "The two data-safety
//! guards". Clause 1 holds besides, with nothing authorized: a removed copy's
//! original must still be somewhere (#518).

use super::super::snapshot::{NameClass, Node, Snapshot, name_class};
use super::messages::{UNDO_LEFT_UNSAID, UNDO_NOT_WHOLE, UNDO_TOUCHED_OTHERS};
use super::{Ctx, Transfer, describe, scene};

/// An undo of one transfer through the operation log.
#[derive(Clone)]
pub(crate) struct UndoTransferAct {
    /// The one volume it acted on.
    pub(crate) volume: String,
    /// The transfer it undoes.
    pub(crate) asked: Transfer,
    /// What the volume held right before that transfer.
    pub(crate) before: Snapshot,
    /// And right after it settled.
    pub(crate) after: Snapshot,
    /// Whether nothing else ran in between. ❌ Never read off equal snapshots: a
    /// copy over the landed file leaves the same bytes in another file, which an
    /// undo rightly keeps.
    pub(crate) right_after: bool,
    /// How many items the undo says it left alone.
    pub(crate) skipped: u64,
    /// Whether the log refused the undo, so nothing may have changed.
    pub(crate) refused: bool,
    /// The undo's own reasons, for a failure message.
    pub(crate) said: String,
}

/// Without the two snapshots, which a failure message lists on its own.
impl std::fmt::Debug for UndoTransferAct {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UndoTransferAct")
            .field("asked", &self.asked)
            .field("skipped", &self.skipped)
            .field("refused", &self.refused)
            .field("said", &self.said)
            .finish_non_exhaustive()
    }
}

impl UndoTransferAct {
    /// Whether the transfer put `path` there: it wasn't there, or not like that, before.
    fn placed(&self, path: &str) -> bool {
        let landed = self.after.get(&self.volume, path);
        landed.is_some() && !same(landed, self.before.get(&self.volume, path))
    }

    /// Whether the transfer took `path` away from where it was.
    fn took(&self, path: &str) -> bool {
        self.before.get(&self.volume, path).is_some() && self.after.get(&self.volume, path).is_none()
    }

    /// Whether `path` is a folder the undo had to make again for something it
    /// brought home: it was there before the transfer, something the transfer
    /// took is back in it, and it went by another hand since (the restore makes
    /// its target's parent first, `cmdr-operation-log/DETAILS.md` § "Per-kind inverse table").
    fn made_for_a_return(&self, path: &str, after: &Snapshot) -> bool {
        let was_a_folder = matches!(self.before.get(&self.volume, path), Some(Node::Dir));
        let is_one = matches!(after.get(&self.volume, path), Some(Node::Dir));
        was_a_folder && is_one && after.under(&self.volume, path).any(|(under, _)| self.took(under))
    }

    /// Whether `path` sits in a folder `of` answers for: what's been added to a
    /// moved folder since goes home with it.
    fn in_a_folder(&self, path: &str, of: impl Fn(&Self, &str) -> bool) -> bool {
        self.asked.is_move && path.match_indices('/').any(|(at, _)| at > 0 && of(self, &path[..at]))
    }
}

/// One entry, unchanged: a folder that's still one, or a file with the same bytes.
fn same(one: Option<&Node>, other: Option<&Node>) -> bool {
    match (one, other) {
        (None, None) | (Some(Node::Dir), Some(Node::Dir)) => true,
        (Some(one), Some(other)) => one.bytes().is_some() && one.bytes() == other.bytes(),
        _ => false,
    }
}

/// Asserts U1, U2, and U3 over `before` → `after`, the undo's own step.
pub(super) fn assert_undone(before: &Snapshot, after: &Snapshot, undo: &UndoTransferAct, ctx: &Ctx<'_>) {
    let volume = undo.volume.as_str();
    // U1. What went, or changed: the transfer put it there, it's as the transfer
    // left it, and it's gone, never rewritten in place.
    for (path, node) in before.entries(volume) {
        let now = after.get(volume, path);
        if same(Some(node), now) || name_class(path) == NameClass::Scratch {
            continue;
        }
        let its_own = undo.placed(path) && same(Some(node), undo.after.get(volume, path));
        let carried = undo.in_a_folder(path, UndoTransferAct::placed);
        assert!(
            !undo.refused && now.is_none() && (its_own || carried),
            "{UNDO_TOUCHED_OTHERS}: {volume}:{path} was {}, is {}\n  after:{}",
            describe(Some(node)),
            describe(now),
            scene(after, ctx)
        );
    }
    // And what's new: only something a move took, back where it was.
    for (path, node) in after.entries(volume) {
        if before.get(volume, path).is_some() || name_class(path) == NameClass::Scratch {
            continue;
        }
        let home = undo.took(path) && same(Some(node), undo.before.get(volume, path));
        let on_the_way = home || undo.in_a_folder(path, UndoTransferAct::took) || undo.made_for_a_return(path, after);
        assert!(
            !undo.refused && undo.asked.is_move && on_the_way,
            "{UNDO_TOUCHED_OTHERS}: {volume}:{path} is new, {}\n  after:{}",
            describe(Some(node)),
            scene(after, ctx)
        );
    }
    if undo.refused {
        return;
    }
    // U2. Undone at once, everything is as it was before the transfer.
    if undo.right_after {
        let all = undo.before.entries(volume).chain(after.entries(volume));
        for (path, _) in all {
            let (was, now) = (undo.before.get(volume, path), after.get(volume, path));
            assert!(
                same(was, now),
                "{UNDO_NOT_WHOLE}: {volume}:{path} was {} before the operation, is {}\n  after:{}",
                describe(was),
                describe(now),
                scene(after, ctx)
            );
        }
    }
    // U3. Later, everything of the transfer's that's still as it left it goes,
    // or is counted.
    if undo.skipped == 0 {
        for (path, node) in before.entries(volume) {
            let its_own = undo.placed(path) && node.bytes().is_some() && same(Some(node), undo.after.get(volume, path));
            assert!(
                !its_own || after.get(volume, path).is_none(),
                "{UNDO_LEFT_UNSAID}: {volume}:{path} ({}) is still there, and the undo counts nothing skipped\n  after:{}",
                describe(Some(node)),
                scene(after, ctx)
            );
        }
    }
}

#[cfg(test)]
#[path = "undo_transfer_tests.rs"]
mod tests;
