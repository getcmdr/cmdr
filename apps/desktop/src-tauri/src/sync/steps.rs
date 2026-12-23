//! The reviewed plan as the write engine's `SyncRun`: one step per item the run
//! acts on, each bound to what the comparison saw.
//!
//! - **A run never deletes recursively.** A delete is one step per row: a file
//!   by its side's route, a folder only once it's empty (the engine removes folders
//!   last, deepest first, and keeps one that still holds anything).
//! - **A folder's copy is ONE recursive step only when `plan::acts_whole` says so**;
//!   otherwise its rows land one by one (the copy engine makes their folders).
//! - **A copy onto an entry of the same kind overwrites** (`overwrite: true`); onto
//!   nothing it doesn't. A type replacement is ONE unit: the removal of the old
//!   entry (its rows' deletes and the entry's own) and the copies expecting the
//!   place empty, all tagged with the replaced path. A file onto a folder that
//!   can't be emptied whole is held back with its removal, and so is a copy that
//!   would land under an entry of another kind that stays.
//! - **No step a plan never makes** (`mode_takes`): a write in compare-only, or a
//!   DEFAULT action outside the mode's promise (a person's change may go past it).
//!   Beside the guards, the builder counts any such row and the start refuses.
//! - **Targets are bound to the walked node** (`TargetExpectation` in the walk's
//!   units: bytes and whole seconds, what `get_metadata` answers too).
//! - **Sources are bound to what the person reviewed** ([`bind_sources`]): on a
//!   volume with a local path, a fresh stat (the engine's `Local` fingerprint needs
//!   the file's id and nanosecond time, which a listing doesn't carry), held to the
//!   walked node; a copy whose source changed or left since the comparison is left
//!   out, and a replacement missing one keeps its old entry. Elsewhere the fingerprint is the walked node
//!   itself (`Remote`, the same fields `read_remote` reads), so the engine's own
//!   re-check compares against the review, at no extra round trip per file.
//! - Deletes go per side: to the trash, for good, or set aside into the run's dated
//!   folder (`.cmdr-sync/deleted/<YYYY-MM-DD HHmmss>`), which the comparison never
//!   acts on (`reserve_set_aside`).
//!
//! Why: `DETAILS.md` § "From plan to run".

use std::collections::HashSet;

use cmdr_fs::app_path::{AppName, AppPathBuf, RelativeAppPath};
use cmdr_fs::name_fold::normalize_for_comparison;
use cmdr_operations::{
    LocalContent, RemoteContent, SourceFingerprint, SyncDeleteHow, SyncSide as EngineSide, SyncStep, TargetExpectation,
};
use cmdr_sync::model::{
    ItemId, NodeId, NodeKind, PlanAction, SyncMode, SyncNode, SyncPairs, SyncSide, SyncTree, Verdict,
};
use cmdr_sync::plan::acts_whole;
use tokio_util::sync::CancellationToken;

use super::facts::Side;
use super::wire::{SyncDeleteRoutes, SyncDeleteVia};

/// The folder under each root a sync keeps set-aside deletes in, and never acts on.
pub(crate) const SET_ASIDE_ROOT: &str = ".cmdr-sync";

/// Where a run's set-aside deletes go under `SET_ASIDE_ROOT`.
const SET_ASIDE_DELETED: &str = "deleted";

/// What a copy's source was when the comparison saw it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Seen {
    pub kind: NodeKind,
    pub size: Option<u64>,
    pub mtime: Option<u64>,
}

/// A delete, before it's a step. A folder's (`target` is `Directory`) removes it
/// only once it's empty: a sync never deletes recursively.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DeleteDraft {
    pub side: SyncSide,
    pub rel_path: String,
    pub target: TargetExpectation,
    pub size_hint: Option<u64>,
    /// The type replacement it makes room for: the replaced entry's path on `side`.
    pub replacement: Option<String>,
}

/// A copy, before its source is bound.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CopyDraft {
    pub from: SyncSide,
    pub rel_path: String,
    /// Where it lands under the other root: `rel_path` with each name the target
    /// already has spelled the target's way (`landing_rel_path`).
    pub landing_rel_path: String,
    pub overwrite: bool,
    pub seen: Seen,
    pub target: TargetExpectation,
    pub size_hint: Option<u64>,
    /// The type replacement it lands in: the replaced entry's path on the side it
    /// lands on. It goes only with that unit's removal.
    pub replacement: Option<String>,
}

