//! What a completed operation left out, counted two ways for its summary: per
//! typed reason, and by the kind of item the user picked. Both ride
//! `WriteCompleteEvent`; `../endings.rs` counts them.

use serde::{Deserialize, Serialize};

use cmdr_operation_log::types::SkipReason;

/// How many items one completed operation left out for one typed reason. Typed,
/// never a sentence: the FE words it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SkipReasonCount {
    /// Why they were left out.
    pub reason: SkipReason,
    /// How many items: files, links, and, in a synchronize run, folders.
    pub count: usize,
}

/// The top-level items an operation landed nothing for, split the way the
/// user's SELECTION is.
///
/// ❗ Not derivable from `files_skipped`, and the summary breaks if you try.
/// `files_skipped` counts LEAVES, nested ones included, while the FE's phrase
/// ("Copied 2 files and 1 folder") is about the things the user picked. The FE
/// used to subtract the one from the other, which held only while every skip
/// was a top-level file: once a folder's child could be skipped, a Skip-All
/// over `readme.txt` + `docs/` reported "Copied 1 folder, skipped 3 files" and
/// lost the top-level file that did copy. So the engine reports both, and each
/// count is subtracted from its own kind.
///
/// A folder counts here only when NOTHING under it landed. One refused child
/// leaves its folder `Done`, because the folder did partly arrive.
// DEFAULT-OK: nothing skipped, true of an operation that skipped nothing
#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TopLevelSkipped {
    pub files: usize,
    pub folders: usize,
    /// Items nobody can tell the kind of: they were gone before the operation looked.
    pub kind_unknown: usize,
    /// Picked folders a move took something from and still left standing, because something in
    /// them stayed for a reason of its own (a link the destination can't hold, a Locked file). ❌
    /// Not among `folders`: part of them landed. A clash isn't such a reason: "skipped N" says it.
    #[serde(default)]
    pub folders_kept: usize,
}
