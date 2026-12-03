//! One side of a compare, opened the way a text session opens its file
//! (`session.rs`'s `open_session_core`), minus the media and Markdown turns: a volume's
//! held reader first (SMB through smb2, no temp), else a bounded temp the host pulls
//! (an archive entry, a phone), else the local file itself.

use std::path::PathBuf;
use std::sync::Arc;

use cmdr_fs::tilde::expand_tilde;
use cmdr_fs::volume::VolumeError;

use crate::host::pulls::PreviewTemp;
use crate::origin::{SourceOrigin, open_for_viewer};
use crate::pending_open::PendingOpen;
use crate::source::OpenedFile;
use crate::volume_error::map_volume_error;
use crate::{Viewer, ViewerError};

/// A side's open file, and the temp copy it reads from when it had to be pulled.
pub(crate) struct OpenedSide {
    pub opened: OpenedFile,
    /// Held, never read: dropping the last holder removes the temp.
    pub _temp: Option<Arc<PreviewTemp>>,
}

/// Opens `path` on `volume_id`. A pull records its progress on `open` and stops once
/// `open` is abandoned.
pub(crate) fn open_side(
    viewer: &Viewer,
    path: &str,
    volume_id: &str,
    open: &PendingOpen,
) -> Result<OpenedSide, ViewerError> {
    let requested = PathBuf::from(expand_tilde(path));
    if let Some(found) = open_for_viewer(viewer.host(), viewer.runtime(), &requested, volume_id)? {
        return Ok(OpenedSide {
            opened: found.opened,
            _temp: None,
        });
    }
    let temp = viewer
        .host()
        .pulls
        .pull_for_viewer(&requested, volume_id, open)?
        .map(Arc::new);
    let file_path = temp
        .as_ref()
        .map_or_else(|| requested.clone(), |temp| temp.temp_file.clone());
    // A host with no local files (the browser, where `exists()` is always false) would
    // otherwise call every file missing.
    if !viewer.host().local_files {
        return Err(map_volume_error(
            VolumeError::NotSupported,
            None,
            &crate::volume_source::app_path_of(&requested),
        ));
    }
    if !file_path.exists() {
        return Err(ViewerError::NotFound { path: path.to_string() });
    }
    if file_path.is_dir() {
        return Err(ViewerError::IsDirectory);
    }
    let opened = SourceOrigin::Local(file_path).open()?;
    Ok(OpenedSide { opened, _temp: temp })
}
