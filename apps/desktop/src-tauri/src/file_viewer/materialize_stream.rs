//! The byte-streaming half of `materialize.rs`: draining a volume's read stream into a temp
//! file under the cap, recording progress and stopping between chunks. The parent owns the
//! locate, the stat, the temp family, and the reaper.

use cmdr_fs::app_path::AppPath;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use super::super::ViewerError;
use super::super::pending_open::PendingOpen;
use super::super::volume_error::map_volume_error;
use cmdr_fs::deadline::unless_stopped;
use cmdr_viewer::preview_temp::StreamedMember;

use super::{MaterializedFile, TEMP_SUBDIR_PREFIX, stopped_error, temp_basename};
use crate::file_system::volume::{RoutedKind, Volume, VolumeError, VolumeReadStream};

/// Streams the file into `temp_file`, enforcing the byte-cap as a backstop against a
/// reported size that understates the real one. Records progress on `open` against
/// `declared_size` after every chunk, and stops once the viewer open is abandoned or
/// the inspector's per-path deadline flips `cancel`.
///
/// The abandon check sits BETWEEN chunks, ❌ never as a race that drops an in-flight
/// `next_chunk`: an MTP window read is a USB transaction, and dropping it mid-flight
/// is what wedges a phone. Returning drops the stream, which is the backend's cancel
/// (a network producer stops on it; see `ChannelReadStream`), so a close costs at most
/// the one chunk already on the wire: 64 KiB on ADB, 8 MiB on MTP. A file inside an archive
/// is the exception ([`unless_stopped`]).
#[allow(
    clippy::too_many_arguments,
    reason = "one pull's inputs; a struct would exist only to pass them here"
)]
pub(super) async fn stream_to_file(
    volume: &dyn Volume,
    entry_path: &AppPath,
    temp_file: &Path,
    cap: u64,
    declared_size: Option<u64>,
    routed: Option<RoutedKind>,
    open: &PendingOpen,
    cancel: Option<&AtomicBool>,
) -> Result<(), ViewerError> {
    // Out of a disk image nothing comes before the whole image was checked, which for a big one
    // takes longer than a pull may stay quiet. Everything else answers at once.
    let on_check = |check: cmdr_fs::volume::SourceCheckProgress| open.record_check(check.done_bytes, check.total_bytes);
    unless_stopped(volume.check_before_copying_out(&on_check), || {
        stopped_error(open, cancel).is_some()
    })
    .await
    .ok_or_else(|| stopped_error(open, cancel).unwrap_or(ViewerError::Cancelled))?
    .map_err(|e| map_volume_error(e, routed, entry_path))?;
    open.record_pull(0, declared_size);
    let stream = volume
        .open_read_stream(entry_path)
        .await
        .map_err(|e| map_volume_error(e, routed, entry_path))?;
    let pull = StreamPull {
        entry_path,
        cap,
        declared_size,
        routed,
        open,
        cancel,
    };
    write_stream(stream, temp_file, &pull).await
}

/// What one pull's chunk loop checks against: the cap, the progress it records, and the
/// two ways it stops.
struct StreamPull<'a> {
    entry_path: &'a AppPath,
    cap: u64,
    declared_size: Option<u64>,
    routed: Option<RoutedKind>,
    open: &'a PendingOpen,
    cancel: Option<&'a AtomicBool>,
}

impl StreamPull<'_> {
    fn stopped(&self) -> Option<ViewerError> {
        stopped_error(self.open, self.cancel)
    }

    /// The stream's next chunk, or why the pull stopped waiting for it.
    async fn next_chunk(
        &self,
        stream: &mut Box<dyn VolumeReadStream>,
    ) -> Result<Option<Result<Vec<u8>, VolumeError>>, ViewerError> {
        if self.routed != Some(RoutedKind::Archive) {
            return Ok(stream.next_chunk().await);
        }
        let next = unless_stopped(stream.next_chunk(), || self.stopped().is_some()).await;
        next.ok_or_else(|| self.stopped().unwrap_or(ViewerError::Cancelled))
    }
}

/// The chunk loop of [`stream_to_file`]: drains `stream` into `temp_file` under the cap,
/// stopping between chunks (and an archive's while it waits for one).
async fn write_stream(
    mut stream: Box<dyn VolumeReadStream>,
    temp_file: &Path,
    pull: &StreamPull<'_>,
) -> Result<(), ViewerError> {
    use std::io::Write as _;

    let mut file = std::fs::File::create(temp_file)?;
    let mut written: u64 = 0;
    while let Some(chunk) = pull.next_chunk(&mut stream).await? {
        let chunk = chunk.map_err(|e| map_volume_error(e, pull.routed, pull.entry_path))?;
        written = written.saturating_add(chunk.len() as u64);
        if written > pull.cap {
            return Err(ViewerError::TooLargeToPreview {
                size: written,
                cap: pull.cap,
            });
        }
        file.write_all(&chunk)?;
        pull.open.record_pull(written, pull.declared_size);
        if let Some(stopped) = pull.stopped() {
            return Err(stopped);
        }
    }
    file.flush()?;
    Ok(())
}

/// One member of `inspect_file`'s one-pass read of a sequential archive
/// (`crates/cmdr-tools/src/read/inspect/one_pass.rs`): `stream` (the member's bytes, already open on the
/// shared decode) written to a fresh viewer temp named after `name`, at most `cap`, stopped
/// when `cancel` flips. The same temp family, cap, and cleanup contract as
/// a single routed pull; the caller checked the size against `cap` before asking.
pub(crate) async fn stream_member_to_temp_in(
    stream: Box<dyn VolumeReadStream>,
    member: StreamedMember<'_>,
    dir: &Path,
    cap: u64,
    cancel: &AtomicBool,
) -> Result<MaterializedFile, ViewerError> {
    let cleanup_dir = dir.join(format!("{TEMP_SUBDIR_PREFIX}{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&cleanup_dir)?;
    let temp_file = cleanup_dir.join(temp_basename(member.name));
    let open = PendingOpen::new();
    let pull = StreamPull {
        entry_path: member.entry_path,
        cap,
        declared_size: Some(member.size),
        routed: Some(RoutedKind::Archive),
        open: &open,
        cancel: Some(cancel),
    };
    match write_stream(stream, &temp_file, &pull).await {
        Ok(()) => Ok(MaterializedFile { temp_file, cleanup_dir }),
        Err(e) => {
            let _ = cmdr_fs::dir_read::remove_dir_all(&cleanup_dir);
            Err(e)
        }
    }
}
