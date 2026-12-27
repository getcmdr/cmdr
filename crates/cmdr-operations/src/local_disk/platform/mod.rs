//! The local-disk questions whose answer differs per OS, one arm per OS plus the
//! browser build's (`docs/guides/platform-seams.md`).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use cmdr_fs::volume::Volume;
use cmdr_fs::volume::host::VolumeHost;

/// What the OS said when asked whether this process may write a path
/// ([`write_probe`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WriteProbe {
    /// This process may write there.
    Allowed,
    /// Refused, with the OS's code (`EACCES` when a POSIX OS gave none; a Win32
    /// code on Windows).
    Refused(i32),
    /// The path holds an interior NUL, so the OS can't be handed it.
    Unrepresentable,
    /// The OS couldn't say (the browser build has no disk; on Windows, another
    /// program holds the item without sharing writes, or an open and the folder's
    /// permissions disagree), so the write itself decides. Every caller reads it as a
    /// pre-flight that passed, which is safe because a pre-flight only words a refusal
    /// early.
    #[cfg_attr(unix, expect(dead_code, reason = "`access(W_OK)` always answers on macOS and Linux"))]
    Unknown,
}

/// What the OS said when asked whether this process may remove an item ([`removal_probe`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RemovalProbe {
    /// It may.
    #[cfg_attr(
        all(target_os = "linux", not(test)),
        expect(dead_code, reason = "Linux has no such question")
    )]
    Allowed,
    /// Refused, with the errno the removal itself would answer (`EACCES`, `EPERM`, `EROFS`).
    #[cfg_attr(
        all(any(target_os = "linux", target_os = "windows", target_family = "wasm"), not(test)),
        expect(dead_code, reason = "only macOS answers it")
    )]
    Refused(i32),
    /// This OS has no such question; whether the item's folder takes writes decides ([`write_probe`]).
    #[cfg_attr(
        all(any(target_os = "macos", target_os = "windows", target_family = "wasm"), not(test)),
        expect(dead_code, reason = "Linux goes by the folder")
    )]
    AsItsFolder,
}

/// Why [`copy_link`] didn't carry a link: reading the source, or making the copy. They name
/// different paths and classify differently (a refused make can mean the destination holds
/// no links), so they never fold into one `io::Error`.
#[derive(Debug)]
#[cfg_attr(
    target_os = "macos",
    expect(dead_code, reason = "macOS copies a link through `macos_copy::copy_symlink`")
)]
pub(crate) enum LinkCopyFailure {
    /// The source link couldn't be read.
    Read(std::io::Error),
    /// The link couldn't be made at the destination; the OS's code is kept for
    /// `error_classification::classify_link_creation_error`.
    Make(std::io::Error),
}

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "windows", path = "windows.rs")]
#[cfg_attr(target_family = "wasm", path = "wasm.rs")]
mod imp;
#[cfg(unix)]
mod unix;

const _: fn(&std::fs::Permissions) -> u32 = mode_of;
const _: fn(&std::fs::Metadata) -> Option<(i64, i64)> = change_time;
const _: fn(&Path, u32) -> std::io::Result<()> = set_mode;
const _: fn(&Path, u32) -> std::io::Result<()> = create_dir_with_mode;
const _: fn(&mut std::fs::OpenOptions, u32) -> &mut std::fs::OpenOptions = with_mode;
const _: fn(&Path, &Path) -> Result<(), LinkCopyFailure> = copy_link;
const _: fn(&std::io::Error) -> bool = link_needs_privilege;
const _: fn(&Path) -> std::io::Result<()> = remove_leaf;
const _: fn(&Path) -> WriteProbe = write_probe;
const _: fn(&Path) -> Option<bool> = is_ours;
const _: fn(&Path) -> RemovalProbe = removal_probe;
const _: fn(&Path) -> Option<u64> = free_bytes;
const _: fn(&Path) -> Option<u64> = important_free_bytes;
const _: fn(&Path) -> bool = is_locked_item;
const _: fn(&Path) -> bool = has_owner_lock;
const _: fn(&Path) -> bool = locked_against_removal;
const _: bool = ASKS_ABOUT_LOCKS;
const _: bool = ASKS_BEFORE_REMOVING;
const _: bool = NTFS_KEEPS_NODE_IDENTITY;
const _: bool = NTFS_KEEPS_NAMES_WIN32_REWRITES;
const _: fn(&str, PathBuf, VolumeHost) -> Arc<dyn Volume> = folder_volume;

