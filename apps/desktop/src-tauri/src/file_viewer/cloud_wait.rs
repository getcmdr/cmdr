//! A viewer open of a file that's only in the cloud waits for its provider, with no deadline
//! (getcmdr/cmdr#1934).
//!
//! An ordinary local open gets `VIEWER_TIMEOUT` (2 s): a local read that takes longer is a
//! stuck disk, and the window offers Retry. A cloud-only file is different: its first read
//! makes the provider download the whole file, and while it does the read blocks (iCloud
//! Drive: a 400 MB file took about 2.4 s, so the deadline fired just before the bytes
//! arrived, verified by the maintainer on macOS + iCloud, 2026-12-12). So such an open waits
//! as long as the provider takes, and the window says it's downloading, with Cancel.
//!
//! The check reads metadata only (`cmdr_fs::cloud_files::is_online_only_at`), so asking
//! never starts the download itself; the open does, on the person's own F3.

use std::path::Path;

use cmdr_fs::app_path::AppPath;

use super::ViewerCloudDownload;

/// The `viewer-cloud-download` news for an open of `path`, or `None` when the open is an
/// ordinary one: the path has no file on this machine (a server's, a phone's), or its file
/// holds its bytes. `online_only` is the metadata check, `provider_of` names who holds a
/// native path (`platform::cloud_provider_name`), both stand-ins in tests.
pub(crate) fn cloud_download_for(
    path: &AppPath,
    online_only: impl FnOnce(&Path) -> bool,
    provider_of: impl FnOnce(&Path) -> Option<String>,
) -> Option<ViewerCloudDownload> {
    // Through the app's one text door (`app_text::native`), ❌ never a crossing of our own:
    // a scheme path (a server's, a phone's) has no native file and answers `None`.
    let native = path.to_text().ok().and_then(|text| crate::app_text::native(&text))?;
    if !online_only(&native) {
        return None;
    }
    Some(ViewerCloudDownload {
        provider: provider_of(&native),
    })
}

/// [`cloud_download_for`] as the app asks it: the real metadata check, and the provider named
/// from the folder under this user's home.
pub(crate) fn cloud_download_of(path: &AppPath) -> Option<ViewerCloudDownload> {
    cloud_download_for(path, cmdr_fs::cloud_files::is_online_only_at, |native| {
        dirs::home_dir().and_then(|home| super::platform::cloud_provider_name(&home, native))
    })
}
