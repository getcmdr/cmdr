//! Linux gives a number per filesystem type, ❌ never a name, so the local disks
//! `filesystem_kind::mount_is_local_disk` names are listed by number.

use std::io;
use std::path::Path;

use super::unix::statfs;

/// `f_type` of the local filesystems, from the kernel's `include/uapi/linux/magic.h` and each
/// filesystem's own source. FUSE isn't here on purpose, though it also carries local NTFS: a
/// GVFS share is FUSE.
const LOCAL_DISKS: &[u32] = &[
    0x0000_EF53, // ext2, ext3, ext4
    0x9123_683E, // btrfs
    0x5846_5342, // xfs
    0xF2F5_2010, // f2fs
    0xCA45_1A4E, // bcachefs
    0x2FC1_2FC1, // zfs
    0x7366_746E, // ntfs3
    0x5346_544E, // ntfs
    0x2011_BAB0, // exfat
    0x0000_4D44, // vfat, msdos
    0x0000_4244, // hfs
    0x0000_482B, // hfs+
    0x0102_1994, // tmpfs
    0x8584_58F6, // ramfs
    0x794C_7630, // overlay
    0x7371_7368, // squashfs
    0x0000_9660, // iso9660
    0x1501_3346, // udf
];

pub(crate) fn may_hide_links(folder: &Path) -> bool {
    // A 32-bit magic, which a target with a signed 32-bit field hands over sign-extended.
    statfs(folder).is_none_or(|stat| !LOCAL_DISKS.contains(&(stat.f_type as u32)))
}

pub(crate) fn asks_for_a_link(_path: &Path) -> io::Result<bool> {
    Ok(false)
}

pub(crate) fn may_give_links_away(_folder: &Path) -> bool {
    false
}
