//! The entries a header walk (`walk.rs`) keeps: a file split over a set's parts put back together,
//! hard links resolved, and each solid group's start.

use std::collections::HashMap;

use super::super::error::ArchiveError;
use super::super::name::{SanitizedName, sanitize_entry_name};
use super::super::raw::{MAX_PATH_BYTES, PathBudget};
use super::checksum::Expected;
use super::entry::{Encryption, Entry, Kind, Segment};
use super::v5;
use super::vint::corrupt;

/// One part of a split file's data, as a continuation header describes it.
pub(super) struct Part {
    pub volume: usize,
    pub offset: u64,
    pub len: u64,
    /// The data continues in the next part still.
    pub split_after: bool,
    /// The header's checksums: this part's packed bytes', unless it's the
    /// last part, whose are the whole file's.
    pub checksums: Expected,
    pub encryption: Option<Encryption>,
}

/// The entries a walk keeps, with what later entries are judged against: the
/// latest entry under each sanitized name (for hard links) and whether a solid
/// group has started.
pub(super) struct Collector {
    entries: Vec<Entry>,
    /// The latest entry under each sanitized name, so a hard link resolves to
    /// what its target name meant at that point in the archive.
    by_name: HashMap<String, usize>,
    /// The entry that opened the current solid group: the latest regular file
    /// without the solid bit.
    group_start: Option<usize>,
    max_entries: usize,
    paths: PathBudget,
}

impl Collector {
    pub(super) fn new(max_entries: usize) -> Self {
        Self {
            entries: Vec::new(),
            by_name: HashMap::new(),
            group_start: None,
            max_entries,
            paths: PathBudget::new(MAX_PATH_BYTES),
        }
    }

    /// The solid group the next entry, of `kind`, belongs to (see
    /// `Entry::group_start`): a regular file without the solid bit opens one, a
    /// solid one continues the current one (`None` when there's none to
    /// continue). Entries with no data (directories, links) neither open nor
    /// break a run, and belong to none.
    pub(super) fn group_start(&mut self, kind: Kind, solid: bool) -> Option<usize> {
        if kind != Kind::File {
            return None;
        }
        if !solid {
            self.group_start = Some(self.entries.len());
        }
        self.group_start
    }

    pub(super) fn push(&mut self, entry: Entry) -> Result<(), ArchiveError> {
        // A split file's continuation is the next file header RAR writes.
        if self.split_pending() {
            return Err(corrupt("a file split into the next part that never continues there"));
        }
        self.paths.take(entry.name.len())?;
        if let SanitizedName::Accepted(path) = sanitize_entry_name(&entry.name) {
            self.by_name.insert(path, self.entries.len());
        }
        self.entries.push(entry);
        if self.entries.len() > self.max_entries {
            return Err(ArchiveError::TooManyItems { max: self.max_entries });
        }
        Ok(())
    }

    /// A hard link's or file copy's target: the latest EARLIER entry under the
    /// sanitized target name, and only when that's a regular file (not a
    /// directory, not itself a link, so links never chain or cycle). `None`
    /// reads as `Corrupt`.
    pub(super) fn resolve_link(&self, target: &[u8]) -> Option<usize> {
        let SanitizedName::Accepted(path) = sanitize_entry_name(&v5::decode_name(target)) else {
            return None;
        };
        let index = *self.by_name.get(&path)?;
        (self.entries.get(index)?.kind == Kind::File).then_some(index)
    }

    /// Whether the last entry's data continues in the next part.
    pub(super) fn split_pending(&self) -> bool {
        self.entries.last().is_some_and(|entry| entry.split_after)
    }

    /// Extends the split file the previous part ended with by `part`, the
    /// continuation header in this part (its `name`, `size`, and checksums).
    /// The continuation must match what it continues: the same name, the same
    /// unpacked size, and a previous part that said the data goes on, else
    /// `Corrupt`. Every part's checksums but the last's cover that part's
    /// packed bytes, so the previous header's move onto its segment and this
    /// one's become the file's.
    pub(super) fn continue_split(&mut self, name: &str, size: Option<u64>, part: Part) -> Result<(), ArchiveError> {
        let entry = self
            .entries
            .last_mut()
            .filter(|entry| entry.split_after)
            .ok_or_else(|| corrupt("a file continuing from a part that didn't leave one split"))?;
        // One stream encrypted once: the same cipher, salt, and IV in every
        // part's header. Only the flags move on (RAR 5 sets "tweaked
        // checksums" in the last part alone, whose checksum is the file's).
        let same_cipher = match (&entry.encryption, &part.encryption) {
            (None, None) => true,
            (Some(Encryption::Rar5(was)), Some(Encryption::Rar5(now))) => {
                (was.version, was.kdf_count, was.salt, was.iv) == (now.version, now.kdf_count, now.salt, now.iv)
            }
            (Some(was @ Encryption::Rar4 { .. }), Some(now)) => was == now,
            _ => false,
        };
        if entry.name != name || entry.size != size || !same_cipher {
            return Err(corrupt(
                "a continuation header that doesn't match the file it continues",
            ));
        }
        entry.packed_size = entry
            .packed_size
            .checked_add(part.len)
            .ok_or_else(|| corrupt("a split file whose sizes overflow"))?;
        if let Some(last) = entry.segments.last_mut() {
            last.packed = Some(entry.checksums);
        }
        entry.segments.push(Segment {
            volume: part.volume,
            offset: part.offset,
            len: part.len,
            packed: None,
        });
        entry.checksums = part.checksums;
        entry.encryption = part.encryption;
        entry.split_after = part.split_after;
        Ok(())
    }

    pub(super) fn done(self) -> Vec<Entry> {
        self.entries
    }
}
