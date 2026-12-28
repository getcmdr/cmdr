//! Linux: mode `0600` passed to `open(2)` with `O_CREAT | O_EXCL`, so the file is owner-only from
//! the call that makes it (the umask can only take bits away). `O_EXCL` also refuses a link at the
//! name, dangling or not, so nothing redirects the create.
//!
//! A POSIX default ACL on the folder still copies its entries onto the file, but the create mode
//! caps them: the group-class bits of `0600` (none) become the file's mask, so every named entry
//! is inert (verified on Debian stable, `setfacl -d` + an `O_EXCL` `0600` create, `getfacl` showing
//! `#effective:---`, 2026-12-01). They're taken off all the same: a caller that gives the file a
//! group-readable mode later (`cmdr-agent-connect`) would raise that mask and let them in.

use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

/// Read and write for the owner, nothing for anyone else.
const OWNER_ONLY: u32 = 0o600;

/// An `O_EXCL` create at mode `0600`, with nothing of the folder's default ACL left on the file.
pub(crate) fn create_new(path: &Path) -> io::Result<File> {
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(OWNER_ONLY)
        .open(path)?;
    // Refused on a file without an ACL and on a filesystem that knows none. Whatever the reason,
    // the file is as private as `0600` made it, so nothing is lost by going on.
    // SAFETY: the descriptor is open for as long as `file` lives, and the name is NUL-terminated.
    unsafe { libc::fremovexattr(file.as_raw_fd(), c"system.posix_acl_access".as_ptr()) };
    Ok(file)
}

/// Owner-only by mode. With an ACL the group bits show its mask, so this covers named entries too.
pub(crate) fn is_private_to_current_user(path: &Path) -> io::Result<bool> {
    super::unix::is_owner_only_by_mode(path)
}
