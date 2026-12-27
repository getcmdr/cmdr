//! Linux: the POSIX answers. No lock flags Cmdr reads and no purgeable space.

use std::path::Path;

pub(crate) use super::unix::{
    HOLDS_NEW_FOLDERS_TO_THE_NAME_RULES, change_time, copy_link, create_dir_with_mode, folder_volume, free_bytes,
    is_ours, link_needs_privilege, link_refused_by_a_fat_driver, mode_of, remove_leaf, set_mode, with_mode,
    write_probe,
};

/// Linux can't be asked about one item, so its folder's write access decides.
pub(crate) fn removal_probe(_path: &Path) -> super::RemovalProbe {
    super::RemovalProbe::AsItsFolder
}

/// Linux's immutable attribute (`chattr +i`) isn't read yet, so nothing counts as locked.
pub(crate) fn is_locked_item(_path: &Path) -> bool {
    false
}

/// Taking `chattr +i` off needs root.
pub(crate) fn has_owner_lock(_path: &Path) -> bool {
    false
}

/// Linux refuses its own locks (`chattr +i`), so nothing needs refusing up front.
pub(crate) fn locked_against_removal(_path: &Path) -> bool {
    false
}

pub(crate) const ASKS_ABOUT_LOCKS: bool = false;

pub(crate) const ASKS_BEFORE_REMOVING: bool = true;

/// NTFS reaches this OS through drivers that differ on the inode and the birth time.
pub(crate) const NTFS_KEEPS_NODE_IDENTITY: bool = false;

/// Not proven for this OS's NTFS drivers, so the name rules' own answer stands.
pub(crate) const NTFS_KEEPS_NAMES_WIN32_REWRITES: bool = false;

/// Linux has no purgeable space, so `statvfs` is the whole answer.
pub(crate) fn important_free_bytes(_path: &Path) -> Option<u64> {
    None
}
