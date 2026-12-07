//! [`NodeIdentity`]: which filesystem node sits at a path, beyond its name.

use std::path::Path;
use std::time::SystemTime;

use crate::file_identity::FileId;

/// Which filesystem node an entry is, so "the same name" and "the same thing" can
/// be told apart ([`Volume::node_identity`](super::Volume::node_identity)).
///
/// A path can't answer it alone: the macOS Trash hands a freed name to the next
/// item trashed under it, so the folder at `~/.Trash/Invoices` today may be a
/// stranger to the one Cmdr put there last week.
///
/// Inode plus birth time, ❌ no device number: `st_dev` can change across a reboot
/// or a replug while the node stays put. Why, and the evidence:
/// `crates/cmdr-operation-log/DETAILS.md` § "A trashed item must still be the one trashed".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NodeIdentity {
    /// The node's inode number (`st_ino`; on Windows the NTFS file reference).
    pub inode: u64,
    /// When the node was created (`st_birthtime`), in nanoseconds since the Unix
    /// epoch.
    pub birth_nanos: i64,
}

impl NodeIdentity {
    /// The identity `metadata` describes, read off an `lstat`. `None` when the
    /// filesystem keeps no birth time (or one before 1970), since an inode alone
    /// can be reused once its node is gone, and when the OS gives no 64-bit node
    /// number ([`FileId::node_u64`]). Always `None` on Windows, whose `Metadata`
    /// carries no file id: a caller holding the path asks [`NodeIdentity::of_at`].
    pub fn of(metadata: &std::fs::Metadata) -> Option<Self> {
        Self::from_parts(FileId::of(metadata)?, metadata.created().ok()?)
    }

    /// The identity of the entry at `path` (the link itself when it's one), whose
    /// `lstat` the caller already holds as `metadata`. Where `metadata` carries the id
    /// (Unix) this is [`NodeIdentity::of`] with no further syscall; on Windows it reads
    /// the id through a handle ([`FileId::of_lstat`]), the one reader that answers there
    /// (#1445).
    pub fn of_at(metadata: &std::fs::Metadata, path: &Path) -> Option<Self> {
        Self::from_parts(FileId::of_lstat(metadata, path)?, metadata.created().ok()?)
    }

    /// The identity a node id and a creation time make: `None` for an id past 64 bits
    /// (a ReFS id) or a time before 1970.
    pub fn from_parts(id: FileId, born: SystemTime) -> Option<Self> {
        let inode = id.node_u64()?;
        let born = born.duration_since(std::time::UNIX_EPOCH).ok()?;
        Some(Self {
            inode,
            birth_nanos: i64::try_from(born.as_nanos()).ok()?,
        })
    }
}
