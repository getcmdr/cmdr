//! macOS and Linux: `fchown`, and a rename, which is one step.

use std::fs::{File, Metadata};
use std::io;
use std::os::unix::fs::{MetadataExt, fchown};
use std::path::Path;

/// Asks only for what differs: a group usually does (macOS gives a new file its folder's), and an
/// owner changes only for root.
pub(crate) fn keep_owner(file: &File, like: &Metadata) -> io::Result<()> {
    let own = file.metadata()?;
    let user = (own.uid() != like.uid()).then_some(like.uid());
    let group = (own.gid() != like.gid()).then_some(like.gid());
    if user.is_none() && group.is_none() {
        return Ok(());
    }
    fchown(file, user, group)
}

pub(crate) fn replace(new: &Path, old: &Path) -> io::Result<()> {
    cmdr_fs::disk::rename(new, old)
}
