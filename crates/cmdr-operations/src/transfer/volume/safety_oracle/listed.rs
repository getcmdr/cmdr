//! What an operation that carries on past a failure says it couldn't transfer
//! (`NotTransferred`), held to its word: each listed item is still at its source byte for byte, its
//! place at the destination is as it was, and the list itself is true. Clauses 13 and 14, and what
//! clause 4 asks no landing of.

use std::collections::BTreeSet;

use super::super::snapshot::{Node, Snapshot, archive_of, is_at_or_under};
use super::landing::same;
use super::messages::{LIST_UNTRUE, LISTED_NOT_KEPT};
use super::plan::rename_pick::may_be_a_rename_pick;
use super::plan::{Fate, Plan, effective_policy, join, leaf, meets_a_picked_item, parent};
use super::{Ctx, Outcome, Transfer, describe, scene};
use crate::types::{ConflictResolution, NotSureItem, NotTransferred, NotTransferredItem};
use cmdr_fs::name_fold::{composed, differ_only_in_form};

/// The list on a terminal event.
#[derive(Clone, Copy)]
pub(super) struct Listed<'a>(Option<&'a NotTransferred>);

impl<'a> Listed<'a> {
    pub(super) fn on(outcome: Outcome<'a>) -> Self {
        Self(match outcome {
            Outcome::Complete(event) => event.not_transferred.as_ref(),
            Outcome::Failed(event) => event.not_transferred.as_ref(),
            Outcome::Cancelled(event) => event.not_transferred.as_ref(),
            Outcome::NoOperation | Outcome::Silent => None,
        })
    }

    fn items(self) -> &'a [NotTransferredItem] {
        self.0.map_or(&[], |list| &list.items)
    }

    /// How many files it says these are.
    pub(super) fn files(self) -> usize {
        self.0.map_or(0, |list| list.files)
    }

    /// Whether the source at `path` is a listed item, or in one.
    pub(super) fn covers(self, path: &str) -> bool {
        self.items().iter().any(|item| is_at_or_under(path, &item.path))
    }

    /// Whether something at or under `root` is listed.
    pub(super) fn reaches_into(self, root: &str) -> bool {
        self.items().iter().any(|item| is_at_or_under(&item.path, root))
    }
}

/// Clauses 13 and 14, on every ending that has a list. ❗ An operation that wasn't told to carry on has
/// none: it stops at its first failure.
pub(super) fn assert_list_is_true(
    before: &Snapshot,
    after: &Snapshot,
    transfer: &Transfer,
    plan: &Plan<'_>,
    listed: Listed<'_>,
    ctx: &Ctx<'_>,
) {
    let Some(list) = listed.0 else { return };
    assert!(
        transfer.carries_on,
        "{LIST_UNTRUE}: it was to stop at its first failure, and lists {list:?}\n  after:{}",
        scene(after, ctx)
    );
    for item in &list.items {
        assert_kept(before, after, transfer, item, ctx);
    }
    assert!(
        list.not_sure.is_empty() || !matches!(ctx.outcome, Outcome::Complete(_)),
        "{LIST_UNTRUE}: it finished, and isn't sure of {:?}\n  after:{}",
        list.not_sure,
        scene(after, ctx)
    );
    for item in &list.not_sure {
        assert_in_doubt(before, after, transfer, item, ctx);
    }
    let counted: usize = list.items.iter().map(|item| item.files).sum();
    let named = files_in(before, transfer, list);
    assert!(
        (list.files > 0 || !list.not_sure.is_empty()) && counted == list.files && list.files <= named,
        "{LIST_UNTRUE}: it counts {} files, its items {counted}, and they hold {named}: {list:?}\n  after:{}",
        list.files,
        scene(after, ctx)
    );
    if let Outcome::Complete(event) = ctx.outcome {
        assert!(
            event.files_skipped >= list.files,
            "{LIST_UNTRUE}: {} files failed, and it says {} of them stayed\n  after:{}",
            list.files,
            event.files_skipped,
            scene(after, ctx)
        );
    }
    for item in list.items.iter().filter(|item| item.is_folder && !item.holds_uncounted) {
        let held = held_in(before, transfer, &item.path);
        assert!(
            item.files == held,
            "{LIST_UNTRUE}: it says it counted {item:?}, which holds {held} files\n  after:{}",
            scene(after, ctx)
        );
    }
    for item in &list.items {
        assert_original_as_said(before, after, transfer, plan, item, ctx);
    }
}