/// The plan as drafts, before the sources are bound.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Drafts {
    pub copies: Vec<CopyDraft>,
    pub deletes: Vec<DeleteDraft>,
    /// Copies that can't land, left out with the removal that would have made room:
    /// a file onto a folder that can't be emptied (a row the person kept, an entry
    /// the walk left out), or a copy under an entry of another kind that stays.
    pub held_back: u32,
    /// Rows whose action the mode never takes. `set_action` and the guards never
    /// let one through; a draft that meets one emits no step for it and the start
    /// refuses the run.
    pub outside_mode: u32,
}

impl Drafts {
    pub(crate) fn is_empty(&self) -> bool {
        self.copies.is_empty() && self.deletes.is_empty()
    }
}

/// Sets every row at or under a `.cmdr-sync` folder to `Nothing`, plan and action
/// both: the set-aside folder is a run's own, and a mirror would otherwise delete
/// it (or move it into itself). At any depth, ❌ never only at a root: syncing the
/// folder above a synced one meets that run's set-aside folder one level down, and
/// on a side with no trash a mirror would delete those kept files for good.
pub(crate) fn reserve_set_aside(pairs: &mut SyncPairs, left: &SyncTree, right: &SyncTree) {
    let reserved: Vec<ItemId> = reserved_rows(pairs, left, right);
    for id in reserved {
        let row = pairs.get_mut(id);
        row.default_action = PlanAction::Nothing;
        row.action = PlanAction::Nothing;
    }
}

/// Whether `item` is at or under a `.cmdr-sync` folder, at any depth.
pub(crate) fn is_reserved(pairs: &SyncPairs, left: &SyncTree, right: &SyncTree, item: ItemId) -> bool {
    let mut next = Some(item);
    while let Some(id) = next {
        if is_set_aside_folder(pairs, left, right, id) {
            return true;
        }
        next = pairs.get(id).parent;
    }
    false
}

fn is_set_aside_folder(pairs: &SyncPairs, left: &SyncTree, right: &SyncTree, id: ItemId) -> bool {
    let row = pairs.get(id);
    let named = |tree: &SyncTree, node: Option<NodeId>| {
        node.is_some_and(|n| {
            let node = tree.node(n);
            node.kind == NodeKind::Dir && node.name == SET_ASIDE_ROOT
        })
    };
    named(left, row.left) || named(right, row.right)
}

fn reserved_rows(pairs: &SyncPairs, left: &SyncTree, right: &SyncTree) -> Vec<ItemId> {
    pairs
        .iter()
        .map(|(id, _)| id)
        .filter(|&id| is_reserved(pairs, left, right, id))
        .collect()
}

/// The plan's rows as drafts: one per item the run acts on. A copy of a folder is
/// one step only when `plan::acts_whole` says so; a delete is always one per row,
/// files by `how` and folders only once empty. A type replacement is one unit: the
/// removal of the old entry and the copies landing in its place carry its path.
pub(crate) fn draft(pairs: &SyncPairs, left: &SyncTree, right: &SyncTree, mode: SyncMode) -> Drafts {
    let trees = Trees { left, right };
    let units = replacement_units(pairs, &trees);
    let mut drafts = Drafts::default();
    let rows: Vec<ItemId> = pairs.iter().map(|(id, _)| id).collect();
    // Rows below this index belong to a subtree already copied whole (or held back).
    let mut skip_until = 0usize;
    for id in rows {
        if id.index() < skip_until {
            continue;
        }
        let row = *pairs.get(id);
        if !mode_takes(mode, &row) {
            drafts.outside_mode += 1;
            continue;
        }
        let covered = match row.action {
            PlanAction::CopyToRight | PlanAction::CopyToLeft => {
                let from = if row.action == PlanAction::CopyToRight {
                    SyncSide::Left
                } else {
                    SyncSide::Right
                };
                draft_copy(&mut drafts, &trees, pairs, &units, id, from)
            }
            PlanAction::DeleteLeft | PlanAction::DeleteRight => {
                let side = if row.action == PlanAction::DeleteLeft {
                    SyncSide::Left
                } else {
                    SyncSide::Right
                };
                draft_delete(&mut drafts, &trees, &units, id, &row, side);
                false
            }
            PlanAction::Nothing | PlanAction::Skip | PlanAction::Undecided => false,
        };
        if covered {
            skip_until = subtree_end(pairs, id);
        }
    }
    drop_empty_units(&mut drafts, &units);
    drafts
}

