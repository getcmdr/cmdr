//! What macOS and Linux share: the host's local volume is `LocalPosixVolume`, rooted at `/`.

use std::path::Path;
use std::sync::Arc;

use cmdr_fs::volume::Volume;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_local::LocalVolume;

/// Draws the icon of the place at a native path. Blocking.
pub(crate) type RowIcons = fn(&Path) -> Option<String>;

/// The whole filesystem at `/`, under the name this OS gives its startup disk.
pub(crate) fn root_volume_named(name: &str, host: VolumeHost) -> Arc<dyn Volume> {
    Arc::new(LocalVolume::local_folder(name, "/", host))
}
