//! Removing and renaming on a POSIX disk: the bodies behind `LocalPosixVolume`'s `Volume` methods.

use super::{LocalPosixVolume, rename_local_exclusive};
use crate::rename_volume_error;
use cmdr_fs::app_path::AppPath;
use cmdr_fs::dir_read::hidden_loops::refuse_acting_through;
use cmdr_fs::dir_read::remove_empty_dir;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::{CancellationToken, VolumeError};
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use tokio::task::spawn_blocking;

impl LocalPosixVolume {
    pub(super) fn delete_impl<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        let abs_path = self.os_path(path);
        Box::pin(async move {
            let abs_path = abs_path?;
            spawn_blocking(move || {
                let metadata = std::fs::symlink_metadata(&abs_path).map_err(|e| {
                    log::warn!(
                        target: "local_posix",
                        "delete: stat failed for {}: {} (kind={:?}, errno={:?})",
                        LogPrivate::path(&abs_path),
                        e,
                        e.kind(),
                        e.raw_os_error()
                    );
                    VolumeError::from_io_at(&e, &abs_path)
                })?;
                let result = match metadata.is_dir() {
                    true => remove_empty_dir(&abs_path),
                    false => super::remove_leaf(&abs_path),
                };
                result.map_err(|e| {
                    log::warn!(
                        target: "local_posix",
                        "delete: {} {} failed: {} (kind={:?}, errno={:?})",
                        if metadata.is_dir() { "remove_empty_dir" } else { "remove_file" },
                        LogPrivate::path(&abs_path),
                        e,
                        e.kind(),
                        e.raw_os_error()
                    );
                    VolumeError::from_io_at(&e, &abs_path)
                })?;
                Ok(())
            })
            .await
            .expect("spawn_blocking delete closure doesn't panic and the task is uncancelable")
        })
    }

    pub(super) fn delete_directory_impl<'a>(
        &'a self,
        path: &'a AppPath,
        _cancel: Option<&'a CancellationToken>,
    ) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        let abs_path = self.os_path(path);
        Box::pin(async move {
            let abs_path = abs_path?;
            spawn_blocking(move || {
                remove_empty_dir(&abs_path).map_err(|e| {
                    if e.kind() == io::ErrorKind::NotADirectory {
                        return VolumeError::NotFound(abs_path.to_string_lossy().into_owned());
                    }
                    log::warn!(
                        target: "local_posix",
                        "delete_directory: {} failed: {} (kind={:?}, errno={:?})",
                        LogPrivate::path(&abs_path),
                        e,
                        e.kind(),
                        e.raw_os_error()
                    );
                    VolumeError::from_io_at(&e, &abs_path)
                })
            })
            .await
            .expect("spawn_blocking delete closure doesn't panic and the task is uncancelable")
        })
    }

    pub(super) fn rename_impl<'a>(
        &'a self,
        from: &'a AppPath,
        to: &'a AppPath,
        force: bool,
    ) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        let ends = self
            .os_path(from)
            .and_then(|from_abs| Ok((from_abs, self.os_path(to)?)));
        let barriers = Arc::clone(&self.barriers);
        Box::pin(async move {
            let (from_abs, to_abs) = ends?;
            spawn_blocking(move || {
                if !force && from_abs != to_abs {
                    rename_local_exclusive(&from_abs, &to_abs)
                        .map_err(|e| rename_volume_error(&e, &from_abs, &to_abs))?;
                } else {
                    for end in [&from_abs, &to_abs] {
                        refuse_acting_through(end).map_err(|e| VolumeError::from_io_at(&e, end))?;
                    }
                    std::fs::rename(&from_abs, &to_abs).map_err(|e| rename_volume_error(&e, &from_abs, &to_abs))?;
                }
                // A sync failure noted under the temp's name follows it, so
                // the flush names the file the user sees.
                barriers.note_renamed(&from_abs, &to_abs);
                Ok(())
            })
            .await
            .expect("spawn_blocking rename closure doesn't panic and the task is uncancelable")
        })
    }
}
