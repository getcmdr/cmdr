//! Which of a directory's entries the bulk reader reads Finder tags for.

use std::collections::HashSet;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use cmdr_fs::apple_double::volume_keeps_sidecars;
use cmdr_fs::attr_buf::{EF_NO_XATTRS, Record};
use cmdr_fs::entry::TagRef;

use super::super::RawDirEntry;

/// What a record says about an entry's Finder tags, before any read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MayHaveTags {
    /// The filesystem says it has no extended attribute at all.
    No,
    /// It may have some, so its names are asked for.
    Ask,
    /// The filesystem doesn't report the flag (exFAT, FAT, SMB).
    Unknown,
}

impl MayHaveTags {
    pub(super) fn of(record: &Record<'_>) -> Self {
        match record.ext_flags {
            Some(flags) if flags & EF_NO_XATTRS != 0 => Self::No,
            Some(_) => Self::Ask,
            None => Self::Unknown,
        }
    }
}

/// Fills in one directory's Finder tags, reading as few files as it can.
///
/// On a volume that keeps extended attributes in `._name` sidecars, each read would look for
/// a second file on a drive that's often slow, so there only an entry whose sidecar the
/// listing holds is read, once the listing is whole.
pub(super) struct TagPass<'a> {
    dir: &'a Path,
    read_tags: &'a dyn Fn(&Path) -> Vec<TagRef>,
    /// Whether the volume keeps sidecars, asked once and only when an entry's flag is unknown.
    keeps_sidecars: Option<bool>,
}

impl<'a> TagPass<'a> {
    pub(super) fn new(dir: &'a Path, read_tags: &'a dyn Fn(&Path) -> Vec<TagRef>) -> Self {
        Self {
            dir,
            read_tags,
            keeps_sidecars: None,
        }
    }

    /// Reads the tags of the batch that starts at `first`.
    pub(super) fn batch(&mut self, entries: &mut [RawDirEntry], first: usize, may_have_tags: &[MayHaveTags]) {
        for (entry, may) in entries[first..].iter_mut().zip(may_have_tags) {
            let asks = match may {
                MayHaveTags::No => false,
                MayHaveTags::Ask => true,
                MayHaveTags::Unknown => !*self
                    .keeps_sidecars
                    .get_or_insert_with(|| volume_keeps_sidecars(self.dir)),
            };
            if asks {
                entry.tags = (self.read_tags)(&entry.path);
            }
        }
    }

    /// On a sidecar volume, reads the entries whose `._name` the whole listing holds.
    pub(super) fn finish(self, entries: &mut [RawDirEntry]) {
        if self.keeps_sidecars != Some(true) {
            return;
        }
        let with_sidecar: HashSet<Vec<u8>> = entries
            .iter()
            .filter_map(|entry| Some(entry.path.file_name()?.as_bytes().strip_prefix(b"._")?.to_vec()))
            .collect();
        for entry in entries {
            if entry
                .path
                .file_name()
                .is_some_and(|name| with_sidecar.contains(name.as_bytes()))
            {
                entry.tags = (self.read_tags)(&entry.path);
            }
        }
    }
}
