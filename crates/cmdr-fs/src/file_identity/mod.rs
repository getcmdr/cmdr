//! Which node an item is, which device it's on, and how many names it has: the one
//! vocabulary every local identity question asks in, so no caller reads `st_dev` /
//! `st_ino` / `st_nlink` itself and no OS answers "don't know" as "no".
//!
//! ❗ [`Sameness::Unknown`] is not [`Sameness::Different`]. A caller guarding data (a copy
//! onto itself, a move that deletes its source) asks [`Sameness::may_be_same`] and takes
//! the cautious branch when the OS can't tell. `DETAILS.md` § "File identity".
//!
//! **The rule a transfer follows**, per destination name that's already taken:
//! - `Same` (the source itself, under another spelling): today's in-place handling, a copy
//!   duplicating to a ` (N)` name and a move doing nothing.
//! - `Different`: the ordinary conflict flow.
//! - `Unknown`: the ordinary conflict flow too, asking like any name clash, ❌ never "already
//!   in place" and never a silent skip; and an overwrite the person then picks must itself
//!   refuse on `Unknown`, since the two might be one file and the overwrite would destroy it.
//!
//! The transfers follow it (`cmdr-operations`' `validation::lands_on_itself` and
//! `file_sameness`, pinned by `transfer/unknown_identity_tests.rs`): a copy or move asks,
//! and its Overwrite refuses with `CantTellIfSameFile`; a move of a folder onto a folder
//! refuses up front, since folders merge without a question; a compress onto an existing
//! archive (already confirmed in the dialog) refuses when a source FILE might be it. A
//! folder and a file are never one node, so that pair is `Different` with no ids at all.
//! `Unknown` never arises on macOS or Linux, nor on a Windows local disk (NTFS, ReFS); it's a
//! filesystem whose ids read as zero (some SMB servers).
//!
//! **Two ways to read an id.** [`FileId::of`] reads the `Metadata` a caller already holds,
//! which is free on Unix and always `None` on Windows: Windows keeps the id (volume serial
//! plus file id) behind an open handle, never in `Metadata`. [`FileId::at`] and
//! [`same_node_at`] read by PATH, opening a handle on Windows, so they answer there; a data
//! guard holding a path asks them. `DETAILS.md` § "File identity".

mod platform;
mod seen_nodes;

pub use seen_nodes::{SeenNodes, SizedNode};

#[cfg(any(test, feature = "testing"))]
mod hidden;
#[cfg(any(test, feature = "testing"))]
pub use hidden::{HiddenIdentities, hide_identity_of};

use std::collections::HashSet;
use std::fs::Metadata;
use std::path::Path;

/// Which volume a node lives on, as this OS numbers volumes (`st_dev` on Unix). Only
/// ever compared with another read on the same machine in the same session: ❌ never
/// stored, since a device number can change across a reboot or a replug.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DeviceId(u64);

impl DeviceId {
    /// The OS's own number, for an API that takes one (FSEvents' per-device journal).
    pub fn raw(self) -> u64 {
        self.0
    }

    pub(crate) fn from_raw(raw: u64) -> Self {
        Self(raw)
    }

    /// The device an open `file` (a folder too) lives on, as the [`FileId`]s on it name it:
    /// what pairs with the node numbers a bulk listing of that folder carries. `None` where
    /// the filesystem doesn't say.
    pub fn of_open(file: &std::fs::File) -> Option<Self> {
        platform::device_of_open(file)
    }
}

/// Which node an item is on this machine: its device plus its number there. The node
/// number has room for 128 bits, since a ReFS file id doesn't fit in 64.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FileId {
    device: DeviceId,
    node: u128,
}

impl FileId {
    /// The node `metadata` describes (follows a link only if the read that produced
    /// `metadata` did). `None` where this OS's metadata doesn't carry one.
    pub fn of(metadata: &Metadata) -> Option<Self> {
        let id = platform::file_id(metadata)?;
        #[cfg(any(test, feature = "testing"))]
        if hidden::hides(id) {
            return None;
        }
        Some(id)
    }

    /// The node at `path` (the link itself when it's one), whose `lstat` the caller
    /// already holds as `metadata`: read off it where it carries an id (Unix, no further
    /// syscall), else through a handle on `path` (Windows, #1445). `None` where neither
    /// gives a usable id.
    pub fn of_lstat(metadata: &Metadata, path: &Path) -> Option<Self> {
        let id = platform::file_id_of_lstat(metadata, path)?;
        #[cfg(any(test, feature = "testing"))]
        if hidden::hides(id) {
            return None;
        }
        Some(id)
    }

    /// The node at `path`, read by path: the one reader that answers on Windows, where it
    /// opens a handle (`DETAILS.md` § "File identity"). `None` when `path` can't be read or
    /// the filesystem gives no usable id (a network redirector answering zero).
    pub fn at(path: &Path, follow: Follow) -> Option<Self> {
        Self::read_at(path, follow).ok().flatten()
    }

