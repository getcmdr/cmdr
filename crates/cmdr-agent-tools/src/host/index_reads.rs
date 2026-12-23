//! What a read asks of the host's drive index: a folder's children, a folder's recursive totals,
//! how a volume's index stands, and what its scanner leaves out on purpose. Every answer is a
//! fact the index holds; the crate shapes it.

use cmdr_index::Freshness;
use cmdr_index::store::{DirStats, EntryRow};

/// How one volume's index stands right now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexVolumeFact {
    /// An index is registered (and kept live) for the volume. Registered isn't indexed: a
    /// search's walk stands an instance up on a drive nothing has scanned, so read it with
    /// `freshness`.
    pub enabled: bool,
    /// The index's freshness, `None` when it has none.
    pub freshness: Option<Freshness>,
    /// The OS lost track of changes somewhere on the volume since its last full scan, and Cmdr
    /// waits for the next one instead of rescanning. A fresh index can be wrong anywhere then.
    pub signals_lost: bool,
    /// The folders a rescan is queued or running for, as absolute app paths. A fresh index can
    /// be wrong at, under, or above one.
    pub rescans_due: Vec<String>,
}

/// The host's drive index, read by volume id. A volume the host doesn't serve (a saved share
/// that isn't connected) answers from the database its last walk left, read-only. Blocking reads:
/// the host answers each in place, as the index does.
pub trait IndexReads: Send + Sync {
    /// What `volume_id`'s index holds directly under `path`, or `None` when the folder isn't
    /// indexed (a folder nothing has listed counts: its rows would be a lower bound).
    ///
    /// # Errors
    ///
    /// The index's own failure, in words.
    fn list_children(&self, volume_id: &str, path: &str) -> Result<Option<Vec<EntryRow>>, String>;

    /// The one row `volume_id`'s index holds for `path`: what it is (a folder, a file, a link), a
    /// file's size, its mtime. `None` when the index doesn't hold the path. Unlike
    /// [`list_children`](Self::list_children), a row under a folder nothing has listed still
    /// answers: the row is a fact about that entry.
    ///
    /// # Errors
    ///
    /// The index's own failure, in words.
    fn entry(&self, volume_id: &str, path: &str) -> Result<Option<EntryRow>, String>;

    /// The recursive size, counts, and honesty flags under `path`, or `None` when the index
    /// doesn't cover it.
    ///
    /// # Errors
    ///
    /// The index's own failure, in words.
    fn dir_stats(&self, volume_id: &str, path: &str) -> Result<Option<DirStats>, String>;

    /// [`dir_stats`](Self::dir_stats) for many paths of one volume, in the order asked.
    ///
    /// # Errors
    ///
    /// The index's own failure, in words.
    fn dir_stats_batch(&self, volume_id: &str, paths: &[String]) -> Result<Vec<Option<DirStats>>, String>;

    /// Whether `volume_id` is indexed, and how fresh that index is. A volume with no index
    /// answers `enabled: false`, never an error.
    fn volume_status(&self, volume_id: &str) -> IndexVolumeFact;

    /// The ground a walker holds on `volume_id` right now, so a folder it's moving can say so.
    /// Empty when nothing is moving, which is also the answer for a volume whose status can't be
    /// read: a missing status must not invent motion.
    fn walked_roots(&self, volume_id: &str) -> Vec<String>;

    /// Whether the scanner leaves `path` out of `volume_id`'s index on purpose (a junk basename,
    /// a pseudo-filesystem at a root, a boot disk's system prefixes). One path, not its
    /// ancestors. May stat, so call it off the async thread.
    fn scan_skips(&self, volume_id: &str, path: &str) -> bool;
}
