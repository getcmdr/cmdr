//! Change attributes: a managed operation that changes the mode, macOS flags, or DOS
//! attributes of the selected items and, on request, of everything inside the selected
//! folders, journaling each item's before and after so the undo puts it back exactly.
//!
//! `start.rs` refuses what can't run and spawns the op, `scan.rs` lists the tree (links are
//! skipped, a mount is a wall), and `walk.rs` writes each item in ACCESS order. Rules and
//! why: `CLAUDE.md` and `DETAILS.md` here.

use cmdr_fs::metadata::AttributeChange;
use cmdr_fs::volume::EntryKind;

mod scan;
mod skips;
mod start;
mod summary;
mod walk;

pub use summary::{AttributesSummary, BitSummary};

/// What a Change attributes operation does: the change, and whether it also reaches inside
/// the selected folders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AttributesConfig {
    /// The per-bit change. Only its touched bits change; each item keeps its own value of
    /// the rest.
    pub change: AttributeChange,
    /// Also change what's inside the selected folders, and which kinds of item there. `None`
    /// changes the selected items alone. The selected items themselves always change.
    pub inside: Option<AttributesInside>,
    /// How often progress events go out, in milliseconds.
    pub progress_interval_ms: u64,
}

/// Which items inside the selected folders a change reaches ("Also change what's inside":
/// Files, Folders, or Both). Every folder inside is still walked, so a files-only change
/// reaches the files in nested folders too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttributesInside {
    /// The files inside, never a folder.
    Files,
    /// The folders inside, never a file.
    Folders,
    /// Both.
    Both,
}

impl AttributesInside {
    /// Whether an item of `kind` inside a selected folder takes the change.
    fn takes(self, kind: EntryKind) -> bool {
        match (self, kind) {
            (_, EntryKind::Symlink) => false,
            (Self::Both, _) | (Self::Files, EntryKind::File) | (Self::Folders, EntryKind::Directory) => true,
            (Self::Files, EntryKind::Directory) | (Self::Folders, EntryKind::File) => false,
        }
    }
}

#[cfg(test)]
mod crash_tests;
#[cfg(all(test, unix))] // POSIX modes on the real disk; Windows keeps DOS attributes, no mode
mod local_tests;
#[cfg(test)]
mod start_tests;
#[cfg(test)]
mod test_support;
#[cfg(test)]
mod walk_order_tests;
#[cfg(test)]
mod walk_tests;
// The `macos` gate is load-bearing: the disk-image harness is macOS-only.
#[cfg(all(test, target_os = "macos"))]
mod real_image;
