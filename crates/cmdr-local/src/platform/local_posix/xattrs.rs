//! `Volume`'s xattr methods on an OS path: the `xattr` crate on the blocking pool.

use cmdr_fs::dir_read::hidden_loops::refuse_acting_through;
use cmdr_fs::volume::{VolumeError, XattrAnswer, XattrNames, XattrReadMode};
use std::io;
use std::path::{Path, PathBuf};
use tokio::task::spawn_blocking;

/// Each path's answer, in order; a path the volume couldn't place (`os_path`'s typed refusal)
/// answers that refusal.
pub(super) async fn read_many(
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
pub(super) async fn list_many(paths: Vec<Result<PathBuf, VolumeError>>) -> Vec<XattrNames> {
    spawn_blocking(move || {
        let list_one = |path: PathBuf| match cmdr_fs::metadata::xattr_names_at(&path) {
            Ok(names) => Ok(names.iter().map(|name| name.to_string_lossy().into_owned()).collect()),
            Err(e) => Err(VolumeError::from_io_at(&e, &path)),
        };
        paths.into_iter().map(|path| path.and_then(list_one)).collect()
    })
    .await
    .expect("spawn_blocking xattr listing closure doesn't panic and the task is uncancelable")
}

fn read_one(path: &Path, name: &str, mode: XattrReadMode) -> XattrAnswer {
    match xattr::get(path, name) {
        Err(e) if e.kind() == io::ErrorKind::NotFound && mode == XattrReadMode::AssumePathsExist => Ok(None),
        answer => answer.map_err(|e| VolumeError::from_io_at(&e, path)),
    }
}

pub(super) async fn write(path: PathBuf, name: String, value: Vec<u8>) -> Result<(), VolumeError> {
    spawn_blocking(move || {
        // ❗ On a link that a share's mount acts through, the value would replace the content of the
        // file it leads to.
        refuse_acting_through(&path)
            .and_then(|()| xattr::set(&path, &name, &value))
            .map_err(|e| VolumeError::from_io_at(&e, &path))
    })
    .await
    .expect("spawn_blocking xattr write closure doesn't panic and the task is uncancelable")
}

pub(super) async fn remove(path: PathBuf, name: String) -> Result<(), VolumeError> {
    spawn_blocking(move || {
        // Probed first because removing an absent one answers a platform's own
        // `ENOATTR`, and the contract calls that a success.
        match refuse_acting_through(&path).and_then(|()| xattr::get(&path, &name)) {
            Ok(None) => Ok(()),
            Ok(Some(_)) => xattr::remove(&path, &name),
            Err(e) => Err(e),
        }
        .map_err(|e| VolumeError::from_io_at(&e, &path))
    })
    .await
    .expect("spawn_blocking xattr removal closure doesn't panic and the task is uncancelable")
}
