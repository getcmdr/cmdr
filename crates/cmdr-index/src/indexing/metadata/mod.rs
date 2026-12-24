//! Shared metadata extraction for the indexing module.
//!
//! Consolidates all platform-specific logic for extracting file metadata
//! (sizes, mtime, inode, nlink) into a single struct and function.

mod platform;

use std::path::Path;

use cmdr_fs::entry::TagRef;
use cmdr_fs::file_identity::{FileId, NodeStat};
use cmdr_fs::finder_tags;

/// Snapshot of filesystem metadata fields relevant to indexing.
#[derive(Debug, Clone)]
pub(crate) struct MetadataSnapshot {
    pub logical_size: Option<u64>,
    pub physical_size: Option<u64>,
    pub modified_at: Option<u64>,
    pub inode: Option<u64>,
    pub nlink: Option<u64>,
    /// Its Finder tags, empty off macOS and for a drive the index reads over a protocol.
    pub tags: Vec<TagRef>,
}

/// Extract indexing-relevant fields from an `lstat` read with its node facts
/// ([`NodeStat::lstat`]): the id and link count the hardlink dedup keys on come from
/// there, since on Windows no `std::fs::Metadata` carries them (#1466).
///
/// For directories and symlinks, sizes are `None` (they don't contribute
/// to disk usage accounting). For regular files, `logical_size` is
/// `meta.len()` and `physical_size` is `st_blocks * 512` on Unix.
///
/// Directories carry their inode (used for inode-based rename detection in
/// the live event loop on filesystems where the kernel preserves directory
/// inodes across rename (APFS/HFS+/ext4/btrfs/XFS/NTFS). Symlinks still get
/// `inode: None` since they aren't addressed by inode anywhere today.
///
/// `path` is what `stat` was read from: its Finder tags aren't in a stat, so they're read here.
pub(super) fn extract_metadata(path: &Path, stat: &NodeStat, is_dir: bool, is_symlink: bool) -> MetadataSnapshot {
    let metadata = stat.metadata();
    let modified_at = extract_mtime(metadata);
    let tags = finder_tags::read_tags(path);

    if is_symlink {
        return MetadataSnapshot {
            logical_size: None,
            physical_size: None,
            modified_at,
            inode: None,
            nlink: None,
            tags,
        };
    }

    if is_dir {
        return MetadataSnapshot {
            logical_size: None,
            physical_size: None,
            modified_at,
            inode: node_number(stat),
            nlink: None,
            tags,
        };
    }

    match platform::allocated_bytes(metadata) {
        Some(physical_size) => metadata_from_raw(
            metadata.len(),
            physical_size,
            modified_at,
            node_number(stat).unwrap_or(0),
            stat.link_count().unwrap_or(1),
            is_dir,
            is_symlink,
            tags,
        ),
        // No allocated-block count from this OS, so the logical size stands in.
        None => {
            let size = metadata.len();
            MetadataSnapshot {
                logical_size: Some(size),
                physical_size: Some(size),
                modified_at,
                inode: node_number(stat),
                // No node number, no link count: see `metadata_from_raw`.
                nlink: node_number(stat).and(stat.link_count()),
                tags,
            }
        }
    }
}

/// The 64-bit node number the store keeps, `None` for `0` (the "no inode" some
/// filesystems report), an id too wide for 64 bits (ReFS), or where the OS gives none.
fn node_number(stat: &NodeStat) -> Option<u64> {
    stat.id().and_then(FileId::node_u64).filter(|&ino| ino != 0)
}

/// Build a [`MetadataSnapshot`] from already-extracted raw filesystem values,
/// applying the SAME directory/symlink size rules as [`extract_metadata`]. This is
/// the single source of those rules: `extract_metadata` (from a `std::fs::Metadata`)
/// and the macOS `getattrlistbulk` bulk reader (from packed attribute bytes) both
/// funnel through it, so a bulk-read entry and a `symlink_metadata` entry can't
/// diverge on how sizes/inode/nlink are mapped. `physical_size` is bytes (the caller
/// has already applied `st_blocks * 512` or read `ATTR_FILE_ALLOCSIZE`).
#[allow(
    clippy::too_many_arguments,
    reason = "the raw attributes one read delivers, side by side"
)]
pub(super) fn metadata_from_raw(
    logical_size: u64,
    physical_size: u64,
    modified_at: Option<u64>,
    ino: u64,
    nlink: u64,
    is_dir: bool,
    is_symlink: bool,
    tags: Vec<TagRef>,
) -> MetadataSnapshot {
    if is_symlink {
        return MetadataSnapshot {
            logical_size: None,
            physical_size: None,
            modified_at,
            inode: None,
            nlink: None,
            tags,
        };
    }
    if is_dir {
        return MetadataSnapshot {
            logical_size: None,
            physical_size: None,
            modified_at,
            inode: if ino != 0 { Some(ino) } else { None },
            nlink: None,
            tags,
        };
    }
    MetadataSnapshot {
        logical_size: Some(logical_size),
        physical_size: Some(physical_size),
        modified_at,
        inode: if ino != 0 { Some(ino) } else { None },
        // A link count with no node to key it on can't dedup anything: the scanner's
        // dedup set would file every such multi-link file under one "inode 0" and keep
        // only the first one's bytes. Over-counting a size beats losing one.
        nlink: (ino != 0).then_some(nlink),
        tags,
    }
}

/// Extract mtime from metadata, in whole seconds since the epoch.
fn extract_mtime(metadata: &std::fs::Metadata) -> Option<u64> {
    platform::modified_secs(metadata)
}
