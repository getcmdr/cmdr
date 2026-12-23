//! The ONE read of an original on a local volume: every pass, live tick, retry, re-index, and
//! on-demand look goes through [`read_local_image`], because each of them hands the engine a path.
//!
//! Two rules, and both hold for whatever the index calls an image:
//!
//! - **It never downloads.** A photo whose bytes are only in the cloud comes back as
//!   [`VisionError::OnlineOnly`], and one nothing can place isn't opened either
//!   (`cmdr_fs::cloud_files::read_on_device`, getcmdr/cmdr#2421).
//! - **It takes a regular file only** ([`ImageFiles`]).

use std::io::{self, Read as _};

use cmdr_fs::cloud_files::{DeviceFiles, NotRead, read_on_device};
use cmdr_fs::native_text::os_path;

use crate::media_index::MAX_IMAGE_BYTES;
use crate::media_index::backend::VisionError;

/// The compressed bytes of the image at `path`, but only while they're on this device, and only up
/// to the shared [`MAX_IMAGE_BYTES`] cap.
///
/// `files` is a seam because only a cloud provider can make an online-only file: production hands in
/// [`ImageFiles`], and a test's own fails when such a file is opened.
pub(crate) fn read_local_image(files: &dyn DeviceFiles, path: &str) -> Result<Vec<u8>, VisionError> {
    let read = read_on_device(files, os_path(path), |file| {
        let mut bytes = Vec::new();
        file.take(MAX_IMAGE_BYTES + 1).read_to_end(&mut bytes)?;
        Ok(bytes)
    });
    match read {
        Ok(bytes) if bytes.len() as u64 > MAX_IMAGE_BYTES => Err(VisionError::Decode(format!(
            "'{path}' is over the {MAX_IMAGE_BYTES}-byte cap"
        ))),
        Ok(bytes) => Ok(bytes),
        Err(NotRead::OnlineOnly) => Err(VisionError::OnlineOnly(format!("'{path}'"))),
        // Mostly a file deleted since the walk, which can't be asked about either.
        Err(NotRead::Unknown) => Err(VisionError::Missing(format!("nothing can place '{path}'"))),
        // An ENOENT-class failure is a VANISHED source, not a bad image, so the enrich core skips it
        // quietly rather than writing a `Failed` row. By the io error KIND, never its message.
        Err(NotRead::Failed(e)) if e.kind() == io::ErrorKind::NotFound => {
            Err(VisionError::Missing(format!("'{path}': {e}")))
        }
        Err(NotRead::Failed(e)) => Err(VisionError::Decode(format!("'{path}': {e}"))),
    }
}

/// This device's files as an image engine may open them: a regular file, and nothing else.
///
/// The index picks images by NAME, so a named pipe, a device link, or a symlink called `x.jpg`
/// reaches this open, and it runs on the serialized Vision thread, where a hang wedges every pass
/// after it. So it fails closed on each:
/// - `O_NOFOLLOW` refuses a symlink (`ELOOP`). The walk already drops symlink rows; this is the
///   backstop for one swapped in since, which could point into an excluded folder.
/// - `O_NONBLOCK` keeps the open itself from blocking on a FIFO with no writer.
/// - The type check runs on the OPENED handle (`fstat`), so nothing can swap the path between the
///   check and the read.
#[cfg(unix)]
pub(crate) struct ImageFiles;

#[cfg(unix)]
impl DeviceFiles for ImageFiles {
    fn place_of(&self, path: &std::path::Path) -> cmdr_fs::cloud_files::BytesPlace {
        cmdr_fs::cloud_files::SystemFiles.place_of(path)
    }

    fn open(&self, path: &std::path::Path) -> io::Result<Box<dyn cmdr_fs::cloud_files::DeviceFile>> {
        use std::os::unix::fs::OpenOptionsExt as _;

        cmdr_fs::cloud_files::SystemFiles::opened_by(|| {
            let file = std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(path)?;
            if file.metadata()?.file_type().is_file() {
                Ok(file)
            } else {
                Err(io::Error::new(io::ErrorKind::InvalidInput, "not a regular file"))
            }
        })
    }
}

#[cfg(test)]
#[path = "local_read_test.rs"]
mod tests;
