//! What only a zip's tree answers: which central-directory entry is behind a
//! node, and the tree a zip leaves without some of its entries. An edit picks and
//! plans through these (`../../mutation/pick.rs`).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::super::error::ArchiveError;
use super::super::source::ArchiveByteSource;
use super::super::zip;
use super::{ArchiveIndex, EntryStore, normalize_lookup};

impl ArchiveIndex {
    /// This zip's tree as it reads once the FILE entries at `files` are gone,
    /// parsed again from `source`, the bytes this index came from: what the
    /// tree hid beneath them (an entry under a file) shows. It's what an edit
    /// that replaces such a file with a folder will hold, since that edit keeps
    /// those entries (`Changeset::replaced_files`), so the edit plans against
    /// it. A path that isn't a zip file node here is ignored.
    pub fn zip_without_files(&self, source: &dyn ArchiveByteSource, files: &[String]) -> Result<Self, ArchiveError> {
        let gone = files.iter().filter_map(|file| self.zip_entry_at(file)).collect();
        Self::zip_without_entries(source, &gone)
    }

    /// The tree of the zip `source` holds, without the entries at `gone`, places
    /// in its central directory.
    pub(crate) fn zip_without_entries(
        source: &dyn ArchiveByteSource,
        gone: &HashSet<usize>,
    ) -> Result<Self, ArchiveError> {
        let mut entries = zip::parse(source)?;
        entries.retain(|(_, handle)| !gone.contains(&handle.ordinal()));
        Self::from_zip(entries)
    }

    /// Whether two of this zip's entries share bytes: some entry's local header and compressed data
    /// run past where the next entry's local header starts (or two entries start at the same place).
    /// An honest zip lays its entries end to end; overlap is how a "zip quine" or an overlapping
    /// bomb gets a few kilobytes of data to unpack to gigabytes. A lower bound (the 30-byte fixed
    /// header plus the compressed size; the name and extra field only add to it), so an honest zip
    /// never trips it. `false` for every other format.
    pub fn zip_entries_overlap(&self) -> bool {
        let EntryStore::Zip(files) = &self.store else {
            return false;
        };
        const LOCAL_HEADER_FIXED: u64 = 30;
        let mut spans: Vec<(u64, u64)> = files
            .iter()
            .map(|(path, handle)| {
                let packed = self.nodes.get(path).and_then(|node| node.compressed_size).unwrap_or(0);
                (handle.header_offset(), LOCAL_HEADER_FIXED.saturating_add(packed))
            })
            .collect();
        spans.sort_unstable();
        spans
            .windows(2)
            .any(|pair| pair[0].0.saturating_add(pair[0].1) > pair[1].0)
    }

    /// A zip's read handles, `None` for every other format.
    fn zip_handles(&self) -> Option<&HashMap<Arc<str>, zip::ZipHandle>> {
        match &self.store {
            EntryStore::Zip(files) => Some(files),
            EntryStore::Tar(_)
            | EntryStore::SevenZ(_)
            | EntryStore::Compressed(_)
            | EntryStore::Lha(_)
            | EntryStore::Cab(_)
            | EntryStore::Rar(_)
            | EntryStore::DiskImage(_)
            | EntryStore::Pkg(_) => None,
        }
    }

    /// Every FILE node of a zip, with its entry's place in the central directory.
    pub(in crate::read) fn zip_files(&self) -> impl Iterator<Item = (&Arc<str>, usize)> {
        self.zip_handles()
            .into_iter()
            .flatten()
            // A sidecar's handle sits in there too, and is no node.
            .filter(|(path, _)| self.nodes.contains_key(&**path))
            .map(|(path, handle)| (path, handle.ordinal()))
    }

    /// The place in the central directory of the zip entry behind the FILE node
    /// at `inner_path`, or `None` when there's no such zip file node.
    pub(crate) fn zip_entry_at(&self, inner_path: &str) -> Option<usize> {
        let path = normalize_lookup(inner_path);
        self.nodes.get(path).filter(|node| !node.is_dir)?;
        Some(self.zip_handles()?.get(path)?.ordinal())
    }

    /// The place in the central directory of the `__MACOSX` sidecar the zip item
    /// at `inner_path` wears, the one its xattrs are read from.
    pub(crate) fn zip_sidecar_of(&self, inner_path: &str) -> Option<usize> {
        let sidecar = self.lazy_sidecars.get(normalize_lookup(inner_path))?;
        Some(self.zip_handles()?.get(&sidecar.key)?.ordinal())
    }
}
