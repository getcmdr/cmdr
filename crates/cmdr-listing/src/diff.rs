//! The shape of a `directory-diff` and how to compute one.
//!
//! A diff names what happened to each row of a PANE: added, removed, modified in
//! place, or moved to a new sorted position. Rows are the pane's (`visible_rows.rs`),
//! so a change to an entry the pane shows on neither side is no change at all, and
//! a listing whose hidden entries alone changed emits nothing. `diff_emitter`
//! coalesces these into one `ListingEvents::diff` report per flush; the single-entry cache helpers
//! build them through [`DiffChange::for_pane`], while the full re-read path derives
//! them here with [`diff_rows`] over the committed projections.
//!
//! Why `Move` is its own variant and how it stays minimal:
//! `../DETAILS.md` § "Reordered rows".

use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

#[cfg(test)]
use super::name_filter::NameFilter;
#[cfg(test)]
use super::visible_rows::shows;
use cmdr_fs::entry::FileEntry;
use cmdr_fs::name_fold::{composed, has_other_forms};
use cmdr_sort::SortColumn;

/// What happened to one row of a listing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum DiffChangeType {
    /// A row appeared.
    Add,
    /// A row went away.
    Remove,
    /// The row's contents changed but its sorted position didn't.
    Modify,
    /// The row's own sort key changed (an mtime bump under sort-by-date, a size change
    /// under sort-by-size), so it jumped to a new position. It carries the fresh entry,
    /// which is why it replaces rather than accompanies a [`DiffChangeType::Modify`].
    /// The frontend rides the cursor and the selection along; reporting the jump as a
    /// remove plus an add would instead leave them on whoever took the vacated row.
    Move,
}

/// A single directory diff change
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DiffChange {
    /// What happened to the row.
    #[serde(rename = "type")]
    pub change_type: DiffChangeType,
    /// The entry the row shows: the fresh one, or for `Remove` the one that went.
    pub entry: FileEntry,
    /// Position in the sorted listing: old listing for `Remove`, new listing for the rest.
    pub index: usize,
    /// Where the row sat before it moved. `Some` exactly on `Move`.
    pub previous_index: Option<usize>,
}

impl DiffChange {
    /// `entry` appeared at row `index`.
    pub(crate) fn added(entry: FileEntry, index: usize) -> Self {
        Self {
            change_type: DiffChangeType::Add,
            entry,
            index,
            previous_index: None,
        }
    }

    /// `entry` left row `index`.
    pub(crate) fn removed(entry: FileEntry, index: usize) -> Self {
        Self {
            change_type: DiffChangeType::Remove,
            entry,
            index,
            previous_index: None,
        }
    }

    /// `entry` changed in place at row `index`.
    pub(crate) fn modified(entry: FileEntry, index: usize) -> Self {
        Self {
            change_type: DiffChangeType::Modify,
            entry,
            index,
            previous_index: None,
        }
    }

    /// `entry` changed and jumped from row `previous_index` to row `index`.
    pub(crate) fn moved(entry: FileEntry, previous_index: usize, index: usize) -> Self {
        Self {
            change_type: DiffChangeType::Move,
            entry,
            index,
            previous_index: Some(previous_index),
        }
    }

    /// What one patched entry means to the pane: the rows it sat on before the
    /// patch and sits on after it. `None` when the pane shows it on neither side,
    /// which is the whole point: a dotfile write in `~` with hidden files off.
    ///
    /// Only for a patch of this ONE entry, where a row that differs means the entry
    /// itself changed places. A batch derives its moves with [`diff_rows`].
    pub(crate) fn for_pane(entry: FileEntry, rows: PaneRows) -> Option<Self> {
        match (rows.before, rows.after) {
            (None, None) => None,
            (Some(before), None) => Some(Self::removed(entry, before)),
            (None, Some(after)) => Some(Self::added(entry, after)),
            (Some(before), Some(after)) if before == after => Some(Self::modified(entry, after)),
            (Some(before), Some(after)) => Some(Self::moved(entry, before, after)),
        }
    }
}

/// Where a patched entry shows in its pane before and after the patch; `None`
/// on a side where the pane doesn't show it (hidden, scratch, not there yet, or
/// gone). A row, never an entry index: see `CachedListing::pane_rows`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PaneRows {
    pub(crate) before: Option<usize>,
    pub(crate) after: Option<usize>,
}

/// One committed transition, with indices in its own old/new row spaces.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DirectoryDiffBatch {
    /// The revision the pane must hold for this batch to apply.
    pub from_sequence: u64,
    /// The revision the pane holds once it applied this batch.
    pub sequence: u64,
    /// How many rows the pane shows after this batch.
    pub total_count: usize,
    /// How many hidden items revealing hidden files would add, counted only when
    /// `total_count` is zero (`CachedListing::hidden_count`). A batch with no
    /// changes may exist for this alone: a dotfile came or went in a folder that
    /// looks empty.
    pub hidden_count: usize,
    /// How many files the volume holds that no listing of it shows (`Volume::unlisted_files`):
    /// an archive's. Like `hidden_count`, a batch with no changes may exist for this alone.
    pub unlisted_count: usize,
    /// The row changes, in the order they apply.
    pub changes: Vec<DiffChange>,
    /// The column the rows are now ordered by, when this batch moved it: a
    /// re-read whose volume records different dates (an smbfs mount upgraded to
    /// direct SMB) re-sorts into a new effective column. `None` when it didn't
    /// move. Batches aren't merged, so the last `Some` a pane applies wins.
    pub effective_sort_by: Option<SortColumn>,
}

