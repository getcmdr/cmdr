//! Windows: `FlushFileBuffers` flushes the drive's cache itself (`one_sync.rs`).

pub(crate) use super::one_sync::{
    NEEDS_DEVICE_BARRIER, defers_data_sync, device_barrier, sync_dir_to_drive, sync_file_data, sync_to_drive,
    sync_volume,
};

/// A write open: `FlushFileBuffers` refuses a handle without write access (verified on Windows 10
/// 22H2, `cargo test -p cmdr-fs` on the builder, 2026-11-18: `Access is denied`). A file wearing
/// the read-only attribute refuses this open too, so no staged file keeps it: `CopyFileExW`
/// carries it onto the temp and the copy arm clears it there, and Locked goes on after the landing
/// (`cmdr-operations`' `transfer/windows_copy.rs`).
pub(crate) fn open_to_sync(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    crate::disk::open_with(std::fs::File::options().write(true), path)
}

/// A folder opens only with backup semantics (a plain open answers `Access is denied`), and
/// `FlushFileBuffers` wants write access on it as on a file. Backup semantics bypass the access
/// check only for a process that ENABLED `SeBackupPrivilege`, which Cmdr never does.
pub(crate) fn open_dir_to_sync(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS;

    let mut options = std::fs::File::options();
    options.write(true).custom_flags(FILE_FLAG_BACKUP_SEMANTICS);
    crate::disk::open_with(&options, path)
}
