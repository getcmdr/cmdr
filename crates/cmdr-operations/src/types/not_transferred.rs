//! What a copy or move couldn't transfer and carried on past: the list its result has
//! (`carry_on.rs` fills it). Only an engine told to carry on ever makes one.

use serde::{Deserialize, Serialize};

use super::WriteOperationError;

/// The items a copy or move left out because each failed for good, while the rest went on, and those
/// it can't tell about.
///
/// ❗ An operation that has one didn't do all it was asked, whatever event it ended with.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct NotTransferred {
    /// How many files these are, the ones `items` has no room for included: a folder that failed
    /// whole counts every file in it, or 1 where the move would have renamed it as the one item it is
    /// (inside one volume). 0 only beside a `not_sure`. ❗ At least so many, where an item
    /// [holds more than anybody could count](NotTransferredItem::holds_uncounted).
    pub files: usize,
    /// The first ones, in the order they failed. Capped, so `files` can be far more.
    pub items: Vec<NotTransferredItem>,
    /// What the operation was on when a server was lost, where nobody can tell whether it landed. ❗ None
    /// of them failed, so neither `files` nor `items` has them. All of them, uncapped: an operation ends
    /// on the first, so there are as many as it had at work at once.
    #[serde(default)]
    pub not_sure: Vec<NotSureItem>,
}

/// One item that may or may not be at the destination now.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct NotSureItem {
    /// Where it was on the source. A move left the original there, except inside one volume: the rename
    /// nobody heard back about is what takes it away, so it's either here or at `place`.
    pub path: String,
    pub is_folder: bool,
    /// Where at the destination it may be.
    pub place: String,
}

/// One item a copy or move couldn't transfer.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct NotTransferredItem {
    /// Where it is, on the source: a move left it there, and every folder above it.
    pub path: String,
    /// Whether it's a folder, none of which was transferred. `false` too where nobody could tell.
    pub is_folder: bool,
    /// How many files it is: 1, or what a folder holds. A folder counts as 1 where it's empty, nobody
    /// could count it, or the move would have renamed it whole.
    pub files: usize,
    /// It's a folder that holds what nobody counted: itself or a folder in it wouldn't open, or the move
    /// would have renamed it whole. `files` says only what is known then, ❌ never what the folder holds.
    pub holds_uncounted: bool,
    /// Why. Its own `path` may name the destination, where that is what refused.
    pub reason: WriteOperationError,
    /// Something that was at the destination before still has the name this was to take: after a
    /// failed Overwrite, the original.
    pub original_stands: bool,
}

/// How many items one operation lists. Past it they are only counted.
pub(crate) const NOT_TRANSFERRED_CAP: usize = 500;