/// Computes the diff a pane with this `include_hidden`, quick filter, and
/// scratch visibility sees between two sorted readings of its directory.
///
/// It diffs the rows the pane shows on each side (`visible_rows::shows`), so the
/// indices are rows, an entry hidden on both sides is left out, and one that turns
/// hidden or visible arrives as a remove or an add. Committed cache transitions
/// use [`diff_rows`] with their pinned projections instead of sampling live state.
///
/// A row that survived is reported as `Move` only when it genuinely jumped the
/// queue, ❌ never for the index shift every row below an add or a remove takes.
/// The rows that kept their relative order are the longest increasing run of old
/// positions read in new order, so the smallest possible set is called moved.
#[cfg(test)]
pub(crate) fn compute_diff(
    old: &[FileEntry],
    new: &[FileEntry],
    include_hidden: bool,
    name_filter: Option<&NameFilter>,
    visibility: crate::host::ScratchVisibility,
) -> Vec<DiffChange> {
    let old: Vec<&FileEntry> = old
        .iter()
        .filter(|e| shows(e, include_hidden, name_filter, visibility))
        .collect();
    let new: Vec<&FileEntry> = new
        .iter()
        .filter(|e| shows(e, include_hidden, name_filter, visibility))
        .collect();
    diff_rows(&old, &new, |_, _| false)
}

/// Diff over rows already picked out, so an index is a row.
///
/// Rows pair up by path. A row whose path is gone pairs with a new one whose name differs only
/// in Unicode form when `same_file` proves them one file, so the cursor and the selection stay on
/// a file the folder read merely spells another way.
pub(crate) fn diff_rows(
    old: &[&FileEntry],
    new: &[&FileEntry],
    same_file: impl Fn(&FileEntry, &FileEntry) -> bool,
) -> Vec<DiffChange> {
    let mut changes = Vec::new();
    let Pairing { old_of, respelled } = pair_rows(old, new, same_file);

    // Survivors in NEW order, by where each sat in the old listing.
    let old_positions: Vec<usize> = old_of.iter().flatten().copied().collect();
    let in_order: HashSet<usize> = longest_increasing_subsequence(&old_positions).into_iter().collect();

    // Additions and survivors, in new-listing order.
    let mut survivor_rank = 0usize;
    let mut survived = vec![false; old.len()];
    for (new_index, new_entry) in new.iter().enumerate() {
        let Some(old_index) = old_of[new_index] else {
            changes.push(DiffChange::added((*new_entry).clone(), new_index));
            continue;
        };
        survived[old_index] = true;
        let rank = survivor_rank;
        survivor_rank += 1;
        if !in_order.contains(&rank) {
            changes.push(DiffChange::moved((*new_entry).clone(), old_index, new_index));
        } else if respelled.contains(&new_index) || is_entry_modified(old[old_index], new_entry) {
            changes.push(DiffChange::modified((*new_entry).clone(), new_index));
        }
    }

    // Find removals (index refers to position in old listing)
    for (old_index, old_entry) in old.iter().enumerate() {
        if !survived[old_index] {
            changes.push(DiffChange::removed((*old_entry).clone(), old_index));
        }
    }

    changes
}

/// Which old row each new row is.
struct Pairing {
    /// Per new row, the old one, if it was there.
    old_of: Vec<Option<usize>>,
    /// The new rows that pair with an old one spelled another way.
    respelled: HashSet<usize>,
}

fn pair_rows(old: &[&FileEntry], new: &[&FileEntry], same_file: impl Fn(&FileEntry, &FileEntry) -> bool) -> Pairing {
    // The old row by path, and whether a new row took it.
    let mut by_path: HashMap<Cow<'_, str>, (usize, bool)> = HashMap::with_capacity(old.len());
    // Paths more than one row has on either side: a server's two files that differ only in form,
    // which macOS spells the same.
    let mut shared: HashSet<Cow<'_, str>> = HashSet::new();
    for (index, entry) in old.iter().enumerate() {
        if by_path.insert(entry.path.wire(), (index, false)).is_some() {
            shared.insert(entry.path.wire());
        }
    }
    let mut old_of: Vec<Option<usize>> = new
        .iter()
        .map(|entry| {
            let (index, taken) = by_path.get_mut(&*entry.path.wire())?;
            if std::mem::replace(taken, true) {
                shared.insert(entry.path.wire());
            }
            Some(*index)
        })
        .collect();

    if !shared.is_empty() {
        pair_shared_paths(old, new, &shared, &mut old_of);
    }

    let mut taken = vec![false; old.len()];
    for &index in old_of.iter().flatten() {
        taken[index] = true;
    }
    let respelled = pair_look_alikes(old, new, &taken, &mut old_of, same_file);
    Pairing { old_of, respelled }
}

