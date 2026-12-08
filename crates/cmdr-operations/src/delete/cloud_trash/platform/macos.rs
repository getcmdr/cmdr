//! macOS: a third-party File Provider drive under `~/Library/CloudStorage/<domain>/`,
//! and the `SF_DATALESS` flag on the item's own `lstat`.

use std::fs::Metadata;
use std::path::Path;

use cmdr_fs::cloud_provider::{CloudProvider, locate};

/// macOS's "file is dataless object" flag, the bit a File Provider sets when it
/// evicts a file's contents and leaves a stub behind. Finder words it as
/// "online-only"; `stat -f "%Sf"` prints it as `dataless`.
///
/// Defined here because the `libc` crate doesn't export it: its `SF_*` set stops
/// at `SF_SETTABLE`, `SF_ARCHIVED`, `SF_IMMUTABLE`, and `SF_APPEND`. The value is
/// Apple's, from `/Library/Developer/CommandLineTools/SDKs/MacOSX.sdk/usr/include/sys/stat.h:359`
/// (verified on macOS 27.0 / Command Line Tools, 2026-09-17, and confirmed
/// against a real evicted Dropbox file whose `stat -f "%Sf"` reads
/// `compressed,dataless`).
const SF_DATALESS: u32 = 0x4000_0000;

/// Strictly inside `~/Library/CloudStorage/<domain>/`. Pure (path comparison
/// only, no disk).
///
/// Four deliberate exclusions:
/// - **iCloud Drive** (`~/Library/Mobile Documents/`): Finder trashes from there
///   fine, so it keeps today's behavior. If a provider ever refuses, the typed
///   refusal path already catches it.
/// - **A provider we don't know by name**
///   ([`CloudProvider::keeps_deleted_items_recoverable`]): a `CloudStorage`
///   directory isn't always a cloud service. MacDroid publishes an Android phone
///   as one, and a delete there is final, so it keeps the OS trash and its
///   refusal instead of a dialog promising a copy that doesn't exist.
/// - **The `CloudStorage` container itself**, which holds no user data.
/// - **A drive's own root** (`…/CloudStorage/Dropbox`): deleting a whole cloud
///   root permanently would take the account's entire local copy with it, so that
///   one stays with the OS trash and its refusal.
pub(crate) fn is_inside_known_cloud_drive(home: &Path, path: &Path) -> bool {
    let Some(found) = locate(home, path) else {
        return false;
    };
    found.provider != CloudProvider::ICloudDrive
        && found.provider.keeps_deleted_items_recoverable()
        && path != found.root
}

pub(crate) fn metadata_is_online_only(metadata: &Metadata) -> bool {
    use std::os::macos::fs::MetadataExt;
    metadata.st_flags() & SF_DATALESS != 0
}
