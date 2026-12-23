//! What a listing reports while it runs: its cumulative tally, and the work it
//! does before its first entry ([`ListingPhase`]). Re-exported from `volume`.

use serde::{Deserialize, Serialize};

use crate::entry::FileEntry;

/// Running tally a `Volume`'s directory walk reports through its progress
/// callback. Replaces the old `Fn(usize)` callback shape so backends can
/// stream the bytes-and-dirs UI numbers alongside the file count.
///
/// Semantics: every field is the *cumulative* count for the current listing
/// scope (a single `list_directory` call, or a single `scan_for_copy_batch`
/// invocation). `files` excludes directories and `bytes` is the sum of file
/// sizes only (directories contribute 0). Consumers that want the total
/// entry count for "Loading N entries…" displays read `files + dirs`.
// DEFAULT-OK: zero really is "nothing enumerated yet", the state a listing is in before
// its walk starts.
///
/// Build one with a struct literal ending in `..ListingProgress::default()`, so a
/// new field lands here and nowhere else.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ListingProgress {
    /// Files enumerated so far, directories excluded.
    pub files: usize,
    /// Directories enumerated so far.
    pub dirs: usize,
    /// Sum of file sizes so far; directories contribute 0.
    pub bytes: u64,
    /// What the listing is doing before its first entry, when that takes a while
    /// and has its own measure (a backup's index load). `None` while it's only
    /// enumerating, which is nearly every listing.
    pub phase: Option<ListingPhase>,
}

/// The work a listing does before it can enumerate, with its own progress.
///
/// Typed and word-free: the frontend words each phase. Movement in a phase counts
/// as progress for the listing's stall watch, since no entry arrives meanwhile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ListingPhase {
    /// Loading a backup repository's index, which every folder inside a snapshot
    /// needs first. Counts the repo's index files and their bytes, read so far
    /// and in all.
    LoadingIndex {
        /// Bytes of index files read so far.
        done_bytes: u64,
        /// The index files' sizes, summed.
        total_bytes: u64,
        /// Index files read so far.
        done_files: u32,
        /// Index files in the repo.
        total_files: u32,
    },
    /// Unpacking an archive that sits inside another archive to a local copy,
    /// which it needs before it can be listed.
    UnpackingArchive {
        /// Bytes unpacked so far.
        done_bytes: u64,
        /// The archive's size, when the outer archive records it.
        total_bytes: Option<u64>,
    },
    /// Reading an archive's contents list, which every folder inside it needs first. For a
    /// compressed tar that means the whole file.
    ReadingArchive {
        /// Bytes of the archive read so far.
        done_bytes: u64,
        /// The archive's size where the read goes through all of it (a compressed tar), so
        /// it's where `done_bytes` ends. `None` for a format that reads its headers or its
        /// own contents list alone, a sliver nobody can size ahead: "12 MB of 40 GB" would
        /// promise a wait that never comes.
        total_bytes: Option<u64>,
    },
    /// Reading every row's Finder tags, which a pane sorted by Tags needs before it can
    /// show its rows in order. Counts rows, read so far and in all.
    ReadingTags {
        /// Rows whose tags are read.
        done: u64,
        /// Rows in the listing.
        total: u64,
    },
}

impl ListingProgress {
    /// A tick that reports only `phase`, with nothing enumerated yet.
    pub fn in_phase(phase: ListingPhase) -> Self {
        Self {
            phase: Some(phase),
            ..Self::default()
        }
    }

    /// Total entries enumerated so far (files + dirs). Convenience for the
    /// streaming listing UI, which renders one "Loaded N entries…" line.
    pub fn entries(&self) -> usize {
        self.files + self.dirs
    }

    /// The whole of `entries` folded into one tick, for a backend whose listing
    /// arrives in a single piece and so has nothing incremental to report.
    ///
    /// The trait asks every backend to call `on_progress` at least once, and an
    /// atomic listing (an archive's central directory, a git snapshot's tree)
    /// has exactly one honest thing to say. Shared so the two agree on what a
    /// directory contributes: a count, and no bytes.
    pub fn of(entries: &[FileEntry]) -> Self {
        let mut progress = Self::default();
        for entry in entries {
            if entry.is_directory {
                progress.dirs += 1;
            } else {
                progress.files += 1;
                progress.bytes = progress.bytes.saturating_add(entry.size.unwrap_or(0));
            }
        }
        progress
    }
}