/// Whether [`locked_against_removal`] can ever answer `true` here, so a caller off the
/// worker thread (the volume delete) skips the per-file hop where it never would.
pub(crate) use imp::ASKS_ABOUT_LOCKS;
/// Whether a delete can be told ahead what it couldn't remove: by [`removal_probe`], or by the write
/// access of the folder an item is in.
pub(crate) use imp::ASKS_BEFORE_REMOVING;
/// Whether a transfer holds a destination folder it's about to make to the name rules
/// (`refused_destination.rs`): where a driver can land it under another name with no error.
pub(crate) use imp::HOLDS_NEW_FOLDERS_TO_THE_NAME_RULES;
/// Whether an NTFS disk here takes a name Win32 rewrites (a trailing period or space, a device
/// name) and keeps it as it is, so a local copy lands one unasked (`name_rules.rs`).
pub(crate) use imp::NTFS_KEEPS_NAMES_WIN32_REWRITES;
/// Whether an NTFS disk keeps a node's id and birth time for good here, as this OS's own
/// driver does (`super::keeps_node_identity`).
pub(crate) use imp::NTFS_KEEPS_NODE_IDENTITY;
/// The inode change time (`st_ctime`, seconds and nanoseconds) of a file with ONE link, which
/// every write moves and no program can set back. `None` for a hard-linked file, whose other
/// links' coming and going moves it too, and off POSIX.
pub(crate) use imp::change_time;
/// Copies the link at `source` to the free name `link`, never following it: `read_link` plus
/// `symlink(2)` on POSIX; on Windows a junction stays a junction and a symlink keeps its file
/// or folder kind (`cmdr_local::LocalLink`, #1376). macOS's copy carries a link through
/// `transfer::macos_copy::copy_symlink` instead, which also carries its metadata.
pub(crate) use imp::copy_link;
/// `mkdir(dir, mode)`; off POSIX the mode is dropped.
pub(crate) use imp::create_dir_with_mode;
/// A volume over the local folder `root`, for a working copy or a spool.
pub(crate) use imp::folder_volume;
/// The destination's physically free bytes for this user, the instant figure.
pub(crate) use imp::free_bytes;
/// Whether `path` itself wears a lock the person can take off without administrator rights: Finder's
/// Locked, Windows' read-only file. ❌ Not one only the system or an administrator clears.
pub(crate) use imp::has_owner_lock;
/// Free bytes counting what the OS frees on demand (macOS's purgeable space): the
/// slow, honest figure, asked only when [`free_bytes`] falls short. `None` where
/// there's no such figure.
pub(crate) use imp::important_free_bytes;
/// Whether `path` itself carries a lock flag: a fact about the item, never a guess
/// from a path or a message.
pub(crate) use imp::is_locked_item;
/// Whether this process's account owns `path` (a link itself), where that decides who may change it;
/// `None` where it doesn't, or nothing could be read.
pub(crate) use imp::is_ours;
/// Whether a refused link creation means this process lacks the right to make links, which
/// the person can grant (Windows' Developer Mode), rather than a destination that holds no
/// links. Always `false` off Windows.
pub(crate) use imp::link_needs_privilege;
/// Whether a refused link creation is Linux's FAT or exFAT driver, whose `EPERM` a locked
/// folder answers too: the mount under the link tells them apart. Always `false` off Linux.
pub(crate) use imp::link_refused_by_a_fat_driver;
/// Whether `path` wears a lock the OS would otherwise walk past, so a permanent delete
/// or an Overwrite refuses it up front as `FileLocked` (the Locked advice): Windows'
/// read-only attribute on a FILE, which `std::fs::remove_file` deletes through and a
/// rename carries aside. `false` on macOS and Linux, whose locks the OS refuses itself
/// (their refusal keeps its own wording). One `lstat`, asked per file, Windows only.
pub(crate) use imp::locked_against_removal;
/// The permission bits of `permissions` (`st_mode`); off POSIX, `0o444` or `0o644`
/// by the read-only flag.
pub(crate) use imp::mode_of;
/// Whether the OS would let this process remove the item at `path` (a link itself), asked without
/// removing anything. "Not empty" is no refusal. Blocking.
pub(crate) use imp::removal_probe;
/// Removes a leaf a local delete walk found, itself: a file, or a link never followed. A
/// folder link goes as the link, its target's contents kept (`cmdr_local::remove_leaf`).
pub(crate) use imp::remove_leaf;
/// `chmod(path, mode)`.
pub(crate) use imp::set_mode;
/// `options` opening a new file with `mode`; off POSIX the mode is dropped.
pub(crate) use imp::with_mode;
/// Whether this process may write `path`, asked of the OS. ❗ A syscall: on a hung
/// network mount it blocks like any.
pub(crate) use imp::write_probe;

#[cfg(target_os = "macos")]
pub(crate) use imp::{BsdFlags, bsd_flags, folder_removal_probe, read_xattr};