/// Clause 14 for an item nobody can tell about: it was there to be picked, it isn't among the failures,
/// and it's at its source as it was. ❗ Only a rename inside one volume, which takes the original
/// itself, may have put it at its place instead, whole.
fn assert_in_doubt(before: &Snapshot, after: &Snapshot, transfer: &Transfer, item: &NotSureItem, ctx: &Ctx<'_>) {
    let (from, into) = (&transfer.source_volume, &transfer.dest_volume);
    let is_whole_at = |volume: &str, root: &str| {
        let mut nodes = before.under(from, &item.path);
        nodes.all(|(path, node)| {
            let now = after.get(volume, &format!("{root}{}", &path[item.path.len()..]));
            same(now, Some(node))
        })
    };
    let is_renamed = transfer.is_move && from == into;
    let was_there = headed_for(before, transfer, &item.path).is_some() && before.get(from, &item.path).is_some();
    let has_failed = Listed::on(ctx.outcome).covers(&item.path);
    assert!(
        was_there && !has_failed,
        "{LIST_UNTRUE}: nobody picked {item:?}, or it's listed as failed too\n  after:{}",
        scene(after, ctx)
    );
    assert!(
        is_whole_at(from, &item.path) || (is_renamed && is_whole_at(into, &item.place)),
        "{LISTED_NOT_KEPT}: {from}:{} is nowhere whole, and the operation isn't sure of it\n  after:{}",
        item.path,
        scene(after, ctx)
    );
}

/// How many files the listed items hold, each once whatever other item it's in. An empty folder is one. A
/// rename counts items, so a list of its can say fewer.
fn files_in(before: &Snapshot, transfer: &Transfer, list: &NotTransferred) -> usize {
    let whole = |item: &&NotTransferredItem| {
        let holds_it = |other: &NotTransferredItem| other.path != item.path && is_at_or_under(&item.path, &other.path);
        !list.items.iter().any(holds_it)
    };
    let wholes: BTreeSet<&str> = list.items.iter().filter(whole).map(|item| &*item.path).collect();
    wholes.into_iter().map(|item| held_in(before, transfer, item)).sum()
}

/// How many files the source at `item` holds, 1 where none. What's in an archive rides the archive's file.
fn held_in(before: &Snapshot, transfer: &Transfer, item: &str) -> usize {
    let under = before.under(&transfer.source_volume, item);
    let files = under.filter(|(path, node)| node.bytes().is_some() && archive_of(path) == archive_of(item));
    files.count().max(1)
}

/// Where the source at `path` was headed: its place under its picked item's name.
fn headed_for(before: &Snapshot, transfer: &Transfer, path: &str) -> Option<String> {
    let root = transfer.sources.iter().find(|root| is_at_or_under(path, root))?;
    let wanted = format!("{}{}", join(&transfer.dest_folder, leaf(root)), &path[root.len()..]);
    let stored = before.find(&transfer.dest_volume, &wanted);
    Some(stored.map_or(wanted, |(stored, _)| stored))
}

