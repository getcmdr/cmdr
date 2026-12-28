//! Linux: POSIX ACLs through `exacl`, no user flags (`chattr`'s need `CAP_LINUX_IMMUTABLE`,
//! and Hidden is a dot-name), no settable birth date, and nothing that blocks a removal the
//! way macOS's Locked does. "Change attributes" writes the mode through an `O_PATH` descriptor
//! (`read_attributes`, `write_attributes`).

use std::ffi::OsString;
use std::fs::{File, Metadata};
use std::path::Path;

use super::super::attribute_steps::AttributeSyscalls;
use super::super::local_attributes::{kind_of, refused_read, unsupported, write_through};
use super::super::{
    AttributeModel, AttributeState, AttributeWriteError, ClassOutcome, DosAttributes, MODE_BITS, MetadataCaps,
    MetadataClasses, OwnerIds, RemovalLock, Unblock, UserFlags, Xattr,
};
use crate::file_identity::FileId;
use crate::log_private::LogPrivate;

pub use super::unix::Acl;
pub(crate) use super::unix::{
    list_xattrs, list_xattrs_at, local_xattr_names, mode_of, open_for_fork, open_parent_folder, probe_umask,
    read_xattr, read_xattr_at, remove_xattr_at, set_xattr_at, write_mode_at, write_mode_staged, write_xattrs,
    xattrs_at,
};

/// Only `user.*`: `system.posix_acl_*` is the ACL (`exacl` carries it), and `trusted.*` and
/// `security.*` need privileges a desktop app doesn't have.
pub(crate) fn carries_xattr(name: &OsString) -> bool {
    name.as_encoded_bytes().starts_with(b"user.")
}

/// Every carried xattr, each read whole.
pub(crate) fn local_xattrs(file: &File) -> Vec<Xattr> {
    super::unix::local_xattrs_with(file, |_| None).0
}

pub(crate) use super::no_forks::{local_xattrs_leaving_large_fork, measure_fork, read_fork_at, stream_fork};

pub(crate) fn flags_of(_meta: &Metadata) -> UserFlags {
    UserFlags::NONE
}

pub(crate) fn add_flags(_path: &Path, _flags: UserFlags) -> ClassOutcome {
    ClassOutcome::NotApplicable
}

/// A named user or group, or a default ACL, is what makes it more than the mode.
pub(crate) fn read_acl(path: &Path) -> Option<Acl> {
    match exacl::getfacl(path, None) {
        Ok(entries)
            if entries
                .iter()
                .any(|e| !e.name.is_empty() || e.flags.contains(exacl::Flag::DEFAULT)) =>
        {
            Some(Acl(entries))
        }
        Ok(_) => None,
        Err(e) => {
            log::debug!(target: "metadata", "couldn't read the ACL of {}: {e}", LogPrivate::path(path));
            None
        }
    }
}

pub(crate) fn write_acl(path: &Path, acl: &Acl) -> ClassOutcome {
    match exacl::setfacl(&[path], &acl.0, None) {
        Ok(()) => ClassOutcome::Kept,
        Err(e) => {
            log::debug!(target: "metadata", "couldn't set the ACL on {}: {e}", LogPrivate::path(path));
            ClassOutcome::Refused
        }
    }
}

pub(crate) fn clear_blockers(_path: &Path) -> Unblock {
    Unblock::NothingToClear
}

pub(crate) fn removal_lock(_path: &Path) -> RemovalLock {
    RemovalLock::Free
}

pub(crate) fn removal_lock_of(_path: &Path, _lstat: &Metadata) -> RemovalLock {
    RemovalLock::Free
}

pub(crate) use super::no_bulk_acls::{folder_acls, removal_lock_given_acl};

