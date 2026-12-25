//! The dialog's treegrid over a comparison: which pair rows show under the show
//! filters and the folders' open state, their counts, and one window of rows at a
//! time for the wire. Pure and wasm-clean; the app's session holds one
//! [`SyncView`] beside the trees and the rows it reads.
//!
//! The contract:
//!
//! - **A row shows when it and every folder above it pass**: its own verdict and
//!   presence match the filters, or something in its subtree does (a folder holding
//!   a match shows, so the match has somewhere to hang), and every folder above it
//!   is expanded. Rows keep their depth-first order.
//! - **The filters are Total Commander's two groups, and a row needs both**: its
//!   direction (`→` left only or newer, `=` equal, `≠` differs, `←` right only or
//!   newer) and its presence (`duplicates`: both sides have it; `singles`: one
//!   side). `≠` takes every verdict that names no direction: differs, type
//!   conflicts, unknown, and pending content.
//! - **The counts ignore the filters**, so a button can say what it would show. They
//!   count items, not folders both sides have (those are always equal, and their
//!   children are what differs).
//! - **A window costs what it shows**: [`SyncView::rows`] reads an index of the
//!   visible rows that filter and open-state changes rebuild ([`SyncView::refresh`],
//!   [`SyncView::set_filters`], [`SyncView::set_expanded`]), and a rebuild jumps over
//!   a hidden subtree instead of walking it. Actions don't move the index: the
//!   filters read verdicts.
//!
//! Why each choice: `DETAILS.md` § "The view".

use serde::{Deserialize, Serialize};

use crate::model::{
    ChildState, ItemId, NodeId, NodeKind, PlanAction, SyncItem, SyncMode, SyncPairs, SyncTree, Verdict,
};

/// Which rows the grid shows: Total Commander's show buttons. A row shows when its
/// direction's button AND its presence's button are on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SyncShowFilters {
    /// `→`: only the left has it, or the left copy is newer.
    pub left_to_right: bool,
    /// `=`: equal by the comparison asked for.
    pub equal: bool,
    /// `≠`: different with no newer side, a type conflict, unknown, or content not
    /// compared yet.
    pub differs: bool,
    /// `←`: only the right has it, or the right copy is newer.
    pub right_to_left: bool,
    /// Present on both sides.
    pub duplicates: bool,
    /// Present on one side only.
    pub singles: bool,
}

impl Default for SyncShowFilters {
    /// Everything shows.
    fn default() -> Self {
        Self {
            left_to_right: true,
            equal: true,
            differs: true,
            right_to_left: true,
            duplicates: true,
            singles: true,
        }
    }
}

/// How many items each show button covers, whatever the filters are. Folders both
/// sides have aren't counted.
// DEFAULT-OK: zero of everything is what a comparison with no rows earns.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SyncCounts {
    /// `→` items.
    pub left_to_right: u64,
    /// `=` items.
    pub equal: u64,
    /// `≠` items.
    pub differs: u64,
    /// `←` items.
    pub right_to_left: u64,
    /// Items on both sides.
    pub duplicates: u64,
    /// Items on one side.
    pub singles: u64,
    /// Items whose content the content pass hasn't settled yet (part of `differs`).
    pub content_pending: u64,
}

/// One side's entry in a grid row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SyncEntry {
    /// Its name as that side lists it (a folded pair can differ in case or form).
    pub name: String,
    /// Its size in bytes, when known. Folders carry none.
    pub size: Option<u64>,
    /// Its modification time in seconds since the Unix epoch, when known.
    pub mtime: Option<u64>,
    /// What it is.
    pub kind: NodeKind,
    /// A folder holding entries the comparison doesn't show (hidden ones, OS
    /// junk): a run never removes it, since it holds what nobody reviewed.
    pub holds_unlisted: bool,
}

