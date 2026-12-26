//! Test doubles for a registry's volumes and roots, shared with the app's own tests.

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathFlavor};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::volume::{BackendKind, ConnectionState, Retirement, Volume, VolumeError};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

pub use super::test_routes::test_registry;

/// `text` as an app path, a Windows drive or UNC root included on every host.
pub fn root_on_any_host(text: &str) -> AppPathBuf {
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
pub struct RetiringVolume {
    root: AppPathBuf,
    retirement: Arc<Retirement>,
}

impl RetiringVolume {
    /// A volume rooted at `root`, plus a reader for its retirement flag.
    pub fn at(root: &str) -> (Arc<Self>, impl Fn() -> bool) {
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
    cmdr_fs::plain_volume_answers!(plain =>
        delete_directory, resolved_path, links_land_last, listings_end_early, node_identity, reached_node,
        supports_local_fs_access, tells_links_apart, undecided_folder, unlisted_files,
        create_directory_errors_on_existing_dir, flush_writes, unknown_length_files,
    );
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