/// Whether `row`'s action may run under `mode`: the step builder's own check,
/// beside the guards', so no step a plan never makes reaches the engine.
/// Compare-only writes nothing. A person's change (`action != default_action`)
/// may go past the mode's promise; a DEFAULT action outside it is a planner bug:
/// only both-ways writes the left, and only a mirror deletes (or replaces an entry
/// of another kind), and only on the right.
fn mode_takes(mode: SyncMode, row: &cmdr_sync::model::SyncItem) -> bool {
    let replaces = row.verdict == Verdict::TypeConflict;
    match row.action {
        PlanAction::Nothing | PlanAction::Skip | PlanAction::Undecided => true,
        _ if mode == SyncMode::CompareOnly => false,
        _ if row.action != row.default_action => true,
        PlanAction::CopyToRight => match mode {
            SyncMode::CompareOnly => false,
            SyncMode::BothWays | SyncMode::UpdateRight => !replaces,
            SyncMode::MirrorRight => true,
        },
        PlanAction::CopyToLeft => mode == SyncMode::BothWays && !replaces,
        PlanAction::DeleteRight => mode == SyncMode::MirrorRight,
        PlanAction::DeleteLeft => false,
    }
}

/// One type conflict the plan acts on: the side losing its entry, the rows it
/// spans (the conflict's and its subtree's), and the replaced entry's path there.
struct Unit {
    side: SyncSide,
    start: usize,
    end: usize,
    key: String,
    /// The row's own action deletes it (rather than copying over it): with no copy
    /// landing in its place, it's a plain delete.
    deleted: bool,
}

/// Every type conflict whose action copies over or deletes one side's entry.
fn replacement_units(pairs: &SyncPairs, trees: &Trees<'_>) -> Vec<Unit> {
    let mut units = Vec::new();
    for (id, row) in pairs.iter() {
        if row.verdict != Verdict::TypeConflict {
            continue;
        }
        let (side, deleted) = match row.action {
            PlanAction::CopyToRight | PlanAction::DeleteRight => {
                (SyncSide::Right, row.action == PlanAction::DeleteRight)
            }
            PlanAction::CopyToLeft | PlanAction::DeleteLeft => (SyncSide::Left, row.action == PlanAction::DeleteLeft),
            _ => continue,
        };
        let Some(key) = node_of(row, side).and_then(|n| rel_path(trees.of(side), n)) else {
            continue;
        };
        units.push(Unit {
            side,
            start: id.index(),
            end: subtree_end(pairs, id),
            key,
            deleted,
        });
    }
    units
}

/// The unit a row on `side` belongs to.
fn unit_at(units: &[Unit], id: ItemId, side: SyncSide) -> Option<&Unit> {
    units
        .iter()
        .find(|u| u.side == side && (u.start..u.end).contains(&id.index()))
}

/// Whether a copy landing on `to` at `id` would land under an entry of another
/// kind that stays: a type conflict above it whose `to` side is a file the plan
/// doesn't remove.
fn lands_under_a_kept_file(pairs: &SyncPairs, trees: &Trees<'_>, units: &[Unit], id: ItemId, to: SyncSide) -> bool {
    let mut next = pairs.get(id).parent;
    while let Some(up) = next {
        let row = pairs.get(up);
        let file_there = node_of(row, to).is_some_and(|n| trees.of(to).node(n).kind != NodeKind::Dir);
        if file_there && unit_at(units, up, to).is_none_or(|u| u.start != up.index()) {
            return true;
        }
        next = row.parent;
    }
    false
}

