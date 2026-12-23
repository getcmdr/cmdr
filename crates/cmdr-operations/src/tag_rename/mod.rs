//! Rename a Finder tag across files: a managed operation that finds every item carrying the
//! tag within a reach (one folder, a folder and everything inside, or a list of items
//! Spotlight found), then rewrites each one's `_kMDItemUserTags`, journaling its exact before
//! and after so History puts every file back. A cancel stops before the next item and keeps
//! what changed (`RollbackSupport::AttributeChange`).
//!
//! The per-file rule (which spelling renames, what a merge keeps) is
//! `cmdr_fs::finder_tags::renamed`; `start.rs` refuses what can't run and spawns the op;
//! `walk.rs` finds and writes. Rules and why: `CLAUDE.md` and `DETAILS.md` here.

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::finder_tags::TagRename;

pub use count::TagRenameCount;

mod count;
mod start;
mod walk;

/// What a tag rename does and where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagRenameConfig {
    /// The rename: from, to, and the color a merge takes.
    pub rename: TagRename,
    /// Where it looks for files carrying the tag.
    pub reach: TagRenameReach,
    /// How often progress events go out, in milliseconds.
    pub progress_interval_ms: u64,
}

/// Where a tag rename looks. ❗ Files outside it keep the old name: the dialog says so.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TagRenameReach {
    /// The items directly in this folder.
    Folder(AppPathBuf),
    /// This folder's items and everything inside its folders. A link is never followed and a
    /// folder where another drive is mounted is never entered.
    FolderAndInside(AppPathBuf),
    /// These items (Spotlight's hits on a local disk). Each is read again before its write,
    /// since an index can lag.
    Items(Vec<AppPathBuf>),
}

#[cfg(test)]
mod crash_tests;
#[cfg(test)]
mod walk_tests;
