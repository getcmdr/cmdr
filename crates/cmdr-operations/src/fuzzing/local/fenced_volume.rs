//! [`FencedVolume`]: the engine's one volume, with every path it's called with
//! held to the scratch folder BEFORE the call runs, a delete's and a rename's
//! too. ❗ Its root alone is no fence: on Windows a drive path names its own
//! place whatever the root (`cmdr-local`'s `anchor.rs::anchor_under`).

use std::sync::Arc;

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::volume::Volume;
use cmdr_fs::volume::host::VolumeHost;

use super::fence::Fence;
use super::world::DISK;
use crate::testing::start_native_of;
use crate::transfer::volume::Firing;

/// The scratch folder as a volume. ❌ Never `register_local_root`'s `/`.
pub(super) struct FencedVolume {
    inner: Arc<dyn Volume>,
    fence: Arc<Fence>,
}

impl FencedVolume {
    pub(super) fn around(fence: Arc<Fence>, host: VolumeHost) -> Arc<Self> {
        let inner = Arc::new(cmdr_local::LocalVolume::local_folder(DISK, fence.root(), host));
        Arc::new(Self { inner, fence })
    }

    /// The `traced by` hook: every async call goes through here first.
    fn hold(&self, method: &'static str, paths: Vec<AppPathBuf>, _fallible: bool) -> Firing {
        for path in paths {
            self.fence.hold_call(method, &start_native_of(&path));
        }
        Firing::default()
    }
}

crate::forward_volume_methods!(impl Volume for FencedVolume, inner => every_other_method; traced by hold {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
});
