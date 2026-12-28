//! `Volume`'s xattr methods on an OS path, for both siblings, on the blocking pool. What an OS's
//! disk keeps one in is `cmdr_fs::metadata`'s arms' business: xattrs on macOS and Linux, NTFS
//! streams on Windows.

use std::io;
use std::path::{Path, PathBuf};

use cmdr_fs::dir_read::hidden_loops::refuse_acting_through;
use cmdr_fs::metadata::{remove_xattr_at, set_xattr_at, xattr_at, xattr_names_at};
use cmdr_fs::os_error::OsErrorClass;
use cmdr_fs::volume::{VolumeError, XattrAnswer, XattrNames, XattrReadMode};
use tokio::task::spawn_blocking;

use crate::streams::error_at;

/// `NotSupported` where the disk keeps no xattrs, or has no place for this one.
fn refusal(e: &io::Error, path: &Path) -> VolumeError {
    if e.kind() == io::ErrorKind::Unsupported || OsErrorClass::of_io(e) == Some(OsErrorClass::Unsupported) {
        return VolumeError::NotSupported;
    }
    error_at(e, path)
}

/// Each path's answer, in order; a path the volume couldn't place (its typed refusal) answers that.
pub(crate) async fn read_many(
    paths: Vec<Result<PathBuf, VolumeError>>,
    name: String,
    mode: XattrReadMode,
) -> Vec<XattrAnswer> {
    spawn_blocking(move || {
        paths
            .into_iter()
            .map(|path| path.and_then(|path| read_one(&path, &name, mode)))
            .collect()
    })
    .await
    .expect("spawn_blocking xattr read closure doesn't panic and the task is uncancelable")
}

/// The names each path carries, in order; a refusal is that path's `Err`.
pub(crate) async fn list_many(paths: Vec<Result<PathBuf, VolumeError>>) -> Vec<XattrNames> {
    spawn_blocking(move || {
        let list_one = |path: PathBuf| match xattr_names_at(&path) {
            Ok(names) => Ok(names.iter().map(|name| name.to_string_lossy().into_owned()).collect()),
            Err(e) => Err(refusal(&e, &path)),
        };
        paths.into_iter().map(|path| path.and_then(list_one)).collect()
    })
    .await
    .expect("spawn_blocking xattr listing closure doesn't panic and the task is uncancelable")
}

fn read_one(path: &Path, name: &str, mode: XattrReadMode) -> XattrAnswer {
    // allowed-native-text: an xattr key, not a path
    match xattr_at(path, name.as_ref()) {
        Err(e) if e.kind() == io::ErrorKind::NotFound && mode == XattrReadMode::AssumePathsExist => Ok(None),
        answer => answer.map_err(|e| refusal(&e, path)),
    }
}

pub(crate) async fn write(path: PathBuf, name: String, value: Vec<u8>) -> Result<(), VolumeError> {
    spawn_blocking(move || {
        // ❗ On a link that a share's mount acts through, the value would replace the content of the
        // file it leads to.
        refuse_acting_through(&path)
            // allowed-native-text: an xattr key, not a path
            .and_then(|()| set_xattr_at(&path, name.as_ref(), &value))
            .map_err(|e| refusal(&e, &path))
    })
    .await
    .expect("spawn_blocking xattr write closure doesn't panic and the task is uncancelable")
}

pub(crate) async fn remove(path: PathBuf, name: String) -> Result<(), VolumeError> {
    spawn_blocking(move || {
        refuse_acting_through(&path)
            // allowed-native-text: an xattr key, not a path
            .and_then(|()| remove_xattr_at(&path, name.as_ref()))
            .map_err(|e| refusal(&e, &path))
    })
    .await
    .expect("spawn_blocking xattr removal closure doesn't panic and the task is uncancelable")
}