    /// [`FileId::at`] with the failed read kept: `Err` when `path` can't be read (its kind
    /// tells a missing path from an unreadable one), `Ok(None)` when it can but the
    /// filesystem gives no usable id. One read either way, so a guard that must tell "not
    /// there" from "can't tell" asks this ❌ rather than re-reading the path.
    pub fn read_at(path: &Path, follow: Follow) -> std::io::Result<Option<Self>> {
        #[cfg(any(test, feature = "testing"))]
        let follow = crate::dir_read::hidden_loops::played::follow(path, follow);
        let id = platform::file_id_at(path, follow)?;
        #[cfg(any(test, feature = "testing"))]
        let id = crate::dir_read::hidden_loops::played::id_at(path, id);
        #[cfg(any(test, feature = "testing"))]
        if id.is_some_and(hidden::hides) {
            return Ok(None);
        }
        Ok(id)
    }

    /// The node an open `file` names, read through its own handle: never a second open by
    /// path, so a file swapped in at the name after `file` was opened can't answer for it.
    /// `None` where the filesystem gives no usable id.
    pub fn of_open(file: &std::fs::File) -> Option<Self> {
        let id = platform::file_id_of_open(file)?;
        #[cfg(any(test, feature = "testing"))]
        if hidden::hides(id) {
            return None;
        }
        Some(id)
    }

    /// The node a folder's bulk listing numbers `node`, on the folder's `device`
    /// ([`DeviceId::of_open`]). `None` for a number that names no node: zero (some SMB servers
    /// answer it for every file, which would make them all one) or all ones (Windows'
    /// `FILE_INVALID_FILE_ID`, in 64 bits or 128).
    pub fn from_listing(device: DeviceId, node: u128) -> Option<Self> {
        let all_ones = node == u128::MAX || node == u128::from(u64::MAX);
        (node != 0 && !all_ones).then(|| Self::from_parts(device, node))
    }

    /// The device the node lives on.
    pub fn device(self) -> DeviceId {
        self.device
    }

    /// An id read back from a store that kept its two numbers ([`DeviceId::raw`] and
    /// the node number). Only meaningful against ids read on this machine since its
    /// last boot, like any device number.
    pub fn from_stored(device: u64, node: u128) -> Self {
        Self::from_parts(DeviceId::from_raw(device), node)
    }

    /// The node number, for a store that keeps a 64-bit inode. `None` for a number that
    /// doesn't fit, so a wide id reads as "unknown" rather than as a different, truncated one.
    pub fn node_u64(self) -> Option<u64> {
        u64::try_from(self.node).ok()
    }

    pub(crate) fn from_parts(device: DeviceId, node: u128) -> Self {
        Self { device, node }
    }
}

/// Whether a read by path ([`FileId::at`]) follows a final symlink, like `fs::metadata`, or
/// reads the link itself, like `fs::symlink_metadata`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Follow {
    /// The node a final link points at.
    Links,
    /// The link itself.
    NotLinks,
}

/// The device `metadata`'s node lives on. `None` where this OS's metadata doesn't say.
pub fn device_of(metadata: &Metadata) -> Option<DeviceId> {
    #[cfg(any(test, feature = "testing"))]
    if platform::file_id(metadata).is_some_and(hidden::hides) {
        return None;
    }
    platform::device_of(metadata)
}

/// How many names the node has (`st_nlink`). `None` where this OS's metadata doesn't say,
/// which a hardlink dedup reads as "count it": over-counting a size beats losing one.
pub fn link_count(metadata: &Metadata) -> Option<u64> {
    #[cfg(any(test, feature = "testing"))]
    if platform::file_id(metadata).is_some_and(hidden::hides) {
        return None;
    }
    platform::link_count(metadata)
}

/// An `lstat` of a path with its node's id and link count read alongside: what a walk that
/// dedups hard links needs, in one open per item on every OS. On Unix the `stat` carries
/// both; on Windows they live behind a handle (no `Metadata` holds them), so this opens
/// one handle and reads the metadata, the id, and the link count through it, where a
/// `symlink_metadata` plus [`FileId::at`] would open two (#1466).
#[derive(Debug)]
pub struct NodeStat {
    metadata: Metadata,
    id: Option<FileId>,
    links: Option<u64>,
}

impl NodeStat {
    /// The item at `path` itself, links not followed (like `fs::symlink_metadata`). `Err`
    /// exactly when `symlink_metadata` would fail; an id or link count the filesystem won't
    /// give reads `None` on an otherwise good read.
    pub fn lstat(path: &Path) -> std::io::Result<Self> {
        Self::read(path, Follow::NotLinks)
    }