/// Why a row's arrow shows `?` (the plan left it to the person), or why the
/// comparison couldn't see into an unknown row whatever its action. The dialog
/// words it in the arrow's tooltip and the row's screen-reader words.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum UndecidedReason {
    /// The files differ and neither is clearly the one to keep: the same time
    /// with another size or content, a comparison that doesn't read times, or
    /// both ways, which never picks by content alone.
    NoClearWinner,
    /// Update: the right file is newer, so a copy would replace a newer file.
    RightIsNewer,
    /// Comparing by content, and these bytes haven't been read yet.
    NotComparedYet,
    /// A side lacks the date or size the comparison needs.
    DetailsMissing,
    /// A file on one side, a folder (or symlink) on the other, or a folder there
    /// holding items the list doesn't show.
    KindsDiffer,
    /// Inside a folder whose other side is a file (or another kind): nothing can
    /// land here until that's settled.
    InsideKindsDiffer,
    /// A folder here, above, or inside a folder that meets a file couldn't be read whole on one side.
    FolderNotRead,
    /// Comparing by content, and one of the files couldn't be read.
    ContentUnreadable,
    /// This computer can't open an item of this name on one side: a share macOS mounted lists it,
    /// and no lookup finds it, often beside another whose name looks the same.
    NameOutOfReach,
}

/// One row of the grid, everything the dialog draws for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SyncRow {
    /// The pair's id for the session's commands (`sync_set_action`, `sync_set_expanded`).
    pub item_id: u32,
    /// How many folders up to the roots; the roots' own entries are 0.
    pub depth: u32,
    /// Either side is a folder, so the row opens and closes.
    pub is_folder: bool,
    /// The folder's rows show under it.
    pub expanded: bool,
    /// Opening it shows something: a row under it passes the filters.
    pub has_children: bool,
    /// The name to show: the left side's, else the right's.
    pub name: String,
    /// The left entry, when the left has one.
    pub left: Option<SyncEntry>,
    /// The right entry, when the right has one.
    pub right: Option<SyncEntry>,
    /// What the pair is.
    pub verdict: Verdict,
    /// What the run will do.
    pub action: PlanAction,
    /// What the plan chose before the person changed anything.
    pub default_action: PlanAction,
    /// The person changed this row (`action` isn't `default_action`).
    pub user_changed: bool,
    /// The plan couldn't choose, and the run leaves it until the person does.
    pub is_undecided: bool,
    /// What a click on the row's arrow cycles through, starting with `action`
    /// (`plan::choices`): the next one is what the click picks. One entry means
    /// there's nothing to pick.
    pub choices: Vec<PlanAction>,
    /// Why the plan left it undecided (`?`), or why an unknown row couldn't be
    /// compared; `None` for any other row.
    pub undecided_reason: Option<UndecidedReason>,
}

/// A run of visible rows, `from` up to but not including `to`: what changed and
/// needs drawing again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SyncRowRange {
    /// The first visible row.
    pub from: u32,
    /// One past the last.
    pub to: u32,
}

/// The grid's state over one comparison: the filters, each folder's open state,
/// and the index of visible rows. Holds no rows of its own; every call takes the
/// pairs and trees it was built over.
#[derive(Debug, Clone)]
pub struct SyncView {
    filters: SyncShowFilters,
    /// Per row: the index one past its subtree.
    subtree_end: Vec<u32>,
    /// Per row: a folder's rows show (rows that aren't folders keep `true`).
    expanded: Vec<bool>,
    /// Per row: something in its subtree (itself excluded) passes the filters.
    holds_match: Vec<bool>,
    /// Per row: it passes the filters itself.
    matches: Vec<bool>,
    /// The visible rows' indexes, ascending.
    visible: Vec<u32>,
    counts: SyncCounts,
}

/// What a row counts as for the filters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Direction {
    LeftToRight,
    Equal,
    Differs,
    RightToLeft,
}

fn direction(verdict: Verdict) -> Direction {
    match verdict {
        Verdict::LeftOnly | Verdict::LeftNewer => Direction::LeftToRight,
        Verdict::Equal => Direction::Equal,
        Verdict::RightOnly | Verdict::RightNewer => Direction::RightToLeft,
        Verdict::Differs | Verdict::TypeConflict | Verdict::Unknown | Verdict::ContentPending => Direction::Differs,
    }
}

impl SyncShowFilters {
    fn takes(&self, row: &SyncItem) -> bool {
        let by_direction = match direction(row.verdict) {
            Direction::LeftToRight => self.left_to_right,
            Direction::Equal => self.equal,
            Direction::Differs => self.differs,
            Direction::RightToLeft => self.right_to_left,
        };
        let by_presence = if row.left.is_some() && row.right.is_some() {
            self.duplicates
        } else {
            self.singles
        };
        by_direction && by_presence
    }
}

