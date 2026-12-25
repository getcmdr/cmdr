//! Test isolation for the process-global `VolumeManager`.

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathFlavor};
use cmdr_fs::testing::test_volume_id;
use cmdr_fs::volume::{BackendKind, Retirement, VolumeId};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use super::{Volume, get_volume_manager};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{ConnectionState, VolumeError};

/// A registration in the process-global `VolumeManager`, reverted on drop.
///
/// **Why this exists.** Under plain `cargo test` a crate's tests share one
/// process, so `get_volume_manager()` is shared by every test at once. A test
/// that registers a WELL-KNOWN id (`"root"` above all) replaces what the tests
/// beside it depend on: `create_*_core(None, …)` and `write_payload_to_dir(None, …)`
/// resolve `None` to `"root"` and expect a real local-FS volume there, so a
/// leftover `InMemoryVolume` under that id turns their real-FS assertions red
/// with no hint of who swapped it. A bare `unregister` in the teardown can't
/// put back what was there before, and it never runs at all when an assertion
/// fails first. Restoring the previous value from `Drop` (which runs on unwind
/// too) keeps the swap scoped to the test that made it.
///
/// A test that can pick a UNIQUE volume id should do that instead; this is for
/// the few that have to exercise a hardcoded one. Mirrors
/// `listing::testing::TestListingGuard` (over the listing cache).
///
/// Keep the guard on the stack (`let _root = …`, never `let _ = …`): a `_`
/// binding drops immediately and the registration is gone before the test runs.
pub(crate) struct TestVolumeRegistration {
    volume_id: VolumeId,
    previous: Option<Arc<dyn Volume>>,
}

impl TestVolumeRegistration {
    /// Registers `volume` under `volume_id`, remembering whatever was there.
    ///
    /// `force_register`, because swapping in a volume with a DIFFERENT root is
    /// the whole point of the guard, and `register` keeps the incumbent there.
    pub(crate) fn install(volume_id: &str, volume: Arc<dyn Volume>) -> Self {
        let manager = get_volume_manager();
        let volume_id = test_volume_id(volume_id);
        let previous = manager.get(&volume_id);
        manager.force_register(&volume_id, volume);
        Self { volume_id, previous }
    }
}

impl Drop for TestVolumeRegistration {
    fn drop(&mut self) {
        let manager = get_volume_manager();
        match self.previous.take() {
            // `force_register`, not `register`: putting the previous value back
            // has to be unconditional, and `register` keeps the incumbent when
            // the two volumes have different roots.
            Some(previous) => manager.force_register(&self.volume_id, previous),
            None => manager.unregister(&self.volume_id),
        }
    }
}

/// `text` as an app path, a Windows drive or UNC root included on every host.
pub(crate) fn root_on_any_host(text: &str) -> AppPathBuf {
    if text.starts_with("//") || text.as_bytes().get(1) == Some(&b':') {
        return AppPathBuf::parse(text, PathFlavor::Windows).expect("a canonical Windows path");
    }
    AppPath::from_normalized(text)
        .expect("a canonical test root")
        .to_owned()
}

/// A path-addressed volume that keeps a [`Retirement`], so a test can ask
/// whether the registry told it that it's out.
///
/// The flag is SHARED with every instance a re-root produces, the way a real
/// backend shares the state its background work hangs off: an `SmbVolume`
/// re-rooted onto a surviving mount is the same share, the same session, and the
/// same watcher, so retiring one instance would stand the live one down.
pub(crate) struct RetiringVolume {
    root: AppPathBuf,
    retirement: Arc<Retirement>,
}

impl RetiringVolume {
    /// A volume rooted at `root`, plus a reader for its retirement flag.
    pub(crate) fn at(root: &str) -> (Arc<Self>, impl Fn() -> bool) {
        let retirement = Arc::new(Retirement::new());
        let reader = Arc::clone(&retirement);
        let volume = Arc::new(Self {
            root: root_on_any_host(root),
            retirement,
        });
        (volume, move || reader.is_retired())
    }
}

impl Volume for RetiringVolume {
    fn name(&self) -> &str {
        "retiring"
    }

    fn root(&self) -> &AppPath {
        &self.root
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn retirement(&self) -> Option<&Retirement> {
        Some(&self.retirement)
    }

    fn rerooted(&self, new_root: &AppPath) -> Option<Arc<dyn Volume>> {
        Some(Arc::new(Self {
            root: new_root.to_owned(),
            retirement: Arc::clone(&self.retirement),
        }))
    }

    /// With [`Self::connection_state`], a live SMB session: an upgrade finds nothing to dial.
    fn backend_kind(&self) -> BackendKind {
        BackendKind::Smb
    }

    fn connection_state(&self) -> Option<ConnectionState> {
        Some(ConnectionState::Direct)
    }

    fn addressed_at(&self, root: &AppPath) -> Option<Arc<dyn Volume>> {
        self.rerooted(root)
    }

    fn list_directory<'a>(
        &'a self,
        _path: &'a AppPath,
        _on_progress: Option<&'a (dyn Fn(cmdr_fs::volume::ListingProgress) + Sync)>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn get_metadata<'a>(
        &'a self,
        _path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<FileEntry, VolumeError>> + Send + 'a>> {
        Box::pin(async { Err(VolumeError::NotSupported) })
    }

    fn exists<'a>(&'a self, _path: &'a AppPath) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(async { false })
    }

    fn is_directory<'a>(
        &'a self,
        _path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<bool, VolumeError>> + Send + 'a>> {
        Box::pin(async { Err(VolumeError::NotSupported) })
    }
}

/// The host a volume built in this module's tests gets: the one the routes hand out.
pub(crate) fn volume_host() -> VolumeHost {
    super::route_sources::sources().volume_host()
}
