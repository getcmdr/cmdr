//! The finished archive's spool, read for its upload: it stops and waits with the operation.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use cmdr_fs::volume::{StreamLength, VolumeError, VolumeReadStream};

use super::super::state::WriteOperationState;

/// The spool's own read, parked while the operation is paused and ended by its cancel.
pub(super) struct PausableSpoolStream {
    pub(super) inner: Box<dyn VolumeReadStream>,
    pub(super) state: Arc<WriteOperationState>,
}

impl VolumeReadStream for PausableSpoolStream {
    fn reads_through(&self) -> Option<cmdr_fs::volume::LaneKey> {
        self.inner.reads_through()
    }

    fn next_chunk(&mut self) -> Pin<Box<dyn Future<Output = Option<Result<Vec<u8>, VolumeError>>> + Send + '_>> {
        Box::pin(async move {
            if self.state.stop_or_park_async().await {
                return Some(Err(VolumeError::Cancelled("fresh ZIP upload cancelled".into())));
            }
            self.inner.next_chunk().await
        })
    }

    fn total_size(&self) -> StreamLength {
        self.inner.total_size()
    }

    fn bytes_read(&self) -> u64 {
        self.inner.bytes_read()
    }

    /// This operation's own Cancel and pause, for a destination that buffers
    /// ahead of this stream (S3).
    fn stop_signal(&self) -> cmdr_fs::volume::ScanStop {
        cmdr_fs::volume::ScanStop::new(Arc::clone(&self.state) as Arc<dyn cmdr_fs::volume::ScanStopSignal>)
    }

    fn modified_at(&self) -> Option<std::time::SystemTime> {
        self.inner.modified_at()
    }

    /// The source's own metadata, so a destination that stores it keeps it.
    fn metadata(&self, wanted: cmdr_fs::metadata::MetadataClasses) -> cmdr_fs::metadata::CarriedMetadata {
        self.inner.metadata(wanted)
    }
}