/// A unit no copy lands in: a deleted conflict stays a plain delete; a replacement
/// with nothing to put in place keeps the old entry (counted as held back).
fn drop_empty_units(drafts: &mut Drafts, units: &[Unit]) {
    for unit in units {
        let landing = |r: &Option<String>| r.as_deref() == Some(unit.key.as_str());
        let has_copies = drafts
            .copies
            .iter()
            .any(|c| other(c.from) == unit.side && landing(&c.replacement));
        if has_copies {
            continue;
        }
        if unit.deleted {
            for d in drafts
                .deletes
                .iter_mut()
                .filter(|d| d.side == unit.side && landing(&d.replacement))
            {
                d.replacement = None;
            }
        } else {
            let before = drafts.deletes.len();
            drafts
                .deletes
                .retain(|d| !(d.side == unit.side && landing(&d.replacement)));
            if drafts.deletes.len() != before {
                drafts.held_back += 1;
            }
        }
    }
}

struct Trees<'a> {
    left: &'a SyncTree,
    right: &'a SyncTree,
}

impl Trees<'_> {
    fn of(&self, side: SyncSide) -> &SyncTree {
        match side {
            SyncSide::Left => self.left,
            SyncSide::Right => self.right,
        }
    }
}

fn node_of(row: &cmdr_sync::model::SyncItem, side: SyncSide) -> Option<NodeId> {
    match side {
        SyncSide::Left => row.left,
        SyncSide::Right => row.right,
    }
}

/// What the files under folder `dir` come to, by the sizes the comparison saw.
fn bytes_under(tree: &SyncTree, dir: NodeId) -> u64 {
    let mut bytes = 0u64;
    let mut waiting = vec![dir];
    while let Some(folder) = waiting.pop() {
        for child in tree.children(folder) {
            match tree.node(child).kind {
                NodeKind::Dir => waiting.push(child),
                _ => bytes = bytes.saturating_add(tree.node(child).size.unwrap_or(0)),
            }
        }
    }
    bytes
}

fn other(side: SyncSide) -> SyncSide {
    match side {
        SyncSide::Left => SyncSide::Right,
        SyncSide::Right => SyncSide::Left,
    }
}

/// Drafts a copy row; answers whether it covered the row's subtree (copied whole,
/// or held back with it).
fn draft_copy(
    drafts: &mut Drafts,
    trees: &Trees<'_>,
    pairs: &SyncPairs,
    units: &[Unit],
    id: ItemId,
    from: SyncSide,
) -> bool {
    let row = *pairs.get(id);
    let to = other(from);
    let Some(source) = node_of(&row, from) else {
        return false;
    };
    let Some(source_rel) = rel_path(trees.of(from), source) else {
        return false;
    };
    let Some(landing_rel) = landing_rel_path(pairs, trees, id, from) else {
        return false;
    };
    if lands_under_a_kept_file(pairs, trees, units, id, to) {
        drafts.held_back += 1;
        return false;
    }
    let unit = unit_at(units, id, to).map(|u| u.key.clone());
    let source_node = trees.of(from).node(source);
    let target = node_of(&row, to).map(|n| (n, trees.of(to).node(n)));
    let whole = acts_whole(pairs, trees.left, trees.right, id);
    let copy = |overwrite: bool, target: TargetExpectation| CopyDraft {
        from,
        rel_path: source_rel.clone(),
        landing_rel_path: landing_rel.clone(),
        overwrite,
        seen: Seen {
            kind: source_node.kind,
            size: source_node.size,
            mtime: source_node.mtime,
        },
        target,
        size_hint: match source_node.kind {
            // One step for all of it, and its own row has no size.
            NodeKind::Dir => Some(bytes_under(trees.of(from), source)),
            _ => source_node.size,
        },
        replacement: unit.clone(),
    };
    match target {
        // Nothing there: a folder copies whole when its rows all copy, else its rows land one by one.
        None => {
            if source_node.kind != NodeKind::Dir || whole {
                drafts.copies.push(copy(false, TargetExpectation::Absent));
                return true;
            }
            false
        }
        Some((_, target_node)) if target_node.kind == source_node.kind => {
            // Two folders: their rows carry the copy. Two files (or links): an overwrite.
            if source_node.kind != NodeKind::Dir {
                drafts.copies.push(copy(true, expectation(target_node)));
            }
            false
        }
        Some((target_id, target_node)) => {
            // A type replacement: remove the other kind's entry, then copy into the
            // empty place. The removal is the entry's own delete here; a folder's
            // contents are its rows' deletes (each re-checked), and the folder goes
            // only once they leave it empty.
            let Some(delete_rel) = rel_path(trees.of(to), target_id) else {
                return false;
            };
            if target_node.kind == NodeKind::Dir && !whole {
                // A file can't land on a folder the person kept part of, or one
                // holding what the comparison doesn't show: none of it goes.
                drafts.held_back += 1;
                return true;
            }
            drafts.deletes.push(DeleteDraft {
                side: to,
                rel_path: delete_rel,
                target: expectation(target_node),
                size_hint: target_node.size,
                replacement: unit.clone(),
            });
            if source_node.kind == NodeKind::Dir && !whole {
                // The folder copies row by row into the place the file leaves.
                return false;
            }
            drafts.copies.push(copy(false, TargetExpectation::Absent));
            // A file over a folder: the folder's rows still delete its contents
            // (their own rows, below). A folder copied whole covers its rows.
            source_node.kind == NodeKind::Dir
        }
    }
}

