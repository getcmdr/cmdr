//! Compare directories (⇧F2): which files each pane marks against the other.
//!
//! Total Commander's "Compare directories": files are matched by name, folders are
//! left alone, and each pane marks the files the other pane lacks plus, per
//! [`CompareDirectoriesMode`], the copies that are newer or differ in size. Equal
//! files and the older copy stay unmarked, so after a compare the marked rows
//! are exactly what F5 would bring the other side up to date with.
//!
//! It reads the two cached listings under ONE lock and answers in each pane's own
//! row space ([`CachedListing::rows`](super::cached_listing::CachedListing::rows)),
//! so the indices are ready to become a selection, and a row the pane doesn't
//! show (a hidden file, scratch) is never marked. Row numbers only fit a pane
//! showing the same committed state, so the answer carries each listing's revision.
//! Scratch drift is committed before reading; `settled` confirms the requested visibility.
//! The frontend marks nothing unless its own applied revisions also match.

use std::sync::atomic::Ordering;

use serde::{Deserialize, Serialize};

use cmdr_sync::classify::{compare_files, pair_names};
use cmdr_sync::model::{CompareBy, CompareOptions, NodeKind, SyncNode, Verdict};

use crate::Inner;
use crate::ListingLookupError;
use crate::listing_id::ListingId;
use crate::visible_rows::VisibleRows;
use cmdr_fs::entry::FileEntry;

/// Which copies count as different, beyond the files missing on the other side
/// (marked in every mode).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum CompareDirectoriesMode {
    /// Total Commander's default: the newer copy of a file is marked, the older
    /// one isn't.
    NewerAndMissing,
    /// Only the files the other side doesn't have.
    Missing,
    /// Both copies of a file whose size differs, whichever is newer.
    SizeAndMissing,
}

/// Why a comparison didn't answer. Typed, so the frontend never reads a message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum CompareDirectoriesError {
    /// A pane's listing is no longer cached (its pane moved on).
    Gone {
        /// The listing the comparison asked for.
        listing_id: String,
    },
    /// A pane's row space moved on since the frontend read it.
    Changed {
        /// The listing whose rows changed.
        listing_id: String,
    },
    /// The comparison didn't finish within its deadline.
    TimedOut,
    /// The comparison's worker failed; `detail` is log text only.
    Internal {
        /// What went wrong, for the log.
        detail: String,
    },
}

impl From<ListingLookupError> for CompareDirectoriesError {
    fn from(err: ListingLookupError) -> Self {
        match err {
            ListingLookupError::Gone { listing_id } => Self::Gone { listing_id },
            // A comparison never waits on a re-sort, so this can't reach it; a pane whose
            // sort was replaced reads as rows that moved on.
            ListingLookupError::Changed { listing_id } | ListingLookupError::Superseded { listing_id } => {
                Self::Changed { listing_id }
            }
        }
    }
}

/// The rows to mark in each pane, in that pane's row space (no `..` offset), and
/// which state of each listing they were read from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CompareDirectoriesResult {
    /// The left pane's rows to mark.
    pub left: Vec<usize>,
    /// The right pane's rows to mark.
    pub right: Vec<usize>,
    /// The committed visible revision the rows were read at. A pane may mark them
    /// only while its applied revision is exactly this.
    pub left_sequence: u64,
    /// The right pane's twin of `left_sequence`.
    pub right_sequence: u64,
    /// Requested visibility matches both reconciled committed listings.
    /// Publication latency is irrelevant.
    pub settled: bool,
}

impl Inner {
    /// Compares the files two panes show and answers which rows each should mark.
    pub(crate) fn compare_directories(
        &self,
        left_listing_id: &ListingId,
        left_include_hidden: bool,
        right_listing_id: &ListingId,
        right_include_hidden: bool,
        mode: CompareDirectoriesMode,
    ) -> Result<CompareDirectoriesResult, ListingLookupError> {
        let cache = self.reconciled_cache(&[left_listing_id, right_listing_id]);
        let left = cache
            .get(left_listing_id)
            .ok_or_else(|| ListingLookupError::gone(left_listing_id))?;
        let right = cache
            .get(right_listing_id)
            .ok_or_else(|| ListingLookupError::gone(right_listing_id))?;
        left.touch();
        right.touch();
        let left_sequence = left.sequence.load(Ordering::Acquire);
        let right_sequence = right.sequence.load(Ordering::Acquire);
        let settled = left.include_hidden() == left_include_hidden && right.include_hidden() == right_include_hidden;

        let left_rows = left.rows(left_include_hidden);
        let right_rows = right.rows(right_include_hidden);
        let (left_marked, right_marked) = rows_to_mark(&left_rows, &right_rows, mode);
        drop(left_rows);
        drop(right_rows);
        drop(cache);

        Ok(CompareDirectoriesResult {
            left: left_marked,
            right: right_marked,
            left_sequence,
            right_sequence,
            settled,
        })
    }
}