/// Pairs the rows of each path in `shared` by node, since the path can't tell them apart. As many
/// on both sides with no node to go by pair in order; a row left over came or went.
fn pair_shared_paths(
    old: &[&FileEntry],
    new: &[&FileEntry],
    shared: &HashSet<Cow<'_, str>>,
    old_of: &mut [Option<usize>],
) {
    type Sides = (Vec<usize>, Vec<usize>);
    let mut rows: HashMap<Cow<'_, str>, Sides> = HashMap::new();
    for (index, entry) in old.iter().enumerate().filter(|(_, e)| shared.contains(&*e.path.wire())) {
        rows.entry(entry.path.wire()).or_default().0.push(index);
    }
    for (index, entry) in new.iter().enumerate().filter(|(_, e)| shared.contains(&*e.path.wire())) {
        old_of[index] = None;
        rows.entry(entry.path.wire()).or_default().1.push(index);
    }
    for (mut before, mut after) in rows.into_values() {
        after.retain(|&new_index| {
            let node = new[new_index].node_id;
            let same = before.iter().position(|&i| node.is_some() && old[i].node_id == node);
            if let Some(position) = same {
                old_of[new_index] = Some(before.remove(position));
            }
            same.is_none()
        });
        if before.len() == after.len() {
            for (old_index, new_index) in before.into_iter().zip(after) {
                old_of[new_index] = Some(old_index);
            }
        }
    }
}

/// Pairs an old row nothing took with a new row nothing filled when they're each other's only
/// look-alike and `same_file` proves them one. Answers the new rows it paired.
fn pair_look_alikes(
    old: &[&FileEntry],
    new: &[&FileEntry],
    taken: &[bool],
    old_of: &mut [Option<usize>],
    same_file: impl Fn(&FileEntry, &FileEntry) -> bool,
) -> HashSet<usize> {
    let mut respelled = HashSet::new();
    // Per composed name, the one leftover old row, or `None` for several.
    let mut left: HashMap<String, Option<usize>> = HashMap::new();
    for (index, entry) in old.iter().enumerate().filter(|&(index, _)| !taken[index]) {
        let name = entry.listed_name();
        if has_other_forms(&name) {
            left.entry(composed(&name).into_owned())
                .and_modify(|only| *only = None)
                .or_insert(Some(index));
        }
    }
    if left.is_empty() {
        return respelled;
    }
    let mut came: HashMap<String, Option<usize>> = HashMap::new();
    for (index, entry) in new.iter().enumerate().filter(|&(index, _)| old_of[index].is_none()) {
        let name = entry.listed_name();
        if has_other_forms(&name) {
            came.entry(composed(&name).into_owned())
                .and_modify(|only| *only = None)
                .or_insert(Some(index));
        }
    }
    for (name, new_index) in came {
        if let (Some(new_index), Some(&Some(old_index))) = (new_index, left.get(&name))
            && same_file(old[old_index], new[new_index])
        {
            old_of[new_index] = Some(old_index);
            respelled.insert(new_index);
        }
    }
    respelled
}

/// Positions (into `values`) of one longest strictly increasing subsequence, via
/// patience sorting: O(n log n), which matters because this runs over every row of
/// a re-read listing.
fn longest_increasing_subsequence(values: &[usize]) -> Vec<usize> {
    // `tails[k]` is the position of the smallest tail among the increasing
    // subsequences of length `k + 1` found so far.
    let mut tails: Vec<usize> = Vec::new();
    let mut predecessor: Vec<Option<usize>> = vec![None; values.len()];

    for (position, &value) in values.iter().enumerate() {
        let length = tails.partition_point(|&tail| values[tail] < value);
        if length > 0 {
            predecessor[position] = Some(tails[length - 1]);
        }
        if length == tails.len() {
            tails.push(position);
        } else {
            tails[length] = position;
        }
    }

    let mut result = Vec::with_capacity(tails.len());
    let mut cursor = tails.last().copied();
    while let Some(position) = cursor {
        result.push(position);
        cursor = predecessor[position];
    }
    result.reverse();
    result
}

/// Check if a file entry has been modified. `is_hidden` counts: a pane showing
/// hidden files dims the row, and one hiding them loses it. Every date counts,
/// whatever the sort: the row's tooltip shows them all.
fn is_entry_modified(old: &FileEntry, new: &FileEntry) -> bool {
    old.size != new.size
        || old.modified_at != new.modified_at
        || old.created_at != new.created_at
        || old.added_at != new.added_at
        || old.permissions != new.permissions
        || old.is_directory != new.is_directory
        || old.is_symlink != new.is_symlink
        || old.is_hidden != new.is_hidden
}