/// Drafts a delete row: a file goes by its route, a folder only once it's empty.
/// Never covers a subtree: each row below acts on its own.
fn draft_delete(
    drafts: &mut Drafts,
    trees: &Trees<'_>,
    units: &[Unit],
    id: ItemId,
    row: &cmdr_sync::model::SyncItem,
    side: SyncSide,
) {
    let Some(node_id) = node_of(row, side) else {
        return;
    };
    if row.verdict == Verdict::Unknown {
        return;
    }
    let node = trees.of(side).node(node_id);
    let Some(delete_rel) = rel_path(trees.of(side), node_id) else {
        return;
    };
    drafts.deletes.push(DeleteDraft {
        side,
        rel_path: delete_rel,
        target: expectation(node),
        size_hint: node.size,
        replacement: unit_at(units, id, side).map(|u| u.key.clone()),
    });
}

/// `node`'s path under its root, as plain app names joined by `/`. `None` for a
/// name that isn't one plain name (the walk never keeps one).
pub(crate) fn rel_path(tree: &SyncTree, node: NodeId) -> Option<String> {
    let mut names = Vec::new();
    let mut next = Some(node);
    while let Some(id) = next {
        if id == tree.root() {
            break;
        }
        let name = AppName::from_listed_text(&tree.node(id).name).ok()?;
        names.push(name.wire().into_owned());
        next = tree.parent(id);
    }
    names.reverse();
    let joined = names.join("/");
    RelativeAppPath::new(&joined).ok().filter(|rel| !rel.is_empty())?;
    Some(joined)
}

/// Where a copy of row `id` from `from` lands, relative to the other root: the
/// target's own path of the nearest row at or above it that the target holds, then
/// the source's names below that. Rows pair by folded name (case, Unicode form),
/// so `Photos` on the left can pair with `photos` on the right, and a copy under
/// the source's spelling would make a second `Photos/` on a case-sensitive target
/// (SFTP, Samba), whose next mirror deletes the first. `None` for a name that
/// isn't a plain one.
fn landing_rel_path(pairs: &SyncPairs, trees: &Trees<'_>, id: ItemId, from: SyncSide) -> Option<String> {
    let to = other(from);
    let mut below = Vec::new();
    let mut next = Some(id);
    let mut above = None;
    while let Some(at) = next {
        let row = pairs.get(at);
        if let Some(held) = node_of(row, to) {
            above = Some(rel_path(trees.of(to), held)?);
            break;
        }
        let name = &trees.of(from).node(node_of(row, from)?).name;
        below.push(AppName::from_listed_text(name).ok()?.wire().into_owned());
        next = row.parent;
    }
    below.reverse();
    let joined = above.into_iter().chain(below).collect::<Vec<_>>().join("/");
    RelativeAppPath::new(&joined).ok().filter(|rel| !rel.is_empty())?;
    Some(joined)
}

