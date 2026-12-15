//! A viewer open of a file that's only in the cloud waits for its provider, with no deadline
//! (getcmdr/cmdr#1934).
//!
//! An ordinary local open gets `VIEWER_TIMEOUT` (2 s): a local read that takes longer is a
//! stuck disk, and the window offers Retry. A cloud-only file is different: its first read
//! makes the provider download the whole file, and while it does the read blocks (iCloud
//! Drive: a 400 MB file took about 2.4 s, so the deadline fired just before the bytes
//! arrived, verified by the maintainer on macOS + iCloud, 2026-12-12). So such an open waits
//! as long as the provider takes, and the window says it's downloading, with Cancel. An entry
//! inside an archive whose file is cloud-only waits the same way: the archive's load reads its
//! whole file first.
//!
//! The check reads metadata only (`cmdr_fs::cloud_files::online_only_file_behind`), so asking
//! never starts the download itself; the open does, on the person's own F3.

use std::path::Path;
use std::time::Duration;

use cmdr_fs::app_path::AppPath;
use cmdr_fs::cloud_files::{CloudDownload, OnlineOnlyFile};

use super::ViewerCloudDownload;

/// How long the metadata check may take before the open goes the ordinary way: a working
/// drive answers a `stat` at once, and one that doesn't is a hung mount, not a cloud stub.
const CHECK_TIMEOUT: Duration = Duration::from_millis(500);

/// The `viewer-cloud-download` news for an open of `path`, or `None` when the open is an
/// ordinary one: the path has no file on this machine (a server's, a phone's), or the file
/// behind it (its own, or its archive's) holds its bytes. `file_behind` is the metadata
/// check, a stand-in in tests; `home` is where the cloud folders live, naming the provider.
pub(crate) fn cloud_download_for(
    path: &AppPath,
    file_behind: impl FnOnce(&AppPath) -> Option<OnlineOnlyFile>,
    home: Option<&Path>,
) -> Option<ViewerCloudDownload> {
    // A scheme path (a server's, a phone's) has no native file, so it's never asked about.
    // Asked through the app's one text door (`app_text::native`), ❌ never a crossing of our own.
    crate::app_text::native(&path.to_text())?;
    let file = file_behind(path)?;
    Some(ViewerCloudDownload {
        download: CloudDownload::of(&file, home),
    })
}

/// [`cloud_download_for`] as the app asks it: the real metadata check, off the async threads
/// and bounded (a `stat` on a hung network mount blocks), and the provider named from the
/// folder under this user's home.
pub(crate) async fn cloud_download_of(path: &AppPath) -> Option<ViewerCloudDownload> {
    let path = path.to_owned();
    cmdr_fs::deadline::blocking_with_timeout(CHECK_TIMEOUT, None, move || {
        cloud_download_for(
            &path,
            |path| {
                cmdr_fs::cloud_files::online_only_file_behind(
                    path,
                    |file| crate::app_text::native(&file.to_text()),
                    cmdr_fs::cloud_files::online_only_size_at,
                )
            },
            dirs::home_dir().as_deref(),
        )
    })
    .await
}