/// The rows each pane marks. Files pair the way Synchronize folders pairs them
/// (`cmdr_sync::classify::pair_names`: the exact spelling first, else a fold
/// unique on BOTH sides, so the two panes always agree), and a pair compares
/// through `compare_files`, so ⇧F2 and a sync agree on which copy is newer.
fn rows_to_mark(
    left: &VisibleRows<'_>,
    right: &VisibleRows<'_>,
    mode: CompareDirectoriesMode,
) -> (Vec<usize>, Vec<usize>) {
    let (left_files, right_files) = (files(left), files(right));
    let options = options_for(mode);
    let (mut left_marked, mut right_marked) = (Vec::new(), Vec::new());
    let (left_names, right_names) = (names(&left_files), names(&right_files));
    for pair in pair_names(&borrowed(&left_names), &borrowed(&right_names)) {
        match pair {
            (Some(l), None) => left_marked.push(left_files[l].0),
            (None, Some(r)) => right_marked.push(right_files[r].0),
            (Some(l), Some(r)) => {
                let Some(options) = &options else { continue };
                let verdict = compare_files(&node(left_files[l].1), &node(right_files[r].1), options);
                let (mark_left, mark_right) = marks(mode, verdict);
                if mark_left {
                    left_marked.push(left_files[l].0);
                }
                if mark_right {
                    right_marked.push(right_files[r].0);
                }
            }
            (None, None) => {}
        }
    }
    left_marked.sort_unstable();
    right_marked.sort_unstable();
    (left_marked, right_marked)
}

/// A pane's files (folders are left alone), each with its row.
fn files<'a>(rows: &VisibleRows<'a>) -> Vec<(usize, &'a FileEntry)> {
    rows.iter()
        .enumerate()
        .filter(|(_, entry)| !entry.is_directory)
        .collect()
}

fn names<'a>(files: &[(usize, &'a FileEntry)]) -> Vec<std::borrow::Cow<'a, str>> {
    files.iter().map(|(_, entry)| entry.listed_name()).collect()
}

fn borrowed<'a>(names: &'a [std::borrow::Cow<'_, str>]) -> Vec<&'a str> {
    names.iter().map(|name| &**name).collect()
}

/// How a mode compares a pair; `None` when it only marks what's missing.
fn options_for(mode: CompareDirectoriesMode) -> Option<CompareOptions> {
    let by = match mode {
        CompareDirectoriesMode::Missing => return None,
        CompareDirectoriesMode::NewerAndMissing => CompareBy::DateAndSize,
        CompareDirectoriesMode::SizeAndMissing => CompareBy::SizeOnly,
    };
    Some(CompareOptions {
        by,
        subfolders: false,
        ..CompareOptions::default()
    })
}

/// Which copies of a pair the mode marks, `(left, right)`. An unknown time or
/// size never marks (`compare_files` says `Unknown`): we only claim a difference
/// we can see. Newer-and-missing marks the newer copy only, so a same-time pair
/// whose sizes differ stays unmarked; size-and-missing marks both copies.
fn marks(mode: CompareDirectoriesMode, verdict: Verdict) -> (bool, bool) {
    match (mode, verdict) {
        (CompareDirectoriesMode::NewerAndMissing, Verdict::LeftNewer) => (true, false),
        (CompareDirectoriesMode::NewerAndMissing, Verdict::RightNewer) => (false, true),
        (CompareDirectoriesMode::SizeAndMissing, Verdict::Differs) => (true, true),
        _ => (false, false),
    }
}

/// A pane's file as the comparison reads it. Always a file: ⇧F2 compares what
/// the pane lists as non-folders, a symlink to a file included, as it always has.
/// The name stays empty (pairing is done), so this allocates nothing.
fn node(entry: &FileEntry) -> SyncNode {
    SyncNode {
        name: String::new(),
        kind: NodeKind::File,
        size: entry.size,
        mtime: entry.modified_at,
    }
}