impl SyncView {
    /// The grid over `pairs`, every folder open, showing what `filters` take.
    pub fn new(pairs: &SyncPairs, left: &SyncTree, right: &SyncTree, filters: SyncShowFilters) -> Self {
        let rows = pairs.item_count();
        let mut view = Self {
            filters,
            subtree_end: subtree_ends(pairs),
            expanded: vec![true; rows],
            holds_match: vec![false; rows],
            matches: vec![false; rows],
            visible: Vec::new(),
            counts: SyncCounts::default(),
        };
        view.refresh(pairs, left, right);
        view
    }

    /// Re-reads the verdicts (the content pass settled some, or a re-classify kept
    /// the same rows): the counts, what passes the filters, and the visible rows.
    /// Each folder keeps its open state. `pairs` must be the rows the view was built
    /// over; after a re-classify that changed them, build a new view.
    pub fn refresh(&mut self, pairs: &SyncPairs, left: &SyncTree, right: &SyncTree) {
        self.counts = count(pairs, left, right);
        self.rematch(pairs);
    }

    /// Shows what `filters` take.
    pub fn set_filters(&mut self, pairs: &SyncPairs, filters: SyncShowFilters) {
        self.filters = filters;
        self.rematch(pairs);
    }

    /// Opens or closes folder row `item`. Returns whether the visible rows changed.
    pub fn set_expanded(&mut self, item: ItemId, expanded: bool) -> bool {
        let Some(slot) = self.expanded.get_mut(item.index()) else {
            return false;
        };
        if *slot == expanded {
            return false;
        }
        *slot = expanded;
        self.rebuild_visible();
        true
    }

    /// The filters in force.
    pub fn filters(&self) -> SyncShowFilters {
        self.filters
    }

    /// How many items each button covers.
    pub fn counts(&self) -> SyncCounts {
        self.counts
    }

    /// How many rows show.
    pub fn visible_count(&self) -> usize {
        self.visible.len()
    }

    /// The row a wire id names, `None` for one this comparison doesn't hold.
    pub fn item(&self, wire_id: u32) -> Option<ItemId> {
        if (wire_id as usize) < self.subtree_end.len() {
            ItemId::from_index(wire_id as usize)
        } else {
            None
        }
    }

    /// The visible rows from `top` (a folder above `item`, or `item` itself)
    /// through `item`'s subtree: what a change to `item` that also reached `top`
    /// needs drawn again. Rows that don't show are skipped; an empty range when
    /// nothing in it shows.
    pub fn span(&self, top: ItemId, item: ItemId) -> SyncRowRange {
        let end = self.subtree_end.get(item.index()).copied().unwrap_or(0);
        let from = self.visible.partition_point(|&i| (i as usize) < top.index());
        let to = self.visible.partition_point(|&i| i < end).max(from);
        SyncRowRange {
            from: u32::try_from(from).unwrap_or(u32::MAX),
            to: u32::try_from(to).unwrap_or(u32::MAX),
        }
    }

    /// Visible rows `from..from + count` (fewer at the end), for the wire.
    pub fn rows(
        &self,
        pairs: &SyncPairs,
        left: &SyncTree,
        right: &SyncTree,
        mode: SyncMode,
        from: usize,
        count: usize,
    ) -> Vec<SyncRow> {
        let start = from.min(self.visible.len());
        let end = from.saturating_add(count).min(self.visible.len());
        let mut why = UnknownReasons::default();
        self.visible[start..end]
            .iter()
            .filter_map(|&index| ItemId::from_index(index as usize))
            .map(|id| self.row(pairs, left, right, mode, id, &mut why))
            .collect()
    }

