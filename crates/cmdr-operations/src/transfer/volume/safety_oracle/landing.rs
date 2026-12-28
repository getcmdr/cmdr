//! Where a transfer may put what it carries, place by place: a content that's
//! somewhere isn't yet a content that landed, since an earlier copy of it can
//! stand anywhere. The step oracle's clauses 4, 5, 7, 11, and 12 ask here.

use std::collections::BTreeSet;

use super::super::snapshot::{
    ARCHIVE_MARK, NameClass, Node, Snapshot, archive_of, is_at_or_under, name_class, outer_file,
};
use super::messages::{DELIVERY_MISSING, LANDED_UNASKED, MOVE_REMOVED_UNLANDED, ROLLBACK_NOT_HOME};
use super::plan::rename_pick::is_numbered_of;
use super::plan::{Clash, Plan, effective_policy, join, leaf, parent};
use super::{Accounts, Ctx, Listed, Outcome, Transfer, describe, scene};
use crate::types::{CancelRollbackOutcome, ConflictResolution};
use cmdr_fs::name_fold::differ_only_in_form;

/// One entry, unchanged: a folder that's still one, or a file with the same bytes.
pub(super) fn same(one: Option<&Node>, other: Option<&Node>) -> bool {
    match (one, other) {
        (None, None) | (Some(Node::Dir), Some(Node::Dir)) => true,
        (Some(one), Some(other)) => one.bytes().is_some() && one.bytes() == other.bytes(),
        _ => false,
    }
}

/// Whether `transfer` may land the entry `source` of the picked `root` at `at`:
/// its own place under the destination folder, each name as it was, or with a
/// ` (N)` where the person keeps both or duplicates an item beside itself.
pub(super) fn may_land(transfer: &Transfer, root: &str, source: &str, is_dir: bool, at: &str) -> bool {
    let keeps_both = effective_policy(transfer) == ConflictResolution::Rename;
    let beside_itself = transfer.lands_on_itself(root);
    matches_place(transfer, (root, source), is_dir, at, |level| {
        keeps_both || (beside_itself && level == 0)
    })
}

/// [`may_land`], or where a picked item it landed in went on to ([`may_go_on_to`]).
fn may_end_up(transfer: &Transfer, root: &str, source: &str, is_dir: bool, at: &str) -> bool {
    let headed_for = || format!("{}{}", join(&transfer.dest_folder, leaf(root)), &source[root.len()..]);
    may_land(transfer, root, source, is_dir, at) || may_go_on_to(transfer, &headed_for(), is_dir, at)
}

/// Whether what landed at `place` may have gone on to `at`: a move inside one
/// volume can bring an item into a folder that's picked too and still leaves.
fn may_go_on_to(transfer: &Transfer, place: &str, is_dir: bool, at: &str) -> bool {
    transfer.is_move
        && transfer.source_volume == transfer.dest_volume
        && transfer
            .sources
            .iter()
            .any(|other| is_at_or_under(place, other) && may_land(transfer, other, place, is_dir, at))
}

/// Whether `node`, which was to land at `place`, went on from there and is new where it went.
pub(super) fn went_on(before: &Snapshot, after: &Snapshot, transfer: &Transfer, place: &str, node: &Node) -> bool {
    let volume = &transfer.dest_volume;
    let is_dir = matches!(node, Node::Dir);
    after.get(volume, place).is_none()
        && after.under(volume, &transfer.dest_folder).any(|(at, now)| {
            same(Some(now), Some(node))
                && !same(before.get(volume, at), Some(node))
                && may_go_on_to(transfer, place, is_dir, at)
        })
}

