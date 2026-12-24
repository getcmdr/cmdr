//! Clauses U1–U3: what an undo of a copy or move may do, off what the disk
//! held around the operation it undoes and around the undo itself. The
//! contract: `crates/cmdr-operation-log/DETAILS.md` § "The two data-safety
//! guards". Clause 1 holds besides, with nothing authorized: a removed copy's
//! original must still be somewhere (#518).

use super::super::snapshot::{NameClass, Node, Snapshot, name_class};
use super::landing::{may_land, same};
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
    /// Whether it was undone before: what it takes on then is only what the
    /// earlier undo left, and a later step may have put the rest there again.
    pub(crate) again: bool,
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

    /// Whether `path` sits in a folder the move placed: what's been added to a
    /// moved folder since goes home with it.
    fn in_a_moved_folder(&self, path: &str) -> bool {
        self.asked.is_move
            && path
                .match_indices('/')
                .any(|(at, _)| at > 0 && self.placed(&path[..at]))
    }

    /// Every place the thing at `path` may have come from: where the picked item
    /// that landed there was, or the same place in a folder that landed above it.
    fn homes(&self, path: &str) -> Vec<String> {
        let cuts = path.match_indices('/').map(|(at, _)| at).filter(|&at| at > 0);
        let mut homes = Vec::new();
        for (landed, inside) in cuts.chain([path.len()]).map(|at| path.split_at(at)) {
            for root in &self.asked.sources {
                for (source, node) in self.before.under(&self.asked.source_volume, root) {
                    if may_land(&self.asked, root, source, matches!(node, Node::Dir), landed) {
                        homes.push(format!("{source}{inside}"));
                    }
                }
            }
        }
        homes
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
        // What a move carried is back where it came from: ❌ never "somewhere",
        // which another copy of it answers for.
        let home = || {
            !undo.asked.is_move
                || undo
                    .homes(path)
                    .iter()
                    .any(|at| same(after.get(volume, at), Some(node)))
        };
        assert!(
            !undo.refused && now.is_none() && (its_own || undo.in_a_moved_folder(path)) && home(),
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
        let carried = || {
            before.entries(volume).any(|(was, held)| {
                same(Some(held), Some(node))
                    && after.get(volume, was).is_none()
                    && undo.homes(was).iter().any(|at| at == path)
            })
        };
        let on_the_way = home || undo.made_for_a_return(path, after) || carried();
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
    if undo.again {
        return;
    }
    // U3. Later, everything of the transfer's that's still as it left it goes,
    // or is counted: a copy's file by file, a move's by the folder it renamed.
    let its_own = |path: &str, node: &Node| undo.placed(path) && same(Some(node), undo.after.get(volume, path));
    let left: Vec<&str> = before
        .entries(volume)
        .filter(|(path, node)| node.bytes().is_some() && its_own(path, node) && after.get(volume, path).is_some())
        .map(|(path, _)| path)
        .collect();
    let counted = undo.skipped >= left.len() as u64 || (undo.asked.is_move && undo.skipped > 0);
    assert!(
        counted,
        "{UNDO_LEFT_UNSAID}: {left:?} on {volume} are still there, and the undo counts {} skipped\n  after:{}",
        undo.skipped,
        scene(after, ctx)
    );
    if undo.skipped > 0 {
        return;
    }
    for (path, node) in before.entries(volume) {
        let empty = after.under(volume, path).count() == 1;
        assert!(
            !(matches!(node, Node::Dir) && its_own(path, node) && empty),
            "{UNDO_LEFT_UNSAID}: the empty folder {volume}:{path} is still there, and the undo counts nothing skipped\n  after:{}",
            scene(after, ctx)
        );
    }
}

#[cfg(test)]
#[path = "undo_transfer_tests.rs"]
mod tests;