    fn row(
        &self,
        pairs: &SyncPairs,
        left: &SyncTree,
        right: &SyncTree,
        mode: SyncMode,
        id: ItemId,
        why: &mut UnknownReasons,
    ) -> SyncRow {
        let row = pairs.get(id);
        let left_entry = row.left.map(|node| entry(left, node));
        let right_entry = row.right.map(|node| entry(right, node));
        let name = left_entry
            .as_ref()
            .or(right_entry.as_ref())
            .map(|e| e.name.clone())
            .unwrap_or_default();
        let is_folder = is_folder(row, left, right);
        let mut depth = 0u32;
        let mut next = row.parent;
        while let Some(parent) = next {
            depth += 1;
            next = pairs.get(parent).parent;
        }
        SyncRow {
            item_id: u32::try_from(id.index()).unwrap_or(u32::MAX),
            depth,
            is_folder,
            expanded: is_folder && self.expanded[id.index()],
            has_children: self.holds_match[id.index()],
            name,
            left: left_entry,
            right: right_entry,
            verdict: row.verdict,
            action: row.action,
            default_action: row.default_action,
            user_changed: row.action != row.default_action,
            is_undecided: row.action == PlanAction::Undecided,
            choices: crate::plan::choices(pairs, mode, id),
            undecided_reason: undecided_reason(pairs, left, right, mode, id, why),
        }
    }

    /// What passes the filters, and each folder's matches below it, then the index.
    fn rematch(&mut self, pairs: &SyncPairs) {
        let rows = pairs.item_count();
        self.matches.clear();
        self.matches
            .extend(pairs.iter().map(|(_, row)| self.filters.takes(row)));
        self.holds_match.clear();
        self.holds_match.resize(rows, false);
        // Children come after their parent, so one backward pass carries each
        // row's answer up to its parent before the parent is read.
        for id in (0..rows).rev().filter_map(ItemId::from_index) {
            let shows = self.matches[id.index()] || self.holds_match[id.index()];
            if shows && let Some(parent) = pairs.get(id).parent {
                self.holds_match[parent.index()] = true;
            }
        }
        self.rebuild_visible();
    }

    fn rebuild_visible(&mut self) {
        self.visible.clear();
        let rows = self.subtree_end.len();
        let mut at = 0;
        while at < rows {
            let shows = self.matches[at] || self.holds_match[at];
            if !shows {
                // Nothing in its subtree shows either.
                at = self.subtree_end[at] as usize;
                continue;
            }
            self.visible.push(u32::try_from(at).unwrap_or(u32::MAX));
            at = if self.expanded[at] {
                at + 1
            } else {
                self.subtree_end[at] as usize
            };
        }
    }
}

fn entry(tree: &SyncTree, id: NodeId) -> SyncEntry {
    let node = tree.node(id);
    SyncEntry {
        name: node.name.clone(),
        size: node.size,
        mtime: node.mtime,
        kind: node.kind,
        holds_unlisted: node.kind == NodeKind::Dir && tree.left_out(id),
    }
}

/// The last unknown run's reason, for a window of rows: they share the row on top, and
/// [`unknown_reason`] may walk everything under it.
#[derive(Default)]
struct UnknownReasons(Option<(ItemId, UndecidedReason)>);

impl UnknownReasons {
    fn of(&mut self, top: ItemId, work_out: impl FnOnce() -> UndecidedReason) -> UndecidedReason {
        match self.0 {
            Some((id, reason)) if id == top => reason,
            _ => self.0.insert((top, work_out())).1,
        }
    }
}

/// Why row `id` is undecided, or unknown (see [`UndecidedReason`]). An unknown
/// row answers for the topmost unknown row above it: its subtree is unknown
/// because it is.
fn undecided_reason(
    pairs: &SyncPairs,
    left: &SyncTree,
    right: &SyncTree,
    mode: SyncMode,
    id: ItemId,
    why: &mut UnknownReasons,
) -> Option<UndecidedReason> {
    let row = pairs.get(id);
    if row.action != PlanAction::Undecided && row.verdict != Verdict::Unknown {
        return None;
    }
    Some(match row.verdict {
        Verdict::ContentPending => UndecidedReason::NotComparedYet,
        Verdict::TypeConflict => UndecidedReason::KindsDiffer,
        Verdict::Differs if mode == SyncMode::UpdateRight && row.time_order == Some(std::cmp::Ordering::Less) => {
            UndecidedReason::RightIsNewer
        }
        Verdict::Differs => UndecidedReason::NoClearWinner,
        Verdict::Unknown => {
            let mut top = (id, row);
            while let Some(parent) = top.1.parent
                && pairs.get(parent).verdict == Verdict::Unknown
            {
                top = (parent, pairs.get(parent));
            }
            why.of(top.0, || unknown_reason(top.1, left, right))
        }
        // A row a type conflict above passed its own `Undecided` down to.
        _ => UndecidedReason::InsideKindsDiffer,
    })
}

