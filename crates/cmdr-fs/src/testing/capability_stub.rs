//! A volume that answers capability flags and refuses every read.

use std::pin::Pin;

use crate::app_path::AppPath;
use crate::entry::FileEntry;
use crate::volume::{ListingProgress, Volume, VolumeError};

/// A volume that answers the two capability questions and nothing else.
///
/// The fixture for a seam that decides from flags alone: the app's favorites add gate and drag
/// seam, and opening a file on a volume other apps can't read. Every I/O
/// method is `unreachable!`, which is the point: a stub that could be listed would invite a test
/// asserting something the seam under test doesn't own, and a seam that starts reading the disk
/// fails loudly here instead of quietly passing.
pub struct CapabilityStub {
    /// [`Volume::supports_local_fs_access`]'s answer.
    pub supports_local_fs_access: bool,
    /// [`Volume::paths_are_os_visible`]'s answer.
    pub paths_are_os_visible: bool,
}

/// Every stubbed method body: this seam doesn't get to ask.
macro_rules! never_asked {
    () => {
        unreachable!("a capability stub answers flags, never I/O")
    };
}

impl Volume for CapabilityStub {
    crate::plain_volume_answers!(plain =>
        delete_directory, resolved_path, backend_kind, links_land_last, listings_end_early, node_identity,
        reached_node, tells_links_apart, undecided_folder, unlisted_files, create_directory_errors_on_existing_dir,
        flush_writes, unknown_length_files,
    );
    fn name(&self) -> &str {
        "stub"
    }

    fn root(&self) -> &AppPath {
        AppPath::from_normalized("/Volumes/stub").expect("a canonical literal")
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn list_directory<'a>(
        &'a self,
        _path: &'a AppPath,
        _on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        never_asked!()
    }

    fn get_metadata<'a>(
        &'a self,
        _path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<FileEntry, VolumeError>> + Send + 'a>> {
        never_asked!()
    }

    fn exists<'a>(&'a self, _path: &'a AppPath) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        never_asked!()
    }

    fn is_directory<'a>(
        &'a self,
        _path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<bool, VolumeError>> + Send + 'a>> {
        never_asked!()
    }

    fn supports_local_fs_access(&self) -> bool {
        self.supports_local_fs_access
    }

    fn paths_are_os_visible(&self) -> bool {
        self.paths_are_os_visible
    }
}
