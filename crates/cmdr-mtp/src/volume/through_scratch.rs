//! An upload whose bytes come off the phone it goes to: the source is read to its
//! end into a private file on this computer first, then uploaded from there.
//!
//! A phone serves one thing at a time, so an upload that waits for a read from the
//! same phone waits for itself, holding the device lock every other call needs
//! (#2661). `DETAILS.md` § "A copy within one phone" has why the phone's own copy
//! command isn't used.

use std::fs::{File, OpenOptions};
use std::future::Future;
use std::io::{ErrorKind, Read as _, Write as _};
use std::ops::ControlFlow;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::time::SystemTime;

use cmdr_fs::rt::Runtime;
use cmdr_fs::volume::host::scratch::{ScratchDir, ScratchRefusal};
use cmdr_fs::volume::{ScanStop, StreamLength, VolumeError, VolumeReadStream};

use super::MtpVolume;

/// The copy's name inside its private folder.
const COPY_NAME: &str = "copy";

/// Bytes handed to the upload at a time.
const CHUNK: usize = 1024 * 1024;

/// The bytes both halves of the trip have moved, as one count that ends at `size`:
/// the read is the first half, the upload the second.
pub(super) fn read_half(read: u64) -> u64 {
    read / 2
}

/// [`read_half`]'s other half.
pub(super) fn upload_half(size: u64, uploaded: u64) -> u64 {
    read_half(size) + uploaded.div_ceil(2)
}

impl MtpVolume {
    /// Reads `stream` (`size` bytes, bound for `path`) into a scratch file and
    /// answers a stream over that. The file goes when the answer drops, so with
    /// the upload, however it ends; after a crash the host reaps it.
    ///
    /// Nothing is on the phone yet, so a Cancel here leaves nothing to clean up,
    /// and the phone answers other calls between two reads.
    pub(super) async fn through_scratch(
        &self,
        mut stream: Box<dyn VolumeReadStream>,
        path: &str,
        size: u64,
        on_read: &(dyn Fn(u64) -> ControlFlow<()> + Sync),
    ) -> Result<Box<dyn VolumeReadStream>, VolumeError> {
        let no_room = |available| VolumeError::NoRoomOnThisComputer {
            path: path.to_string(),
            required: size,
            available,
        };
        let runtime = self.manager.host().runtime();
        let manager = Arc::clone(&self.manager);
        // Off the async worker: asking a drive for its free space can take a while.
        let dir = on_disk(&runtime, move || Ok(manager.host().scratch().reserve_for_copy(size)))
            .await?
            .map_err(|refusal| match refusal {
                ScratchRefusal::TooLarge { cap, .. } => no_room(cap),
                ScratchRefusal::Unavailable => VolumeError::IoError {
                    message: "no scratch space on this computer for a copy within one phone".into(),
                    raw_os_error: None,
                },
            })?;
        let file: PathBuf = dir.path().join(COPY_NAME);

        let create = file.clone();
        let mut out = on_disk(&runtime, move || {
            cmdr_fs::disk::open_with(OpenOptions::new().write(true).create_new(true), &create)
                .map_err(|e| VolumeError::from_io_at(&e, &create))
        })
        .await?;
        let mut read = 0u64;
        while let Some(chunk) = stream.next_chunk().await {
            let chunk = chunk?;
            let len = chunk.len() as u64;
            if read.saturating_add(len) > size {
                return Err(VolumeError::SourceChanged(path.to_string()));
            }
            let at = file.clone();
            out = on_disk(&runtime, move || match out.write_all(&chunk) {
                Ok(()) => Ok(out),
                Err(e) if e.kind() == ErrorKind::StorageFull => Err(no_room_after(&at, size, read)),
                Err(e) => Err(VolumeError::from_io_at(&e, &at)),
            })
            .await
            .map_err(|e| match e {
                VolumeError::NoRoomOnThisComputer { available, .. } => no_room(available),
                other => other,
            })?;
            read += len;
            if on_read(read).is_break() {
                return Err(VolumeError::Cancelled("copy within one phone cancelled".into()));
            }
        }
        if read < size {
            return Err(VolumeError::SourceChanged(path.to_string()));
        }
        drop(out);

        let modified = stream.modified_at();
        let stop = stream.stop_signal();
        let open = file.clone();
        let file = on_disk(&runtime, move || {
            cmdr_fs::disk::open_with(OpenOptions::new().read(true), &open)
                .map_err(|e| VolumeError::from_io_at(&e, &open))
        })
        .await?;
        Ok(Box::new(ScratchStream {
            file: Some(file),
            size,
            read: 0,
            modified,
            stop,
            runtime,
            _dir: dir,
        }))
    }
}

/// A full disk partway through, before the caller names the item.
fn no_room_after(at: &std::path::Path, size: u64, written: u64) -> VolumeError {
    VolumeError::NoRoomOnThisComputer {
        path: at.to_string_lossy().into_owned(),
        required: size,
        available: written,
    }
}

/// `work` on the blocking pool.
async fn on_disk<T: Send + 'static>(
    runtime: &Runtime,
    work: impl FnOnce() -> Result<T, VolumeError> + Send + 'static,
) -> Result<T, VolumeError> {
    runtime.spawn_blocking(work).await.unwrap_or_else(|e| {
        Err(VolumeError::IoError {
            message: e.to_string().into(),
            raw_os_error: None,
        })
    })
}

/// The scratch file on its way up. Dropping it removes the file.
struct ScratchStream {
    /// `None` only while a read is out on the blocking pool, or after one was lost there.
    file: Option<File>,
    size: u64,
    read: u64,
    /// The source's own date, so the copy keeps it.
    modified: Option<SystemTime>,
    /// The operation's pause: the source's own park ended with its last byte.
    stop: ScanStop,
    runtime: Runtime,
    /// ❗ After `file`: fields drop in order, and Windows removes no open file.
    _dir: ScratchDir,
}

impl VolumeReadStream for ScratchStream {
    fn next_chunk(&mut self) -> Pin<Box<dyn Future<Output = Option<Result<Vec<u8>, VolumeError>>> + Send + '_>> {
        Box::pin(async move {
            // A stop needs nothing here: the upload's progress callback ends it.
            let _ = self.stop.should_stop().await;
            let mut file = self.file.take()?;
            let want = usize::try_from(self.size - self.read).unwrap_or(CHUNK).min(CHUNK);
            if want == 0 {
                return None;
            }
            let outcome = on_disk(&self.runtime, move || {
                let mut chunk = vec![0u8; want];
                file.read_exact(&mut chunk).map_err(|e| VolumeError::IoError {
                    message: e.to_string().into(),
                    raw_os_error: None,
                })?;
                Ok((file, chunk))
            })
            .await;
            Some(outcome.map(|(file, chunk)| {
                self.file = Some(file);
                self.read += chunk.len() as u64;
                chunk
            }))
        })
    }

    fn total_size(&self) -> StreamLength {
        StreamLength::Known(self.size)
    }

    fn bytes_read(&self) -> u64 {
        self.read
    }

    fn modified_at(&self) -> Option<SystemTime> {
        self.modified
    }

    fn stop_signal(&self) -> ScanStop {
        self.stop.clone()
    }
}
