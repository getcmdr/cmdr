//! One side of a compare, opened the way a text session opens its file
//! (`session.rs`'s `open_session_core`), minus the media and Markdown turns: a volume's
//! held reader first (SMB through smb2, no temp), else a bounded temp the host pulls
//! (an archive entry, a phone), else the local file itself, through the same
//! `origin::open_local_for_viewer` step a text session ends with.

use std::sync::Arc;

use cmdr_fs::app_path::AppPath;

use crate::host::pulls::PreviewTemp;
use crate::origin::{open_for_viewer, open_local_for_viewer};
use crate::pending_open::PendingOpen;
use crate::source::OpenedFile;
use crate::{Viewer, ViewerError};

/// A side's open file, and the temp copy it reads from when it had to be pulled.
pub(crate) struct OpenedSide {
    pub opened: OpenedFile,
    /// Held, never read: dropping the last holder removes the temp.
    pub _temp: Option<Arc<PreviewTemp>>,
}

/// Opens `requested` on `volume_id`. A pull records its progress on `open` and stops once
/// `open` is abandoned.
pub(crate) fn open_side(
    viewer: &Viewer,
    requested: &AppPath,
    volume_id: &str,
    open: &PendingOpen,
) -> Result<OpenedSide, ViewerError> {
    if let Some(found) = open_for_viewer(viewer.host(), viewer.runtime(), requested, volume_id)? {
        return Ok(OpenedSide {
            opened: found.opened,
            _temp: None,
        });
    }
    let temp = viewer
        .host()
        .pulls
        .pull_for_viewer(requested, volume_id, open)?
        .map(Arc::new);
    let (_, opened) = open_local_for_viewer(
        viewer.host(),
        requested,
        temp.as_deref().map(|temp| temp.temp_file.as_path()),
    )?;
    Ok(OpenedSide { opened, _temp: temp })
}
