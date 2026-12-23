//! What macOS and Linux read the same way: paths go to the OS as they are, and an entry's
//! mode, owner, and allocation come off its `lstat`.

use cmdr_fs::dir_read::ReadDir;
use std::borrow::Cow;
use std::fs::{self, Metadata};
use std::io;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use cmdr_fs::entry::{get_group_name, get_owner_name};

use super::OsFields;

pub(crate) fn lstat(path: &Path) -> io::Result<Metadata> {
    fs::symlink_metadata(path)
}

pub(crate) fn stat(path: &Path) -> io::Result<Metadata> {
    fs::metadata(path)
}

pub(crate) fn read_dir(path: &Path) -> io::Result<ReadDir> {
    cmdr_fs::dir_read::read_dir(path)
}

/// The OS path is the path: its rows keep the OS path's text, which on macOS and Linux is the
/// app path's own bytes.
pub(crate) fn located(path: &Path) -> io::Result<super::Located<'_>> {
    Ok((Cow::Borrowed(path), None))
}

/// The OS path's text is already the app path's, so there's no other spelling.
pub(crate) fn app_spelling_of(_os: &Path) -> Option<PathBuf> {
    None
}

/// Not asked: the stat answers for the name as given, as it always has here.
pub(crate) fn named_exactly(_os: &Path) -> io::Result<bool> {
    Ok(true)
}

pub(crate) fn text_child(dir: &Path, name: &str) -> Option<PathBuf> {
    Some(dir.join(name))
}

pub(crate) fn mode_of(metadata: &Metadata) -> u32 {
    metadata.permissions().mode()
}

/// [`OsFields`] off a POSIX stat, with the arm's own hidden flag.
pub(crate) fn posix_fields(
    metadata: &Metadata,
    flag_hidden: bool,
    listed_flags: Option<cmdr_fs::metadata::ListedFlags>,
) -> OsFields {
    OsFields {
        physical_size: metadata.is_file().then(|| metadata.blocks() * 512),
        permissions: mode_of(metadata),
        owner: get_owner_name(metadata.uid()),
        group: get_group_name(metadata.gid()),
        flag_hidden,
        listed_flags,
        node: None,
    }
}
