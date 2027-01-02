//! The symlink seam's bodies (`read_link_target`, `parent_for_dot_dot`, `create_symlink`), which the
//! trait methods in `local_posix.rs` delegate to.

use super::LocalPosixVolume;
use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::filesystem_kind::FilesystemKind;
use cmdr_fs::volume::RealPath;
use cmdr_fs::volume::VolumeError;
use cmdr_fs::volume::dot_dot::{LinkFuture, LinkReader, parent_across_links};
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::task::spawn_blocking;

impl LocalPosixVolume {
    pub(super) async fn read_link_target_impl(&self, path: &AppPath) -> Result<Option<PathBuf>, VolumeError> {
        read_link_at(self.os_path(path)?).await
    }

    /// `<path>/..` as the kernel reads it: the link target's parent when the last
    /// name is a symlink (`cmdr_fs::volume::dot_dot`). Reads links anywhere on this
    /// machine, since a target can leave the volume's root.
    pub(super) async fn parent_for_dot_dot_impl(&self, path: &AppPath) -> Result<AppPathBuf, VolumeError> {
        parent_across_links(&MachineLinks, path).await
    }

    /// `realpath(3)`, less the Data volume's own prefix: a link through
    /// `/System/Volumes/Data` names the same folder as one without it.
    pub(super) async fn resolved_path_impl(&self, path: &AppPath) -> RealPath {
        let Ok(native) = self.os_path(path) else {
            return RealPath::CantSay;
        };
        let real = spawn_blocking(move || cmdr_fs::disk::canonicalize(&native))
            .await
            .expect("spawn_blocking canonicalize closure doesn't panic and the task is uncancelable");
        RealPath::of_native(real, |real| app_path_at(&cmdr_fs::name_fold::without_data_volume(real)))
    }

    /// Whose File Provider folder `path` is in: a link may lead into one.
    pub(super) async fn sync_app_at_impl(&self, path: &AppPath) -> Option<String> {
        let native = self.os_path(path).ok()?;
        spawn_blocking(move || cmdr_fs::file_provider::sync_app_holding(&native))
            .await
            .expect("spawn_blocking sync app closure doesn't panic and the task is uncancelable")
    }

    /// `symlink(2)`: refuses an occupied name by itself, and stores the target
    /// as given. A filesystem with no links answers `ENOTSUP`, `EOPNOTSUPP`, `ENOSYS`, or
    /// (Linux's exFAT and FAT) `EPERM`, all of which mean "can't hold it"
    /// ([`refused_by_a_fat_driver`]). The first two are one number on Linux and two on
    /// macOS, so this compares values: a `matches!` pattern naming both doesn't compile on
    /// Linux.
    ///
    /// A target no link here holds is `NotSupported` too, a skip and not the end of a copy:
    /// an empty one, one with a NUL, and one longer than this disk stores (macOS and XFS stop
    /// at 1,024 bytes, Linux at 4,095), which `ENAMETOOLONG` says of the link's own path as well.
    pub(super) async fn create_symlink_impl(&self, path: &AppPath, target: &Path) -> Result<(), VolumeError> {
        let abs_path = self.os_path(path)?;
        let target = target.to_path_buf();
        let bytes = target.as_os_str().as_bytes();
        if bytes.is_empty() || bytes.contains(&0) {
            return Err(VolumeError::NotSupported);
        }
        let barriers = Arc::clone(&self.barriers);
        spawn_blocking(move || match std::os::unix::fs::symlink(&target, &abs_path) {
            Ok(()) => {
                // It has no bytes to sync, but the next flush answers for its entry too.
                if let Some(parent) = abs_path.parent() {
                    barriers.owe_dir(parent);
                }
                Ok(())
            }
            Err(e) if e.raw_os_error() == Some(libc::ENAMETOOLONG) && !too_long_itself(&abs_path) => {
                Err(VolumeError::NotSupported)
            }
            Err(e)
                if [libc::ENOTSUP, libc::EOPNOTSUPP, libc::ENOSYS]
                    .map(Some)
                    .contains(&e.raw_os_error())
                    || refused_by_a_fat_driver(&e, &abs_path) =>
            {
                Err(VolumeError::NotSupported)
            }
            Err(e) => Err(VolumeError::from_io_at(&e, &abs_path)),
        })
        .await
        .expect("spawn_blocking symlink closure doesn't panic and the task is uncancelable")
    }
}

/// Whether `refusal`, met making a link at `link`, is Linux's FAT or exFAT driver saying it
/// has none. Both answer `EPERM`, and so does an immutable folder on any filesystem, so the
/// mount says which one it was (#1843). macOS's drivers make links on both, so an `EPERM` there
/// is always the folder's.
pub fn refused_by_a_fat_driver(refusal: &std::io::Error, link: &Path) -> bool {
    if !cfg!(target_os = "linux") || refusal.raw_os_error() != Some(libc::EPERM) {
        return false;
    }
    // The mount table is matched by the path's text, so a link on the way is resolved first.
    link.parent()
        .and_then(|folder| std::fs::canonicalize(folder).ok())
        .is_some_and(|folder| {
            matches!(
                crate::filesystem_kind::detect_filesystem_for_path(&folder).kind,
                FilesystemKind::Fat32 | FilesystemKind::ExFat
            )
        })
}

/// Whether `path` is what's too long, whatever a link there would hold.
fn too_long_itself(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_err_and(|e| e.raw_os_error() == Some(libc::ENAMETOOLONG))
}

/// `readlink(2)` at `native`, off the async thread: `Ok(None)` for anything but a link.
async fn read_link_at(native: PathBuf) -> Result<Option<PathBuf>, VolumeError> {
    spawn_blocking(move || match std::fs::read_link(&native) {
        Ok(target) => Ok(Some(target)),
        // `EINVAL` is `readlink`'s own "that's no link".
        Err(e) if e.raw_os_error() == Some(libc::EINVAL) => Ok(None),
        Err(e) => Err(VolumeError::from_io_at(&e, &native)),
    })
    .await
    .expect("spawn_blocking read_link closure doesn't panic and the task is uncancelable")
}

/// The app path of what a link names, `None` where it has none.
fn app_path_at(native: &Path) -> Option<AppPathBuf> {
    AppPathBuf::from_native(native).ok()
}

/// The links of this machine's one tree, for a `..`: `readlink(2)` on any local path.
struct MachineLinks;

impl LinkReader for MachineLinks {
    fn read_link<'a>(&'a self, path: &'a AppPath) -> LinkFuture<'a> {
        Box::pin(async move {
            // A path no local call can spell (a scheme path, an MTP pick) holds no local link.
            let Ok(native) = path.to_native() else {
                return Ok(None);
            };
            read_link_at(native).await
        })
    }

    fn absolute_target(&self, target: &[u8]) -> Option<AppPathBuf> {
        use std::os::unix::ffi::OsStrExt;
        app_path_at(Path::new(std::ffi::OsStr::from_bytes(target)))
    }
}