/// What a walked node promises its place still holds.
fn expectation(node: &SyncNode) -> TargetExpectation {
    match node.kind {
        NodeKind::Dir => TargetExpectation::Directory,
        NodeKind::File | NodeKind::Symlink => TargetExpectation::File {
            size: node.size,
            modified: node.mtime.and_then(|secs| i64::try_from(secs).ok()),
        },
    }
}

/// One past the last row of `id`'s subtree (rows are in pre-order).
fn subtree_end(pairs: &SyncPairs, id: ItemId) -> usize {
    pairs
        .iter()
        .skip(id.index() + 1)
        .find(|(_, row)| !row.parent.is_some_and(|parent| parent >= id))
        .map_or(pairs.item_count(), |(next, _)| next.index())
}

/// The run's set-aside folder, under each root: `.cmdr-sync/deleted/<stamp>`.
pub(crate) fn set_aside_folder(stamp: &str) -> String {
    format!("{SET_ASIDE_ROOT}/{SET_ASIDE_DELETED}/{stamp}")
}

/// The dated folder's name for a run starting at `now`, at the machine's `offset`:
/// `YYYY-MM-DD HHmmss`, which sorts and reads, and every filesystem takes (no `:`).
pub(crate) fn set_aside_stamp(now: jiff::Timestamp, offset: jiff::tz::Offset) -> String {
    offset.to_datetime(now).strftime("%Y-%m-%d %H%M%S").to_string()
}

/// The engine's delete route for `via`, with the run's set-aside folder.
fn delete_how(via: SyncDeleteVia, aside_folder: &str) -> SyncDeleteHow {
    match via {
        SyncDeleteVia::Trash => SyncDeleteHow::Trash,
        SyncDeleteVia::Permanent => SyncDeleteHow::Permanent,
        SyncDeleteVia::KeepInDatedFolder => SyncDeleteHow::MoveAside {
            folder_rel_path: aside_folder.to_string(),
        },
    }
}

fn engine_side(side: SyncSide) -> EngineSide {
    match side {
        SyncSide::Left => EngineSide::Left,
        SyncSide::Right => EngineSide::Right,
    }
}

fn delete_step(delete: DeleteDraft, routes: &SyncDeleteRoutes, aside_folder: &str) -> SyncStep {
    SyncStep::Delete {
        side: engine_side(delete.side),
        how: delete_how(routes.of(delete.side), aside_folder),
        rel_path: delete.rel_path,
        target: delete.target,
        size_hint: delete.size_hint,
        replacement: delete.replacement,
    }
}

/// The run's steps: every copy whose source still is what the comparison saw, and
/// every delete. A replacement goes whole or not at all: one copy of it left out leaves
/// out the rest and its removals, since the engine would take what's left for a complete
/// replacement and let the old entry go. Answers the steps and how many copies were left out. `None` when `cancel` fired.
pub(crate) async fn bind_sources(
    drafts: Drafts,
    left: &Side,
    right: &Side,
    routes: SyncDeleteRoutes,
    aside_folder: &str,
    runtime: &cmdr_fs::rt::Runtime,
    cancel: &CancellationToken,
) -> Option<(Vec<SyncStep>, u32)> {
    let mut copies: Vec<SyncStep> = Vec::new();
    let mut left_out = 0u32;
    let (local, remote): (Vec<CopyDraft>, Vec<CopyDraft>) = drafts
        .copies
        .into_iter()
        .partition(|copy| side_of(copy.from, left, right).volume.local_path().is_some());
    let mut bound: Vec<(CopyDraft, Option<SourceFingerprint>)> = remote
        .into_iter()
        .map(|copy| {
            let source = remote_fingerprint(side_of(copy.from, left, right), &copy);
            (copy, source)
        })
        .collect();
    if !local.is_empty() {
        // A stat per source on the blocking pool, Cancel checked between them. A dead
        // mount blocks one stat; Cancel then detaches the batch instead of waiting it out.
        let roots = (left.root.clone(), right.root.clone());
        let stop = cancel.clone();
        let batch = runtime.spawn_blocking(move || {
            let mut bound = Vec::with_capacity(local.len());
            for copy in local {
                if stop.is_cancelled() {
                    return None;
                }
                let root = match copy.from {
                    SyncSide::Left => &roots.0,
                    SyncSide::Right => &roots.1,
                };
                let source = local_fingerprint(root, &copy);
                bound.push((copy, source));
            }
            Some(bound)
        });
        let local_bound = tokio::select! {
            biased;
            () = cancel.cancelled() => return None,
            joined = batch => joined.ok().flatten()?,
        };
        bound.extend(local_bound);
    }
    // The replacements (by side and path) a copy that changed was to land in.
    let changed: HashSet<(SyncSide, String)> = bound
        .iter()
        .filter(|(_, source)| source.is_none())
        .filter_map(|(copy, _)| Some((other(copy.from), copy.replacement.clone()?)))
        .collect();
    let held = |side: SyncSide, replacement: &Option<String>| {
        replacement
            .as_ref()
            .is_some_and(|unit| changed.contains(&(side, unit.clone())))
    };
    for (copy, source) in bound {
        let source = source.filter(|_| !held(other(copy.from), &copy.replacement));
        let Some(source) = source else {
            left_out += 1;
            continue;
        };
        copies.push(SyncStep::Copy {
            from: engine_side(copy.from),
            landing_rel_path: (copy.landing_rel_path != copy.rel_path).then_some(copy.landing_rel_path),
            rel_path: copy.rel_path,
            overwrite: copy.overwrite,
            source,
            target: copy.target,
            size_hint: copy.size_hint,
            replacement: copy.replacement,
        });
    }
    let mut steps: Vec<SyncStep> = drafts
        .deletes
        .into_iter()
        .filter(|delete| !held(delete.side, &delete.replacement))
        .map(|delete| delete_step(delete, &routes, aside_folder))
        .collect();
    steps.extend(copies);
    Some((steps, left_out))
}

