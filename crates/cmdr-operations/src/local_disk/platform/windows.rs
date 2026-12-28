//! Windows: NTFS has no POSIX mode, so setting one refuses as unsupported. A copied
//! link, the write probe, space, and the folder volume are real, through `cmdr-local`'s
//! Windows arms.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::Volume;
use cmdr_fs::volume::host::VolumeHost;

use super::super::WriteProbe;
use super::LinkCopyFailure;

/// The local engines make a folder under exactly the name they're given (`cmdr_fs::disk`), and NTFS
/// keeps it. What a FAT stick's own driver makes of `dir.` here is unmeasured.
pub(crate) const HOLDS_NEW_FOLDERS_TO_THE_NAME_RULES: bool = false;

/// The read-only attribute is the only mode-like fact a Windows file carries.
pub(crate) fn mode_of(permissions: &std::fs::Permissions) -> u32 {
    if permissions.readonly() { 0o444 } else { 0o644 }
}

/// `std` reads no change time here.
pub(crate) fn change_time(_metadata: &std::fs::Metadata) -> Option<(i64, i64)> {
    None
}

/// A POSIX mode has no Windows meaning (a folder's read-only attribute is
/// Explorer's customization marker, not a write lock), so this refuses.
pub(crate) fn set_mode(_path: &Path, _mode: u32) -> std::io::Result<()> {
    Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
}

pub(crate) fn create_dir_with_mode(dir: &Path, _mode: u32) -> std::io::Result<()> {
    cmdr_fs::disk::create_dir(dir)
}

pub(crate) fn with_mode(options: &mut std::fs::OpenOptions, _mode: u32) -> &mut std::fs::OpenOptions {
    options
}

/// The link at `source` made again at `link` as the same kind of link
/// (`cmdr_local::LocalLink`): a junction as a junction, a symlink as a file or folder
/// symlink by its own kind, never by what its target is now. A symlink needs Developer
/// Mode or an elevated Cmdr; without either the make refuses with
/// `ERROR_PRIVILEGE_NOT_HELD` ([`link_needs_privilege`]).
pub(crate) fn copy_link(source: &Path, link: &Path) -> Result<(), LinkCopyFailure> {
    let carried = cmdr_local::LocalLink::read(source).map_err(LinkCopyFailure::Read)?;
    carried.make_at(link).map_err(LinkCopyFailure::Make)?;
    carry_link_streams(source, link);
    Ok(())
}

/// What the link itself holds beside where it leads, as a Mac's copy keeps a link's own attributes:
/// ❌ never its target's. Best effort, like every class of metadata: the link is the copy.
fn carry_link_streams(source: &Path, link: &Path) {
    use cmdr_fs::metadata::{CarriedMetadata, StagedItem, StagedTimes, apply_staged};
    let own = cmdr_fs::disk::symlink_metadata(source).map(|meta| CarriedMetadata {
        created: None,
        ..CarriedMetadata::of_local_link(source, &meta)
    });
    let others = cmdr_fs::extra_streams::carry_other_streams_at(source, link);
    let kept = own.is_ok_and(|own| {
        own.xattrs.is_empty() || !apply_staged(StagedItem::Link(link), &own, StagedTimes::default()).any_refused()
    });
    if !(others && kept) {
        log::warn!(target: "transfer", "the copied link {} landed without all of its own attributes", LogPrivate::path(link));
    }
}

/// `ERROR_PRIVILEGE_NOT_HELD`: no Developer Mode and no elevated token. A junction never
/// needs it; a symlink does.
pub(crate) fn link_needs_privilege(e: &std::io::Error) -> bool {
    use windows_sys::Win32::Foundation::ERROR_PRIVILEGE_NOT_HELD;
    e.raw_os_error() == i32::try_from(ERROR_PRIVILEGE_NOT_HELD).ok()
}

/// Windows' FAT and exFAT answer with a code that says so (`ErrorKind::Unsupported`).
pub(crate) fn link_refused_by_a_fat_driver(_e: &std::io::Error, _link: &Path) -> bool {
    false
}

