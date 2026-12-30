//! Comparing a disk image with its own checksums before a copy takes anything out of it
//! (`Volume::check_before_copying_out`).

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use cmdr_fs::archive_format::ArchiveFormat;
use cmdr_fs::rt::time;
use cmdr_fs::volume::{SourceCheckProgress, VolumeError};

use super::{ArchiveVolume, to_volume_error};

/// How often a waiting copy hears how far the check is.
const REPORT_EVERY: Duration = Duration::from_millis(100);

impl ArchiveVolume {
    /// Compares a disk image, and hands how far it is to `on_progress`. Dropping it stops the
    /// check. Every other format answers at once.
    pub(super) async fn check_image(
        &self,
        on_progress: &(dyn Fn(SourceCheckProgress) + Sync),
    ) -> Result<(), VolumeError> {
        if !matches!(self.format, ArchiveFormat::DiskImage(_)) {
            return Ok(());
        }
        let (index, source, lease) = self.load().await?;
        let (done, total) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)));
        let (counted, whole) = (Arc::clone(&done), Arc::clone(&total));
        let runtime = self.host.runtime();
        let check = index.check_whole(source, &runtime, move |progress| {
            whole.store(progress.total, Ordering::Relaxed);
            counted.store(progress.done, Ordering::Relaxed);
        });
        let mut check = std::pin::pin!(check);
        let checked = loop {
            tokio::select! {
                biased;
                checked = &mut check => break checked,
                () = time::sleep(REPORT_EVERY) => {
                    let progress = SourceCheckProgress {
                        done_bytes: done.load(Ordering::Relaxed),
                        total_bytes: total.load(Ordering::Relaxed),
                    };
                    if progress.total_bytes > 0 {
                        on_progress(progress);
                    }
                }
            }
        };
        lease.close().await;
        checked.map_err(to_volume_error)
    }
}
