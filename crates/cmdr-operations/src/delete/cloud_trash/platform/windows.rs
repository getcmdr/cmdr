//! Windows: Cloud Files placeholders (OneDrive and every other sync engine on the
//! Cloud Files API), read off their attributes and reparse tag (`cmdr_fs::cloud_files`).
//!
//! The Recycle Bin is a folder on the same drive, and a file manager that recycles
//! an online-only placeholder downloads it first (Total Commander's users hit it
//! with OneDrive), so the macOS rule holds here too. Microsoft's own wording: files
//! deleted from the cloud, online-only ones included, "don't appear in your
//! computer's Recycle Bin" (support.microsoft.com, "Restore files deleted from your
//! OneDrive", read 2026-12-08); OneDrive keeps them in its own recycle bin.

use std::fs::Metadata;
use std::os::windows::fs::MetadataExt as _;
use std::path::Path;

use cmdr_fs::cloud_files::{PlaceholderState, holds_no_local_bytes, placeholder_state_at};

/// Inside a sync root, and not its root: the item AND its folder are Cloud Files
/// items. Windows has no fixed layout like macOS's `CloudStorage` to read off the
/// path, but only a registered sync engine can make a placeholder, so the item's
/// own record is the proof. Two folder records, no file opened.
///
/// The parent half keeps a sync root's own folder (`C:\Users\…\OneDrive`) on the
/// trash, as macOS keeps a drive's root: deleting it permanently would take the
/// whole local copy. If a root ever carried no cloud tag, its direct children would
/// keep the trash too, the cautious side.
///
/// `home` is macOS's; a Windows sync root can sit anywhere.
pub(crate) fn is_inside_known_cloud_drive(_home: &Path, path: &Path) -> bool {
    let is_cloud_item =
        |path: &Path| placeholder_state_at(path).is_some_and(|state| state != PlaceholderState::NotCloud);
    is_cloud_item(path) && path.parent().is_some_and(is_cloud_item)
}

/// A FILE whose recall bit is set: its bytes live on the provider's servers. A
/// folder not yet filled in (`RECALL_ON_OPEN`) answers no, like every folder: its
/// walk answers for what's inside.
pub(crate) fn metadata_is_online_only(metadata: &Metadata) -> bool {
    !metadata.is_dir() && holds_no_local_bytes(metadata.file_attributes())
}