/// A folder link (a junction, a folder symlink) goes through `RemoveDirectoryW`, as the link
/// (`cmdr_local::remove_leaf`, #1386).
pub(crate) fn remove_leaf(path: &Path) -> std::io::Result<()> {
    cmdr_local::remove_leaf(path)
}

/// Not asked: an item goes by its own permissions here as well as its folder's, so a folder's owner and
/// write access don't say whether a delete in it works.
pub(crate) fn is_ours(_path: &Path) -> Option<bool> {
    None
}

/// Not asked, so never refused up front: an item goes by its own permissions here ([`is_ours`]), and
/// the delete itself answers.
pub(crate) fn removal_probe(_path: &Path) -> super::RemovalProbe {
    super::RemovalProbe::Allowed
}

/// `access(W_OK)`'s Windows twin: may this process write into the folder (or the file)
/// at `path`? It asks twice, writes nothing, and answers yes or no only where the two
/// can't be wrong; anything else is `Unknown`, and the write itself decides:
///
/// 1. An open asking for `FILE_WRITE_DATA` (on a folder the same bit is `FILE_ADD_FILE`,
///    the right to create an entry in it). It sees what the DACL alone doesn't: a file's
///    read-only attribute, an integrity level, a share's own rules.
/// 2. The DACL, by `AccessCheck` ([`cmdr_local::write_access_of`], the volume's own
///    probe). ❗ A granted open isn't enough: a folder opens only with backup semantics,
///    and a token with its backup and restore privileges ENABLED (a service, an elevated
///    CI runner) gets past any DACL that way, while the copy's own creates don't (#1377).
///    On a share a DACL refusal reads as `Unknown` there, since it names the server's
///    accounts.
///
/// An open refused over something other than the write ([`says_nothing`]) is `Unknown` too.
pub(crate) fn write_probe(path: &Path) -> WriteProbe {
    use cmdr_fs::volume::{UnwritableReason, WriteAccess};
    use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_WRITE_PROTECT};
    use windows_sys::Win32::Storage::FileSystem::FILE_WRITE_DATA;

    let path = &*verbatim(path);
    let refused = |code: u32| WriteProbe::Refused(code.cast_signed());
    match open_asking_for(path, FILE_WRITE_DATA) {
        Ok(_handle) => match cmdr_local::write_access_of(path) {
            WriteAccess::Writable => WriteProbe::Allowed,
            WriteAccess::Unwritable {
                reason: UnwritableReason::ReadOnlyFilesystem,
            } => refused(ERROR_WRITE_PROTECT),
            WriteAccess::Unwritable { .. } => refused(ERROR_ACCESS_DENIED),
            WriteAccess::Unknown => WriteProbe::Unknown,
        },
        Err(e) => match e.raw_os_error().map(i32::cast_unsigned) {
            Some(code) if says_nothing(code) => WriteProbe::Unknown,
            Some(ERROR_ACCESS_DENIED) if !refuses_the_write(path) => WriteProbe::Unknown,
            Some(code) => refused(code),
            // std refuses a path it can't hand to Win32 (an interior NUL) before any call.
            None => WriteProbe::Unrepresentable,
        },
    }
}

/// Whether an open refused with `code` says nothing about whether a write is taken: another
/// program holds the item without sharing writes, or a filesystem or redirector doesn't do
/// this kind of open at all, while a create there can still work.
fn says_nothing(code: u32) -> bool {
    use windows_sys::Win32::Foundation::{
        ERROR_CALL_NOT_IMPLEMENTED, ERROR_INVALID_FUNCTION, ERROR_INVALID_PARAMETER, ERROR_NOT_SUPPORTED,
        ERROR_SHARING_VIOLATION,
    };
    matches!(
        code,
        ERROR_SHARING_VIOLATION
            | ERROR_NOT_SUPPORTED
            | ERROR_INVALID_FUNCTION
            | ERROR_INVALID_PARAMETER
            | ERROR_CALL_NOT_IMPLEMENTED
    )
}

