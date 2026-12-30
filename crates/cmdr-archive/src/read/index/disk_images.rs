//! What only a disk image's tree answers: its attributes, which a copy can't do without, and the
//! comparison with its own checksums.

use std::sync::Arc;

use cmdr_fs::metadata::Xattr;
use cmdr_fs::rt::Runtime;

use super::super::disk_image::{self, CheckProgress, DiskImageStore, Parsed};
use super::super::error::ArchiveError;
use super::super::name::check_joined_path;
use super::super::raw::TreeLimits;
use super::super::sidecars::SidecarLayout;
use super::super::source::ArchiveByteSource;
use super::{ArchiveIndex, EntryStore, build_index_from, normalize_lookup};

impl ArchiveIndex {
    pub(super) fn from_disk_image(source: Arc<dyn ArchiveByteSource>) -> Result<Self, ArchiveError> {
        let Parsed {
            entries,
            folders,
            image,
        } = disk_image::parse(source, TreeLimits::READER)?;
        let built = build_index_from(entries, SidecarLayout::None, TreeLimits::READER, check_joined_path)?;
        Ok(built.into_index(|files| EntryStore::DiskImage(DiskImageStore::new(image, folders, files))))
    }

    /// [`item_xattrs`](Self::item_xattrs) for an item about to be copied, where a disk image's
    /// that can't be read fail the read: they're the file system's own record of the item, and an
    /// app without one of its own can stop working.
    pub(crate) async fn copied_xattrs(
        &self,
        inner_path: &str,
        source: Arc<dyn ArchiveByteSource>,
        password: Option<&str>,
        runtime: &Runtime,
    ) -> Result<Vec<Xattr>, ArchiveError> {
        match &self.store {
            EntryStore::DiskImage(store) => store.xattrs(normalize_lookup(inner_path), source, runtime).await,
            _ => Ok(self.item_xattrs(inner_path, source, password, runtime).await),
        }
    }

    /// Compares a disk image with its own checksums, once for this index
    /// (`Volume::check_before_copying_out`). Nothing to do for any other format, whose reads
    /// check themselves, or for a `source` that isn't near.
    pub(crate) async fn check_whole(
        &self,
        source: Arc<dyn ArchiveByteSource>,
        runtime: &Runtime,
        report: impl Fn(CheckProgress) + Send + 'static,
    ) -> Result<(), ArchiveError> {
        match &self.store {
            EntryStore::DiskImage(store) if source.is_near() => store.check(source, runtime, report).await.map(drop),
            _ => Ok(()),
        }
    }

    /// Whether this is a disk image nobody has compared with its checksums.
    pub(crate) fn goes_unchecked(&self) -> bool {
        matches!(&self.store, EntryStore::DiskImage(store) if store.goes_unchecked())
    }
}
