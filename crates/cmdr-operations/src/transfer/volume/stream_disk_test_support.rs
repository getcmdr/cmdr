//! [`StreamDisk`]: a local disk that says it reports other programs' data streams, as NTFS does, so the
//! cells about them run on every OS. What each item holds is `DestinationStreams::pretend_for_test`'s.

use std::sync::Arc;

use cmdr_fs::metadata::{MetadataCaps, MetadataClasses};
use cmdr_fs::volume::Volume;

pub(crate) struct StreamDisk {
    inner: Arc<dyn Volume>,
}

impl StreamDisk {
    pub(crate) fn over(inner: Arc<dyn Volume>) -> Arc<Self> {
        Arc::new(Self { inner })
    }
}

super::forward_volume_methods!(impl Volume for StreamDisk, inner => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn metadata_caps(&self) -> MetadataCaps {
        let caps = self.inner.metadata_caps();
        MetadataCaps {
            reports: caps.reports | MetadataClasses::OTHER_STREAMS,
            ..caps
        }
    }
});
