//! The first bytes of a source of unknown length, read before a request goes
//! out: one that ends within them has a known length after all, and goes up as
//! any small file does. `DETAILS.md` § "An upload of unknown length".

use std::collections::VecDeque;
use std::pin::Pin;
use std::time::SystemTime;

use cmdr_fs::metadata::{CarriedMetadata, MetadataClasses};
use cmdr_fs::volume::{ScanStop, StoredProgress, StreamLength, VolumeError, VolumeReadStream};

/// The most bytes a source may hold and still be sent as a small file of known
/// length. ❗ Every parallel upload holds up to this much in memory, plus the one
/// source piece that ran past it, so it stays small.
pub(super) const READ_AHEAD: u64 = 1024 * 1024;

/// Reads `stream` until it ends or has yielded more than `limit` bytes. Hands
/// back its length, known only if it ended, and the stream, which starts from the
/// first byte again.
///
/// ❗ A source of exactly `limit` bytes is asked once more, so its end shows.
/// ❌ Never asked again past its end: a stream needn't answer twice.
pub(super) async fn read_ahead(
    mut stream: Box<dyn VolumeReadStream>,
    limit: u64,
) -> Result<(StreamLength, Box<dyn VolumeReadStream>), VolumeError> {
    let mut held = VecDeque::new();
    let mut total = 0;
    let mut ended = false;
    while total <= limit {
        match stream.next_chunk().await {
            None => {
                ended = true;
                break;
            }
            Some(piece) => {
                let piece = piece?;
                total += piece.len() as u64;
                held.push_back(piece);
            }
        }
    }
    // ❗ Known by its end alone, ❌ not by what `stream` says of itself: the caller
    // asked because it doesn't vouch for that.
    let length = if ended {
        StreamLength::Known(total)
    } else {
        StreamLength::Unknown
    };
    let read = ReadAhead {
        held,
        length,
        read: 0,
        stream,
    };
    Ok((length, Box::new(read)))
}

/// A stream whose first pieces are in hand already.
struct ReadAhead {
    held: VecDeque<Vec<u8>>,
    /// What the source held in all, if it ended.
    length: StreamLength,
    /// Bytes handed on so far.
    read: u64,
    stream: Box<dyn VolumeReadStream>,
}

impl VolumeReadStream for ReadAhead {
    fn next_chunk(&mut self) -> Pin<Box<dyn Future<Output = Option<Result<Vec<u8>, VolumeError>>> + Send + '_>> {
        Box::pin(async move {
            let next = match self.held.pop_front() {
                Some(piece) => Some(Ok(piece)),
                None if self.length != StreamLength::Unknown => None,
                None => self.stream.next_chunk().await,
            };
            if let Some(Ok(piece)) = &next {
                self.read += piece.len() as u64;
            }
            next
        })
    }

    fn total_size(&self) -> StreamLength {
        self.length
    }

    fn bytes_read(&self) -> u64 {
        self.read
    }

    fn modified_at(&self) -> Option<SystemTime> {
        self.stream.modified_at()
    }

    fn metadata(&self, wanted: MetadataClasses) -> CarriedMetadata {
        self.stream.metadata(wanted)
    }

    fn metadata_outline(&self, wanted: MetadataClasses) -> CarriedMetadata {
        self.stream.metadata_outline(wanted)
    }

    fn stop_signal(&self) -> ScanStop {
        self.stream.stop_signal()
    }

    fn stored_progress(&self) -> Option<StoredProgress> {
        self.stream.stored_progress()
    }
}