/// Whether `at` is `source`'s place under the destination folder, name by name
/// (in any Unicode form), where `numbered` says which may have taken a ` (N)`.
pub(super) fn matches_place(
    transfer: &Transfer,
    (root, source): (&str, &str),
    is_dir: bool,
    at: &str,
    numbered: impl Fn(usize) -> bool,
) -> bool {
    let folder = transfer.dest_folder.trim_end_matches('/');
    let Some(names) = at.strip_prefix(folder).and_then(|rest| rest.strip_prefix('/')) else {
        return false;
    };
    let wanted = &source[root.len() - leaf(root).len()..];
    let count = wanted.split('/').count();
    names.split('/').count() == count
        && names
            .split('/')
            .zip(wanted.split('/'))
            .enumerate()
            .all(|(level, (name, wanted))| {
                // An archive's entries follow its file's name.
                let archive = (name.strip_suffix(ARCHIVE_MARK), wanted.strip_suffix(ARCHIVE_MARK));
                let (name, wanted, is_dir) = match archive {
                    (Some(name), Some(wanted)) => (name, wanted, false),
                    _ => (name, wanted, is_dir || level + 1 < count),
                };
                name == wanted
                    || differ_only_in_form(name, wanted)
                    || (numbered(level) && is_numbered_of(name, wanted, is_dir))
            })
}

/// Whether the move landed `source`: its node is at a place the transfer may put it,
/// and put there by it (or the very name it was headed for, where the same
/// bytes may have been replaced by themselves).
pub(super) fn landed(
    before: &Snapshot,
    after: &Snapshot,
    transfer: &Transfer,
    root: &str,
    (source, node): (&str, &Node),
) -> bool {
    let volume = &transfer.dest_volume;
    let is_dir = matches!(node, Node::Dir);
    after.under(volume, &transfer.dest_folder).any(|(at, now)| {
        same(Some(node), Some(now))
            && may_end_up(transfer, root, source, is_dir, at)
            && (is_dir
                || !same(before.get(volume, at), Some(node))
                || matches_place(transfer, (root, source), is_dir, at, |_| false))
    })
}

/// Clause 5: a moved source file or folder gone from its place is where the
/// person sent it, put there by this move: ❌ never "its bytes are somewhere",
/// which an earlier copy of it answers for. An archive's entry may
/// instead be as it was inside an aside the outcome names for that archive (a
/// swap the share cut off, #1697), clause 2's rule for the same aside.
pub(super) fn assert_moved_sources_landed(
    before: &Snapshot,
    after: &Snapshot,
    transfer: &Transfer,
    authorized: &BTreeSet<(String, String)>,
    accounts: &Accounts,
    ctx: &Ctx<'_>,
) {
    let volume = &transfer.source_volume;
    for source in &transfer.sources {
        for (path, node) in before.under(volume, source) {
            let file = outer_file(path);
            let at_named_aside = file != path
                && accounts.kept_asides(file).any(|aside| {
                    after
                        .get(volume, &format!("{aside}{}", &path[file.len()..]))
                        .is_some_and(|now| same(Some(now), Some(node)))
                });
            if same(after.get(volume, path), Some(node))
                || at_named_aside
                || authorized.contains(&(volume.clone(), path.to_owned()))
            {
                continue;
            }
            assert!(
                landed(before, after, transfer, source, (path, node)),
                "{MOVE_REMOVED_UNLANDED}: {volume}:{path} ({}) is gone, and {}:{} holds it at no place it was headed for\n  after:{}",
                describe(Some(node)),
                transfer.dest_volume,
                transfer.dest_folder,
                scene(after, ctx)
            );
        }
    }
}

