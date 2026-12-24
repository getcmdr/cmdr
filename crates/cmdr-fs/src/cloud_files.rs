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

mod on_device;
mod platform;

use std::path::{Path, PathBuf};

use crate::app_path::AppPath;

use serde::{Deserialize, Serialize};

pub use on_device::{DeviceFile, DeviceFiles, NotRead, SystemFiles, read_on_device};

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

/// Runs `work` with this thread's downloads off: a read of a cloud stub fails rather than fetch it.
/// For a background reader of attributes, which nobody asked to download anything. Only macOS has
/// the switch; elsewhere `work` runs as it is, and an attribute read recalls nothing there.
///
/// # Errors
///
/// macOS wouldn't turn downloads off, so `work` didn't run.
pub fn without_downloads<T>(work: impl FnOnce() -> T) -> std::io::Result<T> {
    let _no_downloads = platform::NoDownloads::on_this_thread()?;
    Ok(work())
}

/// Where a file's bytes are, as far as asking about it can tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BytesPlace {
    /// On this device: a read downloads nothing.
    OnDevice,
    /// Only in the cloud: a read makes its provider download the file.
    OnlineOnly,
    /// It can't be asked (gone, unreadable, a link that leads nowhere). ❌ Never a reason to open.
    Unknown,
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
/// on an OS without cloud stubs. ❌ So never the gate in front of an open that mustn't download:
/// that's [`read_on_device`].
pub fn is_online_only_at(path: &Path) -> bool {
    platform::is_online_only_at(path)
}

/// How many bytes reading the file at native `path` would make its cloud provider download:
/// its size when it's online-only ([`is_online_only_at`]), `None` when it holds its bytes,
/// can't be read, or on an OS without cloud stubs. Metadata only.
pub fn online_only_size_at(path: &Path) -> Option<u64> {
    if !is_online_only_at(path) {
        return None;
    }
    crate::disk::symlink_metadata(path).ok().map(|meta| meta.len())
}

/// A file on this machine whose bytes live only in the cloud, so a read of it waits while its
/// provider downloads all `bytes` (getcmdr/cmdr#1934).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnlineOnlyFile {
    /// The file, natively spelled.
    pub path: PathBuf,
    /// Its size: what the provider downloads before the read answers.
    pub bytes: u64,
}

/// The online-only file a read of `path` makes its cloud provider download first: `path`'s
/// own file, or for a path inside an archive (`backup.zip/photos`), the archive's, since an
/// archive's read loads its whole file. `None` when that file holds its bytes, can't be read,
/// or has no native path (a server's, a phone's).
///
/// The archive is split off the APP path, whose grammar is the same on every OS (a Windows
/// native path, `\\?\C:\backup.zip\photos`, has no `/` for a native split to find). Then
/// only the file crosses, through `to_native`: the caller's own door to the OS. `size_of` reads
/// its metadata ([`online_only_size_at`], or a stand-in, since only a cloud provider can make
/// a stub), so asking downloads nothing, but it's a `stat`: ask off the async threads,
/// bounded, since a hung network mount blocks one.
pub fn online_only_file_behind(
    path: &AppPath,
    to_native: impl FnOnce(&AppPath) -> Option<PathBuf>,
    size_of: impl FnOnce(&Path) -> Option<u64>,
) -> Option<OnlineOnlyFile> {
    let file = crate::archive_format::archive_boundary_candidate_at(path)
        .map_or_else(|| path.to_owned(), |(archive, _inner)| archive);
    let native = to_native(&file)?;
    let bytes = size_of(&native)?;
    Some(OnlineOnlyFile { path: native, bytes })
}

/// A file its cloud provider downloads before Cmdr can read it, as the viewer's wait and a
/// pane's wait both say it: "Downloading {file_name} from {provider}" and its size. Facts, no
/// prose: the frontend words them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CloudDownload {
    /// The downloading file's name: the archive's, for a folder or an entry inside one.
    pub file_name: String,
    /// Who holds it, as the person knows it ("OneDrive", "iCloud Drive"), or `None` where Cmdr
    /// doesn't know the folder's provider.
    pub provider: Option<String>,
    /// Its size: how much downloads.
    pub bytes: u64,
}

impl CloudDownload {
    /// The wait for `file`, its provider read off the folder it sits in under `home`
    /// (macOS's `cloud_provider::locate`, no I/O). No `home`, no provider.
    pub fn of(file: &OnlineOnlyFile, home: Option<&Path>) -> Self {
        Self {
            file_name: file
                .path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            provider: home.and_then(|home| platform::provider_name(home, &file.path)),
            bytes: file.bytes,
        }
    }
}

#[cfg(test)]
#[path = "cloud_files_test.rs"]
mod tests;