/// Whether a refused open of `path` was about the write. `CreateFileW` adds `SYNCHRONIZE`
/// and `FILE_READ_ATTRIBUTES` to every open, which a create inside the folder never
/// needs, so a drop box (new files, nothing else) refuses the open and takes the write.
/// Proof is the same open succeeding without the write right, or the DACL refusing it.
fn refuses_the_write(path: &Path) -> bool {
    open_asking_for(path, 0).is_ok()
        || matches!(
            cmdr_local::write_access_of(path),
            cmdr_fs::volume::WriteAccess::Unwritable { .. }
        )
}

/// Opens `path`, a file or a folder, for `access` alone, sharing everything, so it never
/// gets in another program's way.
fn open_asking_for(path: &Path, access: u32) -> std::io::Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };

    let mut options = std::fs::OpenOptions::new();
    options
        .access_mode(access)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS);
    cmdr_fs::disk::open_with(&options, path)
}

/// `path` in the `\\?\` spelling, so one past `MAX_PATH` or in the app spelling (`D:/x`, what
/// a volume walk carries) reaches the item itself; `path` as it is when it has none.
fn verbatim(path: &Path) -> std::borrow::Cow<'_, Path> {
    cmdr_fs::app_path::AppPathBuf::from_native(path)
        .ok()
        .and_then(|app| app.to_native().ok())
        .map_or(std::borrow::Cow::Borrowed(path), std::borrow::Cow::Owned)
}

/// `GetDiskFreeSpaceExW`'s figure for this user (quotas included), which is cheap.
pub(crate) fn free_bytes(path: &Path) -> Option<u64> {
    cmdr_local::space::get_space_info_for_path(path).ok()?.available_bytes()
}

/// No purgeable-space figure; `free_bytes` is the whole answer.
pub(crate) fn important_free_bytes(_path: &Path) -> Option<u64> {
    None
}

/// The read-only attribute on a FILE is Windows' Locked: Explorer's "Read-only" box,
/// which the delete and Overwrite paths refuse as `FileLocked` ([`locked_against_removal`]).
/// ❗ A folder's read-only bit isn't a lock: Explorer sets it to mark a customized
/// folder (`desktop.ini`), and nothing honors it as one. Never follows a link.
pub(crate) fn is_locked_item(path: &Path) -> bool {
    cmdr_fs::disk::symlink_metadata(verbatim(path)).is_ok_and(|meta| meta.is_file() && meta.permissions().readonly())
}

/// The read-only attribute, which anyone who may delete the file can clear.
pub(crate) fn has_owner_lock(path: &Path) -> bool {
    is_locked_item(path)
}

/// A read-only file: `std::fs::remove_file` deletes it anyway (it clears the
/// attribute on the way, verified on Windows 10 22H2 with Rust 1.100, a permanent
/// delete in the running app, 2026-11-21), and an Overwrite's rename carries it
/// aside, so only an up-front ask keeps the lock.
pub(crate) fn locked_against_removal(path: &Path) -> bool {
    is_locked_item(path)
}

pub(crate) const ASKS_ABOUT_LOCKS: bool = true;

pub(crate) const ASKS_BEFORE_REMOVING: bool = false;

/// Windows' own NTFS driver keeps the file reference and the creation time for as long as
/// the file lives.
pub(crate) const NTFS_KEEPS_NODE_IDENTITY: bool = true;

/// `cmdr_fs::disk` writes `notes.` and `aux.txt` to NTFS verbatim, and NTFS holds them.
pub(crate) const NTFS_KEEPS_NAMES_WIN32_REWRITES: bool = true;

pub(crate) fn folder_volume(name: &str, root: PathBuf, host: VolumeHost) -> Arc<dyn Volume> {
    Arc::new(cmdr_local::LocalVolume::local_folder(name, root, host))
}

#[cfg(test)]
#[path = "windows_tests.rs"]
mod tests;