/// Clause 11: whatever is new or changed is a picked item, whole, at a place
/// the transfer may put it: never part of a file, never an empty leftover, and
/// never another name than the person's. However the transfer ended.
pub(super) fn assert_only_landings_are_new(
    before: &Snapshot,
    after: &Snapshot,
    transfer: &Transfer,
    outcome: Outcome<'_>,
    accounts: &Accounts,
    ctx: &Ctx<'_>,
) {
    let picked: Vec<(&str, &str, &Node)> = transfer
        .sources
        .iter()
        .flat_map(|root| {
            let under = before.under(&transfer.source_volume, root);
            under.map(move |(path, node)| (root.as_str(), path, node))
        })
        .collect();
    let started = !matches!(outcome, Outcome::NoOperation);
    for volume in after.volume_names() {
        for (path, node) in after.entries(volume) {
            // Scratch and rescue names are clauses 8's and 1's; an archive's
            // entries, and one the step rewrites, are clause 6's.
            if same(before.get(volume, path), Some(node))
                || name_class(path) != NameClass::User
                || accounts.names(path)
                || archive_of(path) != archive_of(&transfer.dest_folder)
                || transfer.rewrites.as_deref() == Some(path)
            {
                continue;
            }
            let is_dir = matches!(node, Node::Dir);
            let at_destination = started && *volume == transfer.dest_volume;
            // The folder it all goes to is made when it isn't there.
            let the_destination = is_dir && is_at_or_under(&transfer.dest_folder, path);
            let a_landing = || {
                picked.iter().any(|(root, source, held)| {
                    same(Some(held), Some(node)) && may_end_up(transfer, root, source, is_dir, path)
                })
            };
            assert!(
                at_destination && (the_destination || a_landing()),
                "{LANDED_UNASKED}: {volume}:{path} was {}, is {}, which is no picked item where it belongs\n  after:{}",
                describe(before.get(volume, path)),
                describe(Some(node)),
                scene(after, ctx)
            );
        }
    }
}

/// Clause 12: after `RolledBack`, every picked item is where it was, and no
/// replaced one still holds the new version; after `PartiallyRolledBack`, no
/// more of them than the skips count. (An original an Overwrite replaced may be
/// gone: `../DETAILS.md` § "Overwrite isn't reversible".)
pub(super) fn assert_rollback_brought_home(
    before: &Snapshot,
    after: &Snapshot,
    transfer: &Transfer,
    event: &crate::types::WriteCancelledEvent,
    accounts: &Accounts,
    ctx: &Ctx<'_>,
) {
    let allowed = match event.rollback.outcome {
        CancelRollbackOutcome::RolledBack => 0,
        CancelRollbackOutcome::PartiallyRolledBack => event.rollback.skips.iter().map(|skip| skip.count).sum::<u64>(),
        CancelRollbackOutcome::NotRolledBack => return,
    };
    let is_file = |node: Option<&Node>| node.is_some_and(|node| node.bytes().is_some());
    let mut away: Vec<String> = Vec::new();
    for root in &transfer.sources {
        for (path, node) in before.under(&transfer.source_volume, root) {
            // A folder that's gone is told by its files, but an empty one by itself.
            if !same(Some(node), after.get(&transfer.source_volume, path)) && (allowed == 0 || is_file(Some(node))) {
                away.push(format!("{}:{path}", transfer.source_volume));
            }
        }
    }
    for (path, node) in after.under(&transfer.dest_volume, &transfer.dest_folder) {
        let was = before.get(&transfer.dest_volume, path);
        if was.is_some() && !same(was, Some(node)) && name_class(path) != NameClass::Scratch && !accounts.names(path) {
            away.push(format!("{}:{path}", transfer.dest_volume));
        }
    }
    away.sort();
    away.dedup();
    assert!(
        away.len() as u64 <= allowed,
        "{ROLLBACK_NOT_HOME}: {away:?} aren't as they were, and the rollback names {allowed} it skipped\n  after:{}",
        scene(after, ctx)
    );
}

