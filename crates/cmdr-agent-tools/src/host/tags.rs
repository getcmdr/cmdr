//! The `Tags` seam: Finder color tags on files, written and journaled by the host.
//!
//! The host owns the I/O (a volume's extended attributes, the journal, the open panes' rows), so
//! one path writes tags for the window's menu and for an agent. The crate says WHAT to change
//! and who asked; the host answers what landed. A host without tags (every platform but macOS)
//! supplies no seam, and `tag` answers "unavailable".

use cmdr_fs::volume::VolumeId;
use std::future::Future;
use std::pin::Pin;

use cmdr_operation_log::types::{Initiator, OperationId};

/// What a tag change does to a file's color tags. Colorless (custom-named) tags are never
/// touched by `Set` or `Toggle`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagAction {
    /// Make the color tags exactly these colors.
    Set,
    /// Flip each color: on every file if any lacks it, else off every file.
    Toggle,
    /// Remove every tag, colorless ones too.
    Clear,
}

/// A Finder color.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TagColor {
    /// Red.
    Red,
    /// Orange.
    Orange,
    /// Yellow.
    Yellow,
    /// Green.
    Green,
    /// Blue.
    Blue,
    /// Purple.
    Purple,
    /// Gray.
    Gray,
}

/// One tag change over files on one volume.
#[derive(Debug, Clone)]
pub struct TagChange {
    /// The volume every path is on.
    pub volume_id: VolumeId,
    /// The files, as app paths.
    pub paths: Vec<String>,
    /// What to do to their tags.
    pub action: TagAction,
    /// The colors, in the order asked; empty for `Clear`.
    pub colors: Vec<TagColor>,
    /// Who the journal credits.
    pub initiator: Initiator,
}

/// Why a file's tags were left alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagSkipReason {
    /// The store refused the read, or nothing on this volume stores tags (an archive's insides, a
    /// server with no extended attributes).
    Unreadable,
    /// The existing value isn't a list of names Cmdr can write back whole, so a write would drop
    /// tags nobody saw.
    Undecodable,
}

/// A file a tag change left alone.
#[derive(Debug, Clone)]
pub struct TagSkip {
    /// The file, as the change named it.
    pub path: String,
    /// Why its tags are unchanged.
    pub reason: TagSkipReason,
}

/// What a tag change did.
#[derive(Debug, Clone, Default)]
pub struct TagsWritten {
    /// Files whose tags changed, and are journaled for undo.
    pub changed: u64,
    /// Files already as asked: nothing written, nothing journaled.
    pub unchanged: u64,
    /// Files left alone, each with why.
    pub skipped: Vec<TagSkip>,
    /// The journaled operation, `None` when nothing changed (or recording is off). With `changed` at
    /// 0, the write it stopped at is in doubt, and a rollback finds out.
    pub operation_id: Option<OperationId>,
    /// The file a write refused at, when the change stopped partway: the files before it did
    /// change, and are journaled.
    pub stopped_at: Option<String>,
}

/// The host's tag writes.
pub trait Tags: Send + Sync {
    /// Applies `change` and journals what landed under its initiator, even when a later file
    /// refused (those files changed). Never answers an error for a file it merely couldn't read:
    /// that file is in `skipped`.
    fn write<'a>(&'a self, change: TagChange) -> Pin<Box<dyn Future<Output = TagsWritten> + Send + 'a>>;
}
