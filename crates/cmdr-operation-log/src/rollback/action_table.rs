//! The per-kind inverse table: which act undoes each recorded row. Pure, and a leaf
//! of its own so the item tree (`crate::tree`, for its row roles) reads it without
//! depending on the planner, which depends on the tree.

use crate::types::{EntryType, OpKind};

/// The shape of the inverse for one item, derived purely from the op kind and the
/// item's entry type (`DETAILS.md` § "Per-kind inverse table").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum InverseAction {
    /// Remove the created file at its dest, only if it still matches the snapshot
    /// (create_file).
    RemoveFileIfUnchanged,
    /// Remove a copied file at its dest, only if it still matches the snapshot AND
    /// its original is still where it was copied from, unchanged in size: removing
    /// a copy is permanent, so it must never take the only copy left.
    RemoveCopyIfOriginalStays,
    /// Remove the archive a compress made, only if it still matches the snapshot AND every
    /// original it packed is still in place, unchanged: like a copy, it must never take
    /// the only copy left.
    RemoveArchiveIfOriginalsStay,
    /// Remove the created/copied directory at its dest, only if still empty (copy's
    /// created dirs, create_folder).
    RemoveDirIfEmpty,
    /// Move the item back from where it ended up (dest) to its original (source):
    /// move, trash restore, rename-back.
    RestoreMove,
    /// Write the file's prior Finder-tags value back, only while it still carries
    /// the value the write left (a tag write).
    RestoreTags,
    /// Write the item's prior mode, flags, and DOS attributes back, only while it still
    /// reads the values the change left (an attributes change).
    RestoreAttributes,
}

/// The inverse for one item, the ONE decision both the reversal and the dispatch
/// summary read. A directory the operation created in place is taken away again
/// whatever the op kind; everything else follows the kind's table.
pub(super) fn item_action(kind: OpKind, entry_type: EntryType, created_in_place: bool) -> Option<InverseAction> {
    if entry_type == EntryType::Dir && created_in_place {
        return Some(InverseAction::RemoveDirIfEmpty);
    }
    inverse_action(kind, entry_type)
}

/// Whether a rollback has any inverse for this row at all: [`item_action`]'s answer,
/// for readers that only need yes or no (the tree's row roles, `crate::tree`).
pub(crate) fn has_inverse(kind: OpKind, entry_type: EntryType, created_in_place: bool) -> bool {
    item_action(kind, entry_type, created_in_place).is_some()
}

/// Whether a reversal of `kind` holds its folder rows back until every file row is done,
/// then takes them deepest first (`rollback.rs`, phase two). A removal or a move back of a
/// folder needs what's inside it dealt with first, whatever order the rows were written in.
///
/// ❗ An attributes change is the exception: its rows are in WRITE order, which the forward
/// walk chose so a folder never strands its contents (a folder whose change revoked access
/// was written after them, one that granted it before), so the reversal's `seq DESC` is
/// access-safe as it stands, and holding a folder back would restore a revoked folder AFTER
/// the items it locks away (`DETAILS.md` § "An attributes change restores the exact prior
/// state").
///
/// ❗ So is a rename: each row is one hop of a whole item, in the order the hops ran, and only
/// the exact reverse of that order finds each name free (`a → b, b → c` with `b` a file and `a`
/// a folder; every hop of a swap). Exhaustive, so a new kind decides.
pub(super) fn sweeps_folders_last(kind: OpKind) -> bool {
    match kind {
        OpKind::Copy
        | OpKind::Move
        | OpKind::Delete
        | OpKind::Trash
        | OpKind::CreateFolder
        | OpKind::CreateFile
        | OpKind::ArchiveEdit
        | OpKind::Tag => true,
        OpKind::Rename | OpKind::Attributes => false,
    }
}

pub(super) fn inverse_action(kind: OpKind, entry_type: EntryType) -> Option<InverseAction> {
    match kind {
        OpKind::Copy => Some(match entry_type {
            EntryType::File => InverseAction::RemoveCopyIfOriginalStays,
            EntryType::Dir => InverseAction::RemoveDirIfEmpty,
        }),
        OpKind::CreateFile => Some(InverseAction::RemoveFileIfUnchanged),
        // Only a compress is ever rollbackable, and only over a new archive.
        OpKind::ArchiveEdit => Some(InverseAction::RemoveArchiveIfOriginalsStay),
        OpKind::CreateFolder => Some(InverseAction::RemoveDirIfEmpty),
        OpKind::Move | OpKind::Trash | OpKind::Rename => Some(InverseAction::RestoreMove),
        OpKind::Tag => Some(InverseAction::RestoreTags),
        OpKind::Attributes => Some(InverseAction::RestoreAttributes),
        // Delete is never rollbackable (gated before we reach items).
        OpKind::Delete => None,
    }
}