/// Clause 4 for what no file of the plan speaks for, on `write-complete`: every
/// picked folder is there, an empty one too; an item duplicated beside itself is
/// there whole under one new ` (N)` name; and a clash between a file and a folder
/// ended the way the person chose, whole on both sides. What `listed` names is clause
/// 13's. Returns how many it checked.
pub(super) fn assert_whole_items_landed(
    before: &Snapshot,
    after: &Snapshot,
    transfer: &Transfer,
    plan: &Plan<'_>,
    listed: Listed<'_>,
    ctx: &Ctx<'_>,
) -> usize {
    let dest = &transfer.dest_volume;
    let folders = plan.folders.iter().filter(|(source, _)| !listed.covers(source));
    for (source, mapped) in folders {
        let now = after.find(dest, mapped).map(|(_, node)| node);
        assert!(
            matches!(now, Some(Node::Dir)) || went_on(before, after, transfer, mapped, &Node::Dir),
            "{DELIVERY_MISSING}: the folder {source} should be at {dest}:{mapped}, which holds {}\n  after:{}",
            describe(now),
            scene(after, ctx)
        );
    }
    // Everything at or under `source` as it was, at the same place under `at`.
    let whole_at = |source: &str, at: &str| {
        before.under(&transfer.source_volume, source).all(|(path, node)| {
            // By the name the volume holds, which may be another Unicode form.
            let there = || after.find(dest, &format!("{at}{}", &path[source.len()..]));
            archive_of(path) != archive_of(source) || same(there().map(|(_, now)| now), Some(node))
        })
    };
    let numbered = |source: &str, taken: &str| {
        let is_dir = matches!(before.get(&transfer.source_volume, source), Some(Node::Dir));
        after.entries(dest).any(|(at, _)| {
            parent(at) == parent(taken)
                && is_numbered_of(leaf(at), leaf(taken), is_dir)
                && before.get(dest, at).is_none()
                && whole_at(source, at)
        })
    };
    let stays = |volume: &str, root: &str| {
        before
            .under(volume, root)
            .all(|(path, node)| same(after.get(volume, path), Some(node)))
    };
    let mut checked = plan.folders.len();
    for root in transfer
        .sources
        .iter()
        .filter(|root| !transfer.is_move && transfer.lands_on_itself(root) && !listed.reaches_into(root))
    {
        checked += 1;
        assert!(
            numbered(root, root),
            "{DELIVERY_MISSING}: {root} copied beside itself should be whole under one new ` (N)` name\n  after:{}",
            scene(after, ctx)
        );
    }
    // ❗ One whose folder took a file's place may not go through without a file in it: the person gets
    // their own back then, so only a clash that kept both is let off for what's in it.
    let keeps_both = effective_policy(transfer) == ConflictResolution::Rename;
    let clashes = plan
        .clashes
        .iter()
        .filter(|clash| !(listed.covers(clash.source) || (keeps_both && listed.reaches_into(clash.source))));
    for Clash { source, mapped } in clashes {
        checked += 1;
        let delivered = if super::plan::crosses_types_with_consent(transfer) {
            whole_at(source, mapped)
        } else if effective_policy(transfer) == ConflictResolution::Rename {
            stays(dest, mapped) && numbered(source, mapped)
        } else {
            stays(dest, mapped) && stays(&transfer.source_volume, source)
        };
        assert!(
            delivered,
            "{DELIVERY_MISSING}: {source} met another kind of item at {dest}:{mapped}, and it didn't end as the person chose\n  after:{}",
            scene(after, ctx)
        );
    }
    checked
}

/// Whether what a clash keeps at `mapped` is a picked item that left on its own
/// account, when a move inside one volume brings two folders' items together:
/// its own place is free, or holds the item that clashed, which came later; and
/// it landed where it was headed.
pub(super) fn kept_item_moved_on(
    before: &Snapshot,
    after: &Snapshot,
    transfer: &Transfer,
    mapped: &str,
    incoming: &[u8],
) -> bool {
    let volume = &transfer.dest_volume;
    if !transfer.is_move || transfer.source_volume != *volume {
        return false;
    }
    let (Some(root), Some(kept)) = (
        transfer.sources.iter().find(|root| is_at_or_under(mapped, root)),
        before.get(volume, mapped),
    ) else {
        return false;
    };
    let now = after.get(volume, mapped);
    now.is_none_or(|now| now.bytes() == Some(incoming)) && landed(before, after, transfer, root, (mapped, kept))
}

#[cfg(test)]
#[path = "landing_tests.rs"]
mod tests;
