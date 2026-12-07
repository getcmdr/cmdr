//! Linux: the POSIX answers. No lock flags Cmdr reads and no purgeable space.

use std::path::Path;

pub(crate) use super::unix::{
    create_dir_with_mode, folder_volume, free_bytes, mode_of, remove_leaf, set_mode, symlink, with_mode, write_probe,
};

/// Linux's immutable attribute (`chattr +i`) isn't read yet, so nothing counts as locked.
pub(crate) fn is_locked_item(_path: &Path) -> bool {
    false
}

/// Linux refuses its own locks (`chattr +i`), so nothing needs refusing up front.
pub(crate) fn locked_against_removal(_path: &Path) -> bool {
    false
}

pub(crate) const ASKS_ABOUT_LOCKS: bool = false;

/// NTFS reaches this OS through drivers that differ on the inode and the birth time.
pub(crate) const NTFS_KEEPS_NODE_IDENTITY: bool = false;

/// `canonicalize` folds every alias a path can take here.
pub(crate) const CANONICAL_PATHS_MISS_ALIASES: bool = false;

/// Linux has no purgeable space, so `statvfs` is the whole answer.
pub(crate) fn important_free_bytes(_path: &Path) -> Option<u64> {
    None
}