/// Why the comparison couldn't see into `row`, the top of an unknown run.
fn unknown_reason(row: &SyncItem, left: &SyncTree, right: &SyncTree) -> UndecidedReason {
    let unread = |tree: &SyncTree, node: Option<NodeId>| {
        node.is_some_and(|n| tree.node(n).kind == NodeKind::Dir && tree.child_state(n) != ChildState::Read)
    };
    if unread(left, row.left) || unread(right, row.right) {
        return UndecidedReason::FolderNotRead;
    }
    // What a cut-off side doesn't list may have come after the cut.
    if (row.left.is_none() && left.may_hold_more()) || (row.right.is_none() && right.may_hold_more()) {
        return UndecidedReason::FolderNotRead;
    }
    // On one side alone, with every folder around it read: it's an item no path reaches, or the
    // other side's item of that name (`classify.rs` leaves both unpaired).
    let (Some(l), Some(r)) = (row.left.map(|n| left.node(n)), row.right.map(|n| right.node(n))) else {
        return UndecidedReason::NameOutOfReach;
    };
    if l.kind != r.kind {
        // A conflict is only unknown for what its folder holds: one nobody could read (or not to
        // the end), or items the list leaves out.
        let shut = |tree: &SyncTree, node: Option<NodeId>| {
            node.is_some_and(|n| (tree.may_hold_more() && tree.node(n).kind == NodeKind::Dir) || holds_unread(tree, n))
        };
        match shut(left, row.left) || shut(right, row.right) {
            true => UndecidedReason::FolderNotRead,
            false => UndecidedReason::KindsDiffer,
        }
    } else if [l, r].iter().any(|n| n.size.is_none() || n.mtime.is_none()) {
        UndecidedReason::DetailsMissing
    } else {
        UndecidedReason::ContentUnreadable
    }
}

/// Whether any folder under `node` couldn't be read.
fn holds_unread(tree: &SyncTree, node: NodeId) -> bool {
    let mut folders = vec![node];
    while let Some(folder) = folders.pop() {
        for child in tree.children(folder) {
            if tree.node(child).kind != NodeKind::Dir {
                continue;
            }
            if tree.child_state(child) != ChildState::Read {
                return true;
            }
            folders.push(child);
        }
    }
    false
}

fn is_folder(row: &SyncItem, left: &SyncTree, right: &SyncTree) -> bool {
    row.left.is_some_and(|n| left.node(n).kind == NodeKind::Dir)
        || row.right.is_some_and(|n| right.node(n).kind == NodeKind::Dir)
}

/// Per row, the index one past its subtree: rows are in pre-order, so a subtree
/// ends where the next row that isn't below it starts.
fn subtree_ends(pairs: &SyncPairs) -> Vec<u32> {
    let rows = pairs.item_count();
    let end_of_all = u32::try_from(rows).unwrap_or(u32::MAX);
    let mut ends = vec![end_of_all; rows];
    // The open folders on the path to the current row, innermost last.
    let mut open: Vec<usize> = Vec::new();
    for (id, row) in pairs.iter() {
        let at = id.index();
        let parent = row.parent.map(ItemId::index);
        while let Some(&top) = open.last() {
            if Some(top) == parent {
                break;
            }
            ends[top] = u32::try_from(at).unwrap_or(u32::MAX);
            open.pop();
        }
        open.push(at);
    }
    ends
}

fn count(pairs: &SyncPairs, left: &SyncTree, right: &SyncTree) -> SyncCounts {
    let mut counts = SyncCounts::default();
    for (_, row) in pairs.iter() {
        let both_folders = row.left.is_some_and(|n| left.node(n).kind == NodeKind::Dir)
            && row.right.is_some_and(|n| right.node(n).kind == NodeKind::Dir);
        if both_folders {
            continue;
        }
        match direction(row.verdict) {
            Direction::LeftToRight => counts.left_to_right += 1,
            Direction::Equal => counts.equal += 1,
            Direction::Differs => counts.differs += 1,
            Direction::RightToLeft => counts.right_to_left += 1,
        }
        if row.left.is_some() && row.right.is_some() {
            counts.duplicates += 1;
        } else {
            counts.singles += 1;
        }
        counts.content_pending += u64::from(row.verdict == Verdict::ContentPending);
    }
    counts
}