fn side_of<'a>(side: SyncSide, left: &'a Side, right: &'a Side) -> &'a Side {
    match side {
        SyncSide::Left => left,
        SyncSide::Right => right,
    }
}

/// `rel_path` (plain names joined by `/`) under `root`.
pub(crate) fn joined(root: &AppPathBuf, rel_path: &str) -> Option<AppPathBuf> {
    root.join_relative(RelativeAppPath::new(rel_path).ok()?).ok()
}

/// A fresh stat of a local source, held to what the comparison saw: `None` when it
/// changed, left, or can't be read.
fn local_fingerprint(root: &AppPathBuf, copy: &CopyDraft) -> Option<SourceFingerprint> {
    let native = joined(root, &copy.rel_path)?.to_native().ok()?;
    let fingerprint = SourceFingerprint::read_local(&native).ok()?;
    still_as_seen(&fingerprint, copy.seen).then_some(fingerprint)
}

/// Whether a fresh local fingerprint is the entry the walk saw, in the walk's units.
fn still_as_seen(fingerprint: &SourceFingerprint, seen: Seen) -> bool {
    let SourceFingerprint::Local { content, .. } = fingerprint else {
        return false;
    };
    match (content, seen.kind) {
        (LocalContent::Directory, NodeKind::Dir) => true,
        (LocalContent::File { size, modified_nanos }, NodeKind::File | NodeKind::Symlink) => {
            let size_holds = seen.size.is_none_or(|seen| seen == *size);
            let time_holds = seen
                .mtime
                .is_none_or(|seen| modified_nanos.is_some_and(|nanos| nanos / 1_000_000_000 == u128::from(seen)));
            size_holds && time_holds
        }
        _ => false,
    }
}

/// The walked node as the engine's `Remote` fingerprint: what `read_remote` reads
/// (`get_metadata`'s size and seconds, the normalized full path), so the engine's
/// re-check holds the source to the review. `None` for a path that won't join.
fn remote_fingerprint(side: &Side, copy: &CopyDraft) -> Option<SourceFingerprint> {
    let full = joined(&side.root, &copy.rel_path)?;
    let content = match copy.seen.kind {
        NodeKind::Dir => RemoteContent::Directory,
        NodeKind::File | NodeKind::Symlink => RemoteContent::File {
            size: copy.seen.size,
            modified: copy.seen.mtime.and_then(|secs| i64::try_from(secs).ok()),
        },
    };
    Some(SourceFingerprint::Remote {
        normalized_path: normalize_for_comparison(&full.wire()),
        content,
    })
}
