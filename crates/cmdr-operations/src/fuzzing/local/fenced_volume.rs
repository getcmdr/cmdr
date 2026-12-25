//! [`FencedVolume`]: the engine's one volume, with every path it's called with
//! held to the scratch folder BEFORE the call runs, a delete's and a rename's
//! too. ❗ Its root alone is no fence: on Windows a drive path names its own
//! place whatever the root (`cmdr-local`'s `anchor.rs::anchor_under`).

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::os_error::OsErrorClass;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{Volume, VolumeError};

use super::fence::Fence;
use super::world::DISK;
use crate::testing::start_native_of;
use crate::transfer::volume::Firing;

/// The scratch folder as a volume. ❌ Never `register_local_root`'s `/`.
pub(super) struct FencedVolume {
    inner: Arc<dyn Volume>,
    fence: Arc<Fence>,
    /// Whether its folders count as sitting on disks of their own ([`Self::set_folders_apart`]).
    apart: AtomicBool,
}

impl FencedVolume {
    pub(super) fn around(fence: Arc<Fence>, host: VolumeHost) -> Arc<Self> {
        let inner = Arc::new(cmdr_local::LocalVolume::local_folder(DISK, fence.root(), host));
        let apart = AtomicBool::new(false);
        Arc::new(Self { inner, fence, apart })
    }

    /// While `apart`, a rename from one folder into another answers what the kernel says between
    /// two disks (`EXDEV`), so an undo brings a file home as a copy and then removes the moved one.
    pub(super) fn set_folders_apart(&self, apart: bool) {
        self.apart.store(apart, Ordering::Relaxed);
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

    fn rename<'a>(
        &'a self,
        from: &'a AppPath,
        to: &'a AppPath,
        force: bool,
    ) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        self.hold("rename", vec![from.to_owned(), to.to_owned()], true);
        if self.apart.load(Ordering::Relaxed) && from.parent() != to.parent() {
            return Box::pin(async {
                Err(VolumeError::IoError {
                    message: "two disks".into(),
                    raw_os_error: OsErrorClass::CrossDevice.host_code(),
                })
            });
        }
        self.inner.rename(from, to, force)
    }
});
