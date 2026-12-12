//! Windows' Cloud Files placeholders (OneDrive and every other sync engine on the Cloud Files
//! API): which state a file or folder is in, read from its attributes and reparse tag alone.
//!
//! A sync engine keeps each item of its sync root as a placeholder. Its state is three
//! attribute bits the kernel sets, never the file's content:
//!
//! - **Online-only**: `FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS` (a file whose bytes live on the
//!   server; reading it downloads them) or `FILE_ATTRIBUTE_RECALL_ON_OPEN` (a folder not yet
//!   filled in). Explorer's cloud icon.
//! - **Always keep on this device**: `FILE_ATTRIBUTE_PINNED`. Explorer's solid green check.
//! - **Locally available**: everything else in a sync root (hydrated, maybe `UNPINNED` so the
//!   engine may free it). Explorer's green outline check.
//!
//! ❗ Reading the state must never hydrate the item, so it comes from a folder record
//! (`FindFirstFileExW`'s find data: the attributes and, for a reparse point, its tag) and
//! ❌ never from opening the file. The macOS twin is `SF_DATALESS`, read the same way (`stat`).
//!
//! The rule here is pure and holds on every OS, so its table is pinned everywhere; only
//! [`placeholder_state_at`] touches a disk, and only Windows has placeholders to read.

mod platform;

use std::path::Path;

/// `FILE_ATTRIBUTE_REPARSE_POINT`: the item carries a reparse point, whose tag says whose.
const REPARSE_POINT: u32 = 0x0000_0400;
/// `FILE_ATTRIBUTE_RECALL_ON_OPEN`: opening the item fetches it (a folder not yet filled in).
const RECALL_ON_OPEN: u32 = 0x0004_0000;
/// `FILE_ATTRIBUTE_PINNED`: the user asked to always keep the item on this device.
const PINNED: u32 = 0x0008_0000;
/// `FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS`: reading the item's data downloads it.
const RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
/// `IO_REPARSE_TAG_CLOUD`, with the provider-specific nibble (`IO_REPARSE_TAG_CLOUD_MASK`,
/// `0xF000`) cleared: `IO_REPARSE_TAG_CLOUD_1` through `_F` are the same tag.
const CLOUD_TAG: u32 = 0x9000_001A;
const CLOUD_TAG_MASK: u32 = 0x0000_F000;

/// A Cloud Files item's state, as Explorer's status column shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaceholderState {
    /// Not a Cloud Files item: an ordinary file or folder, or one outside every sync root.
    NotCloud,
    /// Its contents live only on the provider's servers; reading them downloads them.
    OnlineOnly,
    /// Its contents are here, and the provider may free them again.
    LocallyAvailable,
    /// Its contents are here, and the user asked the provider to always keep them.
    AlwaysKept,
}

/// The state an item's `attributes` and reparse tag (`dwReserved0` of its find data, meaningful
/// only with `FILE_ATTRIBUTE_REPARSE_POINT`) say it's in.
///
/// A recall bit alone proves a provider: only a sync engine's filter can set one. `PINNED` and
/// `UNPINNED` alone don't (`attrib +P` sets them on any file), so they count only on an item
/// that carries the cloud tag.
pub fn placeholder_state(attributes: u32, reparse_tag: u32) -> PlaceholderState {
    if holds_no_local_bytes(attributes) {
        return PlaceholderState::OnlineOnly;
    }
    let cloud_tagged = attributes & REPARSE_POINT != 0 && reparse_tag & !CLOUD_TAG_MASK == CLOUD_TAG;
    if !cloud_tagged {
        PlaceholderState::NotCloud
    } else if attributes & PINNED != 0 {
        PlaceholderState::AlwaysKept
    } else {
        PlaceholderState::LocallyAvailable
    }
}

/// Whether `attributes` mark an item whose contents aren't on this device, so reading (or, for
/// a folder, opening) it would download them. The one bit a trash or a size question needs,
/// off attributes the caller already has (`MetadataExt::file_attributes`).
pub fn holds_no_local_bytes(attributes: u32) -> bool {
    attributes & (RECALL_ON_DATA_ACCESS | RECALL_ON_OPEN) != 0
}

/// The state of the item at native `path` itself (a link isn't followed), read from its folder
/// record without opening it. `None` when the record can't be read (gone, a bad spelling), and
/// always on an OS without Cloud Files.
pub fn placeholder_state_at(path: &Path) -> Option<PlaceholderState> {
    platform::placeholder_state_at(path)
}

/// Whether the file at native `path` holds no local bytes, so reading it would make its cloud
/// provider download it: a macOS File Provider stub (`SF_DATALESS`: iCloud Drive, OneDrive,
/// Dropbox, Box, Google Drive) or a Windows Cloud Files online-only placeholder.
///
/// ❗ Metadata only: the macOS flag comes from `symlink_metadata` and the Windows one from the
/// folder record, so asking never downloads anything. `false` when the item can't be read and
/// on an OS without cloud stubs.
pub fn is_online_only_at(path: &Path) -> bool {
    platform::is_online_only_at(path)
}

#[cfg(test)]
#[path = "cloud_files_test.rs"]
mod tests;
