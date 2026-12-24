//! Windows: a link to a folder (a folder symlink, a junction) is marked as a folder itself, so
//! `DeleteFileW` refuses it as access denied, and only `RemoveDirectoryW` takes it: the link, never
//! what it leads to.

use std::io;
use std::os::windows::fs::FileTypeExt as _;
use std::path::Path;

pub(crate) fn remove_file(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        // Asked only after a refusal, so any other file costs the one call.
        Err(refused) if refused.kind() == io::ErrorKind::PermissionDenied && is_a_folder_link(path) => {
            std::fs::remove_dir(path)
        }
        removed => removed,
    }
}

fn is_a_folder_link(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink_dir())
}
