//! One offered file's bytes as a blocking, sequential read: what a COM `IStream::Read` needs.
//!
//! It blocks the CALLING thread on the volume's async stream (`tauri::async_runtime::block_on`),
//! so ❌ never call it on the UI thread or a runtime thread. On Windows the callers are COM's
//! multithreaded-apartment threads serving the drop target (`../windows/virtual_files/`). The
//! stream opens on the first read, and dropping the reader drops it, which stops the transfer
//! (MTP's `Drop` cancels the USB transfer, SMB's signals its producer): that's how a drop
//! target's Cancel reaches the device.

use std::sync::Arc;

use cmdr_fs::app_path::AppPathBuf;

use super::Resolve;
use crate::file_system::volume::{VolumeError, VolumeReadStream};

/// The sequential reader of one offered file.
pub(in crate::commands::file_system::drag::platform) struct OfferReader {
    resolve: Arc<Resolve>,
    source: AppPathBuf,
    stream: Option<Box<dyn VolumeReadStream>>,
    /// The chunk being handed out, and how far into it.
    pending: Vec<u8>,
    taken: usize,
    position: u64,
    ended: bool,
}

impl OfferReader {
    /// A reader of `source`, opened on its first read.
    pub(in crate::commands::file_system::drag::platform) fn new(resolve: Arc<Resolve>, source: AppPathBuf) -> Self {
        Self {
            resolve,
            source,
            stream: None,
            pending: Vec::new(),
            taken: 0,
            position: 0,
            ended: false,
        }
    }

    /// Bytes handed out so far.
    pub(in crate::commands::file_system::drag::platform) fn position(&self) -> u64 {
        self.position
    }

    /// Whether the file has been read to its end.
    pub(in crate::commands::file_system::drag::platform) fn ended(&self) -> bool {
        self.ended
    }

    /// Fills `buf` as far as the file goes, blocking until it's full or the file ends: fewer
    /// bytes than asked means the end (some readers take a short read as the end, so it's never
    /// short before it).
    ///
    /// # Errors
    ///
    /// The volume's error opening or reading the file. The bytes already handed out stay
    /// handed out; the reader is spent.
    pub(in crate::commands::file_system::drag::platform) fn read(
        &mut self,
        buf: &mut [u8],
    ) -> Result<usize, VolumeError> {
        let mut filled = 0;
        while filled < buf.len() {
            if self.taken == self.pending.len() {
                if self.ended {
                    break;
                }
                match self.next_chunk()? {
                    Some(chunk) => {
                        self.pending = chunk;
                        self.taken = 0;
                    }
                    None => {
                        self.ended = true;
                        break;
                    }
                }
                continue;
            }
            let count = (buf.len() - filled).min(self.pending.len() - self.taken);
            buf[filled..filled + count].copy_from_slice(&self.pending[self.taken..self.taken + count]);
            filled += count;
            self.taken += count;
        }
        self.position += filled as u64;
        Ok(filled)
    }

    /// The next chunk off the volume, opening the stream first if this is the first read.
    fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, VolumeError> {
        let resolve = Arc::clone(&self.resolve);
        let source = &self.source;
        let stream = &mut self.stream;
        tauri::async_runtime::block_on(async move {
            if stream.is_none() {
                let volume = resolve(source).ok_or_else(|| {
                    VolumeError::DeviceDisconnected("The source isn't available anymore".to_string().into())
                })?;
                *stream = Some(volume.open_read_stream(source).await?);
            }
            match stream.as_mut() {
                Some(stream) => stream.next_chunk().await.transpose(),
                None => Ok(None),
            }
        })
    }
}
