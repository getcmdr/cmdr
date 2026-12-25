//! What an operation left behind because no path on this computer reaches it: a leaf the
//! completion event carries.

use serde::{Deserialize, Serialize};

/// The items an operation couldn't take along because this computer can't look their names up: a
/// mounted share or a USB stick can list two items under one name, and only one of the two opens
/// (`crates/cmdr-operations/DETAILS.md` § "Two files under one listed name").
///
/// ❗ The operation still completes, and everything else in it went. But what's here is often the
/// only copy, so the frontend says it in a warning of its own, ❌ never as part of a count.
/// Typed, never a sentence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OutOfReach {
    /// Items no path reaches: a delete or move left them, and the folders holding them, in place;
    /// a copy or an archive is without them.
    pub unreached: Option<OutOfReachItems>,
    /// Items not brought because the destination folder lists that name for an item no path
    /// reaches, so writing it would add a second one that looks the same and replacing it can't work.
    pub names_taken: Option<OutOfReachItems>,
    /// How many of the folders a move was asked for are still in their old place because of
    /// either. The frontend counts none of them as moved.
    pub folders_kept: u32,
    /// How many of the event's `files_skipped` (and so `files_processed`) are here. None of them
    /// was at the destination already, which is what the skip wordings say.
    pub skipped_files: usize,
}

/// One reason's items in an [`OutOfReach`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OutOfReachItems {
    /// How many there are, named below or not.
    pub item_count: u32,
    /// The first few, in the order the operation met them.
    pub named: Vec<OutOfReachItem>,
}

/// An item an [`OutOfReach`] names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OutOfReachItem {
    /// Its name, as its folder lists it.
    pub name: String,
    /// The name of the folder that lists it (the destination's for a taken name).
    pub folder_name: String,
}