/// Whether what stands at `mapped` after the step may be another item's doing, so it says nothing
/// about the one at `path`: a picked one that left or landed there, or a number another took.
fn is_shared(before: &Snapshot, transfer: &Transfer, path: &str, mapped: &str) -> bool {
    let one_name = |other: &str| {
        parent(other) == parent(mapped) && (other == mapped || differ_only_in_form(leaf(other), leaf(mapped)))
    };
    let mut picked = transfer
        .sources
        .iter()
        .flat_map(|root| before.under(&transfer.source_volume, root));
    meets_a_picked_item(transfer, path, mapped)
        || picked.any(|(other, node)| {
            other != path
                && headed_for(before, transfer, other).is_some_and(|place| {
                    let keeps_both = effective_policy(transfer) == ConflictResolution::Rename;
                    // A number goes on the name that's there, which can be the other form of this one.
                    let (mapped, numbered) = (composed(mapped), composed(&place));
                    let is_dir = matches!(node, Node::Dir);
                    one_name(&place) || (keeps_both && may_be_a_rename_pick(&mapped, &numbered, is_dir))
                })
        })
}

/// Clause 13 for one listed item: everything at or under it is at the source as it was, and nothing of
/// it reached the destination, where a file's place holds what it held.
fn assert_kept(before: &Snapshot, after: &Snapshot, transfer: &Transfer, item: &NotTransferredItem, ctx: &Ctx<'_>) {
    let (from, into) = (&transfer.source_volume, &transfer.dest_volume);
    for (path, node) in before.under(from, &item.path) {
        let now = after.get(from, path);
        assert!(
            same(now, Some(node)),
            "{LISTED_NOT_KEPT}: {from}:{path} was {}, is {}, and {} is listed as not transferred\n  after:{}",
            describe(Some(node)),
            describe(now),
            item.path,
            scene(after, ctx)
        );
        let Some(mapped) = headed_for(before, transfer, path) else {
            continue;
        };
        // A folder may have been made there before its own listing failed: clause 11's.
        if matches!(node, Node::Dir) || is_shared(before, transfer, path, &mapped) {
            continue;
        }
        let (was, now) = (before.get(into, &mapped), after.get(into, &mapped));
        assert!(
            same(was, now),
            "{LISTED_NOT_KEPT}: {into}:{mapped} was {}, is {}, and {path} is listed as not transferred\n  after:{}",
            describe(was),
            describe(now),
            scene(after, ctx)
        );
    }
}

/// Clause 14 for one listed item: it's one the person picked, and it says rightly whether something
/// that was at the destination before still has its name.
fn assert_original_as_said(
    before: &Snapshot,
    after: &Snapshot,
    transfer: &Transfer,
    plan: &Plan<'_>,
    item: &NotTransferredItem,
    ctx: &Ctx<'_>,
) {
    let mapped = headed_for(before, transfer, &item.path);
    let held = before.get(&transfer.source_volume, &item.path);
    let (Some(mapped), Some(held)) = (mapped, held) else {
        panic!(
            "{LIST_UNTRUE}: nobody picked {item:?}, or it wasn't there\n  after:{}",
            scene(after, ctx)
        );
    };
    // Only a picked item's kind can be unknown, where no scan told it and the disk wouldn't: a file, then.
    let nobody_could_tell = !item.is_folder && transfer.sources.contains(&item.path);
    assert!(
        matches!(held, Node::Dir) == item.is_folder || nobody_could_tell,
        "{LIST_UNTRUE}: {item:?} was {}\n  after:{}",
        describe(Some(held)),
        scene(after, ctx)
    );
    if transfer.lands_on_itself(&item.path) || is_shared(before, transfer, &item.path, &mapped) {
        return;
    }
    let stands = before.get(&transfer.dest_volume, &mapped).is_some();
    let was_to_be_replaced =
        (plan.files.iter()).any(|planned| planned.source == item.path && planned.fate == Fate::Overwrite);
    assert!(
        if item.original_stands {
            stands
        } else {
            !was_to_be_replaced
        },
        "{LIST_UNTRUE}: {item:?}, and before it {}:{mapped} was {}\n  after:{}",
        transfer.dest_volume,
        describe(before.get(&transfer.dest_volume, &mapped)),
        scene(after, ctx)
    );
}

#[cfg(test)]
#[path = "listed_tests.rs"]
mod tests;
