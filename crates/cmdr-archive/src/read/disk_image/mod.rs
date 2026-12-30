//! Disk images, read-only, as one tree: a `.dmg` (Apple's UDIF container, its partition map, and
//! the HFS+ and APFS volumes inside) and an `.iso` (ISO 9660 or UDF).
//!
//! ❗ **The only place that names the `atlas-*` crates**, so another library can take their
//! place. They're young, and an image is a stranger's file, so nothing here trusts either:
//!
//! - `container.rs`: what the file is, by its last and first bytes, checked and capped
//!   BEFORE the library sees it.
//! - `bytes.rs`: the library's byte supply over [`ArchiveByteSource`], where cancel works.
//! - `disc.rs`: what an `.iso` holds.
//! - `walk.rs`: the volumes into entries, counting as it goes.
//! - `facts.rs`: names, dates, modes, and attributes as macOS shows them.
//! - `check.rs`: the image's own checksums.
//! - `store.rs`: one file's bytes and attributes.
//!
//! Every call into the library goes through [`ImageBytes::call`], so a panic in it is a damaged
//! image. `DETAILS.md` § "Disk images" has the why.

use std::collections::HashMap;
use std::sync::Arc;

use atlas_fs_core::error::Error as LibraryError;
use atlas_fs_core::fs::{FileSystem, NodeId};
use cmdr_fs::volume::DiskImageFault;

use super::error::ArchiveError;
use super::raw::{RawEntry, TreeLimits};
use super::source::ArchiveByteSource;
use bytes::ImageBytes;
use check::Checksums;

mod bytes;
mod check;
mod container;
mod disc;
mod disk;
mod facts;
mod store;
mod walk;

pub(crate) use check::CheckProgress;
pub(super) use store::DiskImageStore;

/// Which node of which volume an entry is.
#[derive(Debug, Clone, Copy)]
pub(super) struct Member {
    volume: usize,
    node: NodeId,
}

/// One volume of an image, mounted.
struct ImageVolume {
    name: String,
    kind: VolumeKind,
    files: Arc<dyn FileSystem>,
    /// The disc it's on, for a [`VolumeKind::Disc`].
    disc: Option<Arc<disc::Disc>>,
}

/// Which filesystem a volume is, for what each one gets wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VolumeKind {
    HfsPlus,
    Apfs,
    /// ISO 9660 or UDF.
    Disc,
}

/// An opened image: its volumes, the byte supply under them, and its checksums.
pub(super) struct Image {
    bytes: Arc<ImageBytes>,
    volumes: Vec<ImageVolume>,
    checksums: Checksums,
}

impl Image {
    /// Whether it's a bare disc, as every `.iso` is. The format has no checksums, so nobody
    /// expects a comparison, as with a tar.
    fn is_bare_disc(&self) -> bool {
        !self.checksums.has_a_container() && self.volumes.iter().all(|volume| volume.kind == VolumeKind::Disc)
    }
}

/// What [`parse`] hands the index: every entry with its node, and the opened image.
pub(super) struct Parsed {
    pub(super) entries: Vec<(RawEntry, Member)>,
    pub(super) folders: HashMap<String, Member>,
    pub(super) image: Image,
}

/// Opens the image in `source` and walks its volumes.
///
/// # Errors
///
/// [`ArchiveError::DiskImage`] for an image that's encrypted, of a kind nothing here reads,
/// or damaged; the shared limits' errors past `limits`; the source's own.
pub(super) fn parse(source: Arc<dyn ArchiveByteSource>, limits: TreeLimits) -> Result<Parsed, ArchiveError> {
    let bytes = Arc::new(ImageBytes::new(source.size()));
    let _bound = bytes.bind(source, Arc::new(|| true));
    let (disk, checksums) = container::open(&bytes)?;
    let volumes = container::volumes(&bytes, disk, !checksums.has_a_container())?;
    let walk::Walked { entries, folders } = walk::walk(&bytes, &volumes, limits)?;
    for disc in volumes.iter().filter_map(|volume| volume.disc.as_ref()) {
        disc.is_listed();
    }
    Ok(Parsed {
        entries,
        folders,
        image: Image {
            bytes,
            volumes,
            checksums,
        },
    })
}

/// The library's error as ours. A fault of the byte supply stays that fault; whatever else
/// the library says about bytes it got is the image's.
fn archive_error(error: LibraryError) -> ArchiveError {
    match error {
        LibraryError::Io { source, .. } => ArchiveError::from(source),
        LibraryError::PasswordRequired | LibraryError::WrongPassword => {
            disk_image(DiskImageFault::Encrypted, "a volume in it is encrypted")
        }
        LibraryError::Unsupported(what) => disk_image(DiskImageFault::Unsupported, what),
        other => damaged(other.to_string()),
    }
}

fn disk_image(fault: DiskImageFault, detail: impl Into<String>) -> ArchiveError {
    ArchiveError::DiskImage {
        fault,
        detail: detail.into(),
    }
}

fn damaged(detail: impl Into<String>) -> ArchiveError {
    disk_image(DiskImageFault::Damaged, detail)
}

fn unsupported(detail: impl Into<String>) -> ArchiveError {
    disk_image(DiskImageFault::Unsupported, detail)
}

/// The fuzz target's body (`fuzz/fuzz_targets/disk_image.rs`): `data` as an image, then its
/// check and every file, each held to a small budget.
#[cfg(feature = "fuzzing")]
pub(crate) fn fuzz(data: &[u8]) {
    store::fuzz(data);
}

#[cfg(test)]
mod check_test;
#[cfg(test)]
mod disc_test;
#[cfg(test)]
mod endless_test;
#[cfg(test)]
mod hostile_test;
#[cfg(test)]
mod images;
#[cfg(test)]
mod rules_test;
