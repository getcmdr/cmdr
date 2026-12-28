//! The per-OS bodies of the metadata classes: what each OS reads and writes for the mode, the
//! xattrs, the ACL, the user flags, the dates, and the removal blockers. The ORDER the classes
//! go on in, and what each outcome means, stay in the class modules above (`staged.rs`,
//! `mod.rs`'s `apply_landed`, `blockers.rs`); everything here answers one class on one item.
//!
//! Each OS answers every class itself (`windows.rs` included): a build fails here at a class an
//! arm doesn't answer, rather than inheriting another OS's.

use std::ffi::OsStr;
use std::ffi::OsString;
use std::fs::{File, Metadata};
use std::path::Path;
use std::time::SystemTime;

use super::items::{StagedItem, StagedTimes, Xattr};
use super::{ClassOutcome, MetadataCaps, ParentOpening, RemovalLock, Unblock, UserFlags};

#[cfg(unix)]
mod unix;

#[cfg(any(target_os = "linux", target_family = "wasm"))]
mod std_dates;

#[cfg(any(target_os = "linux", target_os = "windows", target_family = "wasm"))]
mod no_bulk_acls;

#[cfg(any(target_os = "linux", target_family = "wasm"))]
mod no_forks;

#[cfg(target_family = "wasm")]
mod no_xattr_reads;

#[cfg(target_os = "windows")]
mod windows_xattrs;

// Compiled into every OS's test run, so the attribute arithmetic is pinned everywhere.
#[cfg(any(target_os = "windows", test))]
mod windows_attributes;

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "windows", path = "windows.rs")]
#[cfg_attr(target_family = "wasm", path = "wasm.rs")]
mod imp;