    /// The item a final link at `path` points at (like `fs::metadata`), else the item
    /// itself. `Err` exactly when `metadata` would fail. A walk that follows its root reads
    /// the root this way: `dir_read::WalkEntry::node_stat` picks between the two.
    pub fn stat(path: &Path) -> std::io::Result<Self> {
        Self::read(path, Follow::Links)
    }

    fn read(path: &Path, follow: Follow) -> std::io::Result<Self> {
        #[cfg(any(test, feature = "testing"))]
        let follow = crate::dir_read::hidden_loops::played::follow(path, follow);
        let (metadata, id, links) = platform::read_node(path, follow)?;
        #[cfg(any(test, feature = "testing"))]
        let id = crate::dir_read::hidden_loops::played::id_at(path, id);
        #[cfg(any(test, feature = "testing"))]
        if id.is_some_and(hidden::hides) {
            return Ok(Self {
                metadata,
                id: None,
                links: None,
            });
        }
        Ok(Self { metadata, id, links })
    }

    /// The `lstat` itself.
    pub fn metadata(&self) -> &Metadata {
        &self.metadata
    }

    /// The node's id, `None` where the filesystem gives no usable one.
    pub fn id(&self) -> Option<FileId> {
        self.id
    }

    /// How many names the node has, `None` where the filesystem doesn't say (a hardlink
    /// dedup reads that as "count it", like [`link_count`]).
    pub fn link_count(&self) -> Option<u64> {
        self.links
    }
}

/// What a platform's `read_node` reads: the metadata, the node's id, and its link count.
pub(crate) type NodeParts = (Metadata, Option<FileId>, Option<u64>);

/// Whether a walk meets this file's bytes for the first time, for a total that counts
/// each node once (a hardlinked file isn't counted twice). `seen_nodes` holds the
/// 64-bit node numbers met so far. A file with one name (the overwhelmingly common
/// case) skips the set. A link count or node number the OS can't give counts the
/// bytes: over-counting a total beats losing some. Takes a [`NodeStat`], ❌ never a
/// bare `Metadata`: on Windows no `Metadata` carries the count or the id, so every
/// link counted in full (#1466).
pub fn first_sighting(stat: &NodeStat, seen_nodes: &mut HashSet<u64>) -> bool {
    if stat.link_count().is_none_or(|links| links <= 1) {
        return true;
    }
    stat.id()
        .and_then(FileId::node_u64)
        .is_none_or(|node| seen_nodes.insert(node))
}

/// Whether two reads describe one thing, with "can't tell" kept apart from "no".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sameness {
    /// Both reads carry an identity, and it's the same.
    Same,
    /// Both reads carry an identity, and they differ.
    Different,
    /// At least one read carries no identity on this OS.
    Unknown,
}

impl Sameness {
    /// `true` unless the two are known to differ: the question a data guard asks, so a
    /// platform that can't tell takes the cautious branch.
    pub fn may_be_same(self) -> bool {
        !matches!(self, Self::Different)
    }

    fn of<T: PartialEq>(a: Option<T>, b: Option<T>) -> Self {
        match (a, b) {
            (Some(a), Some(b)) if a == b => Self::Same,
            (Some(_), Some(_)) => Self::Different,
            _ => Self::Unknown,
        }
    }
}

/// Whether `a` and `b` describe the same node.
pub fn same_node(a: &Metadata, b: &Metadata) -> Sameness {
    Sameness::of(FileId::of(a), FileId::of(b))
}

/// Whether the paths `a` and `b` name the same node, links followed ([`FileId::at`]).
/// `Unknown` when either can't be read or carries no id.
pub fn same_node_at(a: &Path, b: &Path) -> Sameness {
    Sameness::of(FileId::at(a, Follow::Links), FileId::at(b, Follow::Links))
}

/// Whether `a` and `b` live on the same device.
pub fn same_device(a: &Metadata, b: &Metadata) -> Sameness {
    Sameness::of(device_of(a), device_of(b))
}

/// The device the node at `path` lives on, links followed, read by path: the one device
/// reader that answers on Windows, where it opens a handle and names the volume by its
/// mount manager GUID, or a share by server and share (❗ there, compare it only with another
/// `device_at`: a [`FileId`]'s device is the volume serial, which a share and the server's
/// own disk share). `None` when `path` can't be read or the OS gives no device.
pub fn device_at(path: &Path) -> Option<DeviceId> {
    #[cfg(any(test, feature = "testing"))]
    if platform::file_id_at(path, Follow::Links)
        .ok()
        .flatten()
        .is_some_and(hidden::hides)
    {
        return None;
    }
    platform::device_at(path)
}

/// Whether the paths `a` and `b` live on the same device, links followed ([`device_at`]).
/// `Unknown` when either can't be read or carries no device.
pub fn same_device_at(a: &Path, b: &Path) -> Sameness {
    Sameness::of(device_at(a), device_at(b))
}

#[cfg(test)]
mod tests;
