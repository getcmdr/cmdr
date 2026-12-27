//! [`BytesReadStream`]: bytes already in hand, for a backend whose one write is
//! `write_from_stream` and whose `create_file` goes through it (MTP, ADB).

use std::future::Future;
use std::pin::Pin;

use super::{StreamLength, VolumeError, VolumeReadStream};

/// A stream over bytes already in hand, for `create_file`'s small payload.
///
/// ❌ Not a general-purpose reader: the only caller holds the bytes already,
/// by contract (`Volume::create_file` takes a slice), so nothing here
/// pre-buffers a file.
pub struct BytesReadStream {
    bytes: Option<Vec<u8>>,
    total: u64,
    read: u64,
}

impl BytesReadStream {
    /// The whole of `bytes`, as one chunk.
    pub fn new(bytes: Vec<u8>) -> Self {
        let total = bytes.len() as u64;
        Self {
            bytes: Some(bytes),
            total,
            read: 0,
        }
    }
}

impl VolumeReadStream for BytesReadStream {
    fn next_chunk(&mut self) -> Pin<Box<dyn Future<Output = Option<Result<Vec<u8>, VolumeError>>> + Send + '_>> {
        Box::pin(async move {
            let bytes = self.bytes.take()?;
            if bytes.is_empty() {
                return None;
            }
            self.read += bytes.len() as u64;
            Some(Ok(bytes))
        })
    }

    fn total_size(&self) -> StreamLength {
        StreamLength::Known(self.total)
    }

    fn bytes_read(&self) -> u64 {
        self.read
    }

    fn modified_at(&self) -> Option<std::time::SystemTime> {
        // `create_file`'s fresh bytes: the device stamps its own date.
        None
    }
}