const _: fn(&Metadata) -> Option<u32> = mode_of;
const _: fn(&Path, u32) -> ClassOutcome = write_mode_at;
const _: fn(StagedItem<'_>, u32) -> ClassOutcome = write_mode_staged;
const _: fn() -> u32 = probe_umask;
const _: fn(&OsString) -> bool = carries_xattr;
const _: fn(&File) -> Vec<Xattr> = local_xattrs;
const _: fn(&File) -> Vec<Xattr> = local_xattr_names;
const _: fn(&File) -> std::io::Result<Vec<OsString>> = list_xattrs;
const _: fn(&Path) -> std::io::Result<Vec<OsString>> = list_xattrs_at;
const _: fn(&Path, &OsStr) -> std::io::Result<Option<Vec<u8>>> = read_xattr_at;
const _: fn(&File, &OsStr) -> std::io::Result<Option<Vec<u8>>> = read_xattr;
const _: fn(&Path, &OsStr, &[u8]) -> std::io::Result<()> = set_xattr_at;
const _: fn(&Path, &OsStr) -> std::io::Result<()> = remove_xattr_at;
const _: fn(&Path) -> std::io::Result<File> = open_for_fork;
const _: fn(&File) -> std::io::Result<u64> = measure_fork;
const _: fn(&File, &mut [u8], usize) -> std::io::Result<usize> = read_fork_at;
const _: fn(&File) -> (Vec<Xattr>, Option<u64>) = local_xattrs_leaving_large_fork;
const _: fn(&File, u64, StagedItem<'_>) -> ClassOutcome = stream_fork;
const _: fn(&Path) -> Vec<Xattr> = xattrs_at;
const _: fn(StagedItem<'_>, &[Xattr]) -> ClassOutcome = write_xattrs;
const _: fn(&Path) -> Option<Acl> = read_acl;
const _: fn(&Path, &Acl) -> ClassOutcome = write_acl;
const _: fn(&Metadata) -> UserFlags = flags_of;
const _: fn(&Path, UserFlags) -> ClassOutcome = add_flags;
const _: fn(&Path) -> Unblock = clear_blockers;
const _: fn(&Path) -> RemovalLock = removal_lock;
const _: fn(&Path, &Metadata) -> RemovalLock = removal_lock_of;
const _: fn(&Path, &Metadata, bool) -> RemovalLock = removal_lock_given_acl;
/// Each entry's name, and whether it wears an ACL (`folder_acls`).
type AclsByName = std::collections::HashMap<OsString, bool>;
const _: fn(&Path, usize, &dyn Fn() -> bool) -> Option<AclsByName> = folder_acls;
const _: fn(&Path) -> ParentOpening = open_parent_folder;
const _: bool = CREATED_SETTABLE;
const _: MetadataCaps = LOCAL_DISK_CAPS;
const _: fn(StagedItem<'_>, Option<SystemTime>, StagedTimes) -> std::io::Result<()> = set_dates;
const _: fn(&std::io::Error) -> bool = is_unsupported;
#[cfg(cmdr_host)]
const _: fn(&Path) -> std::io::Result<super::AttributeState> = read_attributes;
#[cfg(cmdr_host)]
const _: fn(&Path, &super::AttributeState) -> Result<super::AttributeState, super::AttributeWriteError> =
    write_attributes;

/// An ACL as the helper carries it: opaque entries, read and written whole.
pub use imp::Acl;

/// Whether this OS lets a copy set a birth date.
pub(super) use imp::CREATED_SETTABLE;
/// What local disk keeps of a copy routed through the volume engine, and what its streams
/// report off the open's `stat` and fd (`cmdr-local`'s `LocalPosixVolume::METADATA_CAPS` is
/// this). Every user flag
/// waits for the landing (`staged_flags` is empty): the copy puts them on once the file has
/// its final name, since Locked refuses the rename and the set goes on as one.
pub use imp::LOCAL_DISK_CAPS;
/// Adds `flags` to what `path` already wears.
pub(super) use imp::add_flags;
/// Whether a copy carries the xattr `name` (macOS: everything but provenance; Linux: only
/// `user.*`; Windows: what a stream holds, `../stream_names.rs`).
pub(super) use imp::carries_xattr;
/// Clears `path`'s own rename and unlink blockers (`blockers.rs`).
pub(super) use imp::clear_blockers;
/// The user flags a stat shows.
pub(super) use imp::flags_of;
/// Which entries of a folder wear an ACL, in one pass (macOS); `None` elsewhere.
pub(super) use imp::folder_acls;
/// The names of the xattrs a copy carries, refusals told apart from "none": what comparing two
/// files' metadata reads, where a copy's readers above answer an empty list for both.
pub(super) use imp::list_xattrs;
/// [`list_xattrs`] of the item at `path` itself, never following a link.
pub(super) use imp::list_xattrs_at;
/// The names of those xattrs, each with an empty value.
pub(super) use imp::local_xattr_names;
/// The xattrs worth carrying off the open `file`. A file with none costs one `flistxattr`.
pub(super) use imp::local_xattrs;
/// [`local_xattrs`], except a resource fork past
/// [`FORK_STREAM_THRESHOLD`](super::FORK_STREAM_THRESHOLD), whose length answers in its place
/// (macOS and Windows; never one elsewhere). Only a file with a fork pays the call measuring it.
pub(super) use imp::local_xattrs_leaving_large_fork;
/// The length of a resource fork [`list_xattrs`] named.
pub(super) use imp::measure_fork;
/// A local item's permission bits (`0o7777`), off the stat the caller holds.
pub(super) use imp::mode_of;
/// The item at `path`, for its resource fork's length and slices.
pub(super) use imp::open_for_fork;
/// Opens the folder holding `child` for one removal (`blockers.rs`).
pub(super) use imp::open_parent_folder;
/// The process umask, probed once (a throwaway `0777` folder).
pub(super) use imp::probe_umask;
/// The source's ACL, without following a link; `None` when it has none worth carrying.
pub(super) use imp::read_acl;
/// Up to a buffer's worth of that fork from a position, `0` past its end.
pub(super) use imp::read_fork_at;
/// One xattr [`list_xattrs`] named, whole; `None` when it went meanwhile. ❌ Never the resource
/// fork, which comes in slices ([`read_fork_at`]).
pub(super) use imp::read_xattr;
/// [`read_xattr`] of the item at `path` itself, never following a link.
pub(super) use imp::read_xattr_at;
/// Whether `path` itself wears a removal lock (`blockers.rs`).
pub(super) use imp::removal_lock;
/// [`removal_lock_of`] for an item a [`folder_acls`] read covered.
pub(super) use imp::removal_lock_given_acl;
pub(super) use imp::removal_lock_of;
/// Takes one xattr off the item at `path` itself, never following a link. One that isn't there is
/// done already.
pub(super) use imp::remove_xattr_at;
/// Birth, mtime, and atime in one call.
pub(super) use imp::set_dates;
/// Puts one xattr on the item at `path` itself, never following a link, and never making an item.
pub(super) use imp::set_xattr_at;
/// A resource fork of `len` bytes from the open source onto the staged item, chunk by chunk:
/// one xattr, `Refused` if any chunk was (macOS and Windows; `NotApplicable` elsewhere, where no fork is
/// ever left at a source).
pub(super) use imp::stream_fork;
/// The ACL onto the landed item.
pub(super) use imp::write_acl;
/// `chmod` by path. Only ever a folder, which isn't a link, so following one can't reach
/// anywhere else.
pub(super) use imp::write_mode_at;
/// The mode on a staged item (through its fd where it has one); a link takes none.
pub(super) use imp::write_mode_staged;
/// Each carried xattr onto the staged item, one class: `Refused` if any one was.
pub(super) use imp::write_xattrs;
/// The xattrs a copy carries off the item at `path` itself, never following a link.
pub(super) use imp::xattrs_at;

/// "Change attributes" on the host: what `path` itself wears (an `lstat`; a link answers as
/// the link). The browser build has no host, so no arm.
#[cfg(cmdr_host)]
pub(super) use imp::read_attributes;
/// "Change attributes" on the host: lands a target's classes this OS writes on `path`,
/// through `local_attributes.rs`'s guards and `attribute_steps.rs`'s order.
#[cfg(cmdr_host)]
pub(super) use imp::write_attributes;

/// Whether an OS error says the disk can't hold the class at all.
pub(super) use imp::is_unsupported;

/// macOS: the most of a fork one streamed chunk held, for the cells that bound it.
#[cfg(all(test, target_os = "macos"))]
pub(super) use imp::largest_fork_chunk_on_this_thread;

/// macOS: a removal lock's verdict from a raw flags word, for the cells that pin it.
#[cfg(all(test, target_os = "macos"))]
pub(super) use imp::lock_of;

/// What a failed class write means: `Unsupported`, or this OS's own "can't hold this"
/// (the arm's `is_unsupported`), is a destination that can't hold the class at all, a
/// different answer from refusing a value.
pub(super) fn refusal(e: &std::io::Error) -> ClassOutcome {
    if is_unsupported(e) || e.kind() == std::io::ErrorKind::Unsupported {
        ClassOutcome::NotApplicable
    } else {
        ClassOutcome::Refused
    }
}