/// Linux can't set a creation date (`statx` reads it) and has no user flags.
pub const LOCAL_DISK_CAPS: MetadataCaps = MetadataCaps {
    stores: MetadataClasses::MODE.union(MetadataClasses::XATTRS),
    reports: MetadataClasses::CREATED
        .union(MetadataClasses::MODE)
        .union(MetadataClasses::XATTRS),
    folder_stores: MetadataClasses::MODE.union(MetadataClasses::XATTRS),
    folder_dates: true,
    staged_flags: UserFlags::NONE,
};

/// No settable birth date on Linux, and dates through `std` (`futimens`); a link's own dates
/// would need `utimensat(AT_SYMLINK_NOFOLLOW)`.
pub(crate) use super::std_dates::{CREATED_SETTABLE, is_unsupported, set_dates};

/// What `path` itself wears for "Change attributes": the mode and the node. Linux keeps no
/// user flag a process sets (`chattr` needs a capability) and no ACL this reads.
pub(crate) fn read_attributes(path: &Path) -> std::io::Result<AttributeState> {
    Ok(attributes_of(&std::fs::symlink_metadata(path)?))
}

fn attributes_of(meta: &Metadata) -> AttributeState {
    use std::os::unix::fs::PermissionsExt as _;
    AttributeState {
        mode: Some(meta.permissions().mode() & MODE_BITS),
        flags: UserFlags::NONE,
        dos: DosAttributes::NONE,
        kind: kind_of(meta),
        has_acl: false,
        system_locked: false,
        identity: FileId::of(meta),
        owner: Some(OwnerIds {
            user: std::os::unix::fs::MetadataExt::uid(meta),
            group: std::os::unix::fs::MetadataExt::gid(meta),
        }),
    }
}

/// The mode through an `O_PATH | O_NOFOLLOW` descriptor, `chmod`ed at `/proc/self/fd/<n>`:
/// what glibc 2.32+ does inside `fchmodat(…, AT_SYMLINK_NOFOLLOW)`, which our 2.31 floor answers
/// `ENOTSUP` for every path. `O_PATH` asks no access (a `000` file opens), a link opens as
/// itself, and the descriptor's `fstat` is the guards' read, so the check and the write hit one
/// inode. No `/proc` is `NotSupported`, ❌ never a `chmod(path)` fallback, which follows a link.
pub(crate) fn write_attributes(path: &Path, target: &AttributeState) -> Result<AttributeState, AttributeWriteError> {
    use std::os::unix::fs::OpenOptionsExt as _;
    // `std` adds `O_CLOEXEC`.
    let item = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_PATH | libc::O_NOFOLLOW)
        .open(path)
        .map_err(|e| refused_read(&e, path))?;
    let current = item
        .metadata()
        .map(|meta| attributes_of(&meta))
        .map_err(|e| refused_read(&e, path))?;
    write_through(
        path,
        &current,
        target,
        &AttributeModel::POSIX,
        &mut DescriptorSyscalls { item },
    )
}

struct DescriptorSyscalls {
    item: File,
}

impl AttributeSyscalls for DescriptorSyscalls {
    fn set_flags(&mut self, _flags: UserFlags) -> std::io::Result<()> {
        Err(unsupported())
    }

    fn set_mode(&mut self, mode: u32) -> std::io::Result<()> {
        use std::os::fd::AsRawFd as _;
        use std::os::unix::fs::PermissionsExt as _;
        let magic = format!("/proc/self/fd/{}", self.item.as_raw_fd());
        std::fs::set_permissions(&magic, std::fs::Permissions::from_mode(mode)).map_err(|e| {
            // The descriptor is open, so a missing name is a missing `/proc`.
            if e.kind() == std::io::ErrorKind::NotFound {
                unsupported()
            } else {
                e
            }
        })
    }

    fn set_dos(&mut self, _dos: DosAttributes) -> std::io::Result<()> {
        Err(unsupported())
    }

    fn reread(&mut self) -> std::io::Result<AttributeState> {
        self.item.metadata().map(|meta| attributes_of(&meta))
    }
}
