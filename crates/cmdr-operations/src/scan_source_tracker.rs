//! Per-TOP-LEVEL-source bookkeeping over a flat scan result.
//!
//! A scan hands back one flat list of files; the drivers report progress and
//! outcomes per top-level source the user actually selected. `SourceItemTracker`
//! is the bridge: it counts down each source's files and says when one is
//! finished and with what verdict, so `source_item_done` fires once per
//! source rather than once per file.
//!
//! ❗ A source's identity here is `source_root` + the first component of the
//! file's path relative to it (`top_level_source_path`), ❌ never the file's own
//! parent. Getting that wrong reports a deep child as a finished source.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use cmdr_operation_log::types::SkipReason;

use super::endings::NotLanded;
use super::scan_cache::UnreadableFolder;
use super::state::FileInfo;
use super::types::{SourceItemOutcome, TopLevelSkipped};
/// Builds a map from top-level source path to the number of files it contains in the scan result.
///
/// Each `FileInfo` has a `source_root` (the parent of the top-level source) and a `path` (the full
/// file path). The top-level source is reconstructed as `source_root + first component of (path
/// relative to source_root)`.
pub(super) fn build_source_file_counts(files: &[FileInfo]) -> HashMap<PathBuf, usize> {
    let mut counts = HashMap::new();
    for file_info in files {
        let top_level_source = top_level_source_path(file_info);
        *counts.entry(top_level_source).or_insert(0) += 1;
    }
    counts
}

/// Reconstructs the top-level source path from a `FileInfo`.
///
/// For a file at `/home/user/docs/mydir/sub/file.txt` with `source_root = /home/user/docs`,
/// returns `/home/user/docs/mydir`.
/// For a single file `/home/user/docs/file.txt` with `source_root = /home/user/docs`,
/// returns `/home/user/docs/file.txt`.
///
/// ❗ The source is the ANCESTOR of the file's path directly under `source_root`, a slice of
/// that path, so it keeps the spelling the start handed in, ❌ never a re-`join`: on Windows
/// `C:/x/dir` joined with `old.iso` is `C:/x/dir\old.iso`, which no caller's key for the source
/// (`C:/x/dir/old.iso`, as sent) matches, so a suggested-ops delete never marked its op done.
pub(super) fn top_level_source_path(file_info: &FileInfo) -> PathBuf {
    file_info
        .path
        .ancestors()
        .find(|ancestor| ancestor.parent() == Some(file_info.source_root.as_path()))
        // Fallback: the path itself (shouldn't happen with a well-formed FileInfo).
        .map_or_else(|| file_info.path.clone(), Path::to_path_buf)
}

/// What a move left in its source, as its completion counts it ([`count_left_behind`]).
pub(super) struct LeftBehind {
    /// The scanned files that stayed.
    pub files: usize,
    /// Everything that stayed, by why: how many, and their bytes. The files above, and one each for
    /// what stayed with no scanned file in it (an empty folder, a link the scan left out), which
    /// the scan's file count has none of.
    pub by_reason: Vec<(NotLanded, usize, u64)>,
    /// The picked items that landed nothing.
    pub top_level: TopLevelSkipped,
}

impl LeftBehind {
    fn add(&mut self, why: NotLanded, bytes: u64) {
        match self.by_reason.iter_mut().find(|(known, ..)| *known == why) {
            Some((_, items, so_far)) => {
                *items += 1;
                *so_far += bytes;
            }
            None => self.by_reason.push((why, 1, bytes)),
        }
    }

    /// The bytes of the scanned files that stayed.
    pub(super) fn bytes(&self) -> u64 {
        self.by_reason.iter().map(|(_, _, bytes)| bytes).sum()
    }
}

/// What [`count_left_behind`] gathers on one picked item.
struct FilesOfSource {
    /// The item is a file itself, ❌ not a folder holding some.
    is_the_source: bool,
    all_stayed: bool,
}

/// Counts what stayed at or below the paths in `left`, in the scan's own unit: every file of a
/// folder that stayed counts, since the move counted each as it staged it. A file stayed for the
/// reason nearest to it.
pub(super) fn count_left_behind(
    files: &[FileInfo],
    sources: &[PathBuf],
    left: &HashMap<PathBuf, NotLanded>,
) -> LeftBehind {
    let mut behind = LeftBehind {
        files: 0,
        by_reason: Vec::new(),
        top_level: TopLevelSkipped::default(),
    };
    // The folders above what stayed for a reason of its own.
    let mut kept: HashSet<&Path> = HashSet::new();
    for (path, _) in left.iter().filter(|(_, why)| why.has_own_reason()) {
        for above in path.ancestors().skip(1) {
            if !kept.insert(above) {
                break;
            }
        }
    }
    let mut holding_files: HashSet<&Path> = HashSet::new();
    let mut by_source: HashMap<PathBuf, FilesOfSource> = HashMap::new();
    for file in files {
        let mut nearest = None;
        for above in file.path.ancestors() {
            if let Some(&why) = left.get(above) {
                holding_files.insert(above);
                nearest = nearest.or(Some(why));
            }
        }
        let source = top_level_source_path(file);
        let is_the_source = source == file.path;
        let of_source = by_source.entry(source).or_insert(FilesOfSource {
            is_the_source,
            all_stayed: true,
        });
        of_source.all_stayed &= nearest.is_some();
        if let Some(why) = nearest {
            behind.files += 1;
            behind.add(why, file.size);
        }
    }
    let outermost = |path: &Path| !path.ancestors().skip(1).any(|above| left.contains_key(above));
    for source in sources {
        match by_source.get(source) {
            Some(files) if !files.all_stayed => {
                behind.top_level.folders_kept += usize::from(kept.contains(source.as_path()));
            }
            Some(files) if files.is_the_source => behind.top_level.files += 1,
            Some(_) => behind.top_level.folders += 1,
            // Not in the scan at all: a pipe, a socket, or a device, else a link the mount calls a folder.
            None => match left.get(source) {
                Some(why) if why.reason() == Some(SkipReason::NoContent) => behind.top_level.files += 1,
                Some(_) => behind.top_level.folders += 1,
                None => {}
            },
        }
    }
    for (path, &why) in left {
        if !holding_files.contains(path.as_path()) && outermost(path) {
            behind.add(why, 0);
        }
    }
    behind
}

/// The one reason every item in `kept` stayed for, or `None` when there are several, or one has
/// none of its own.
pub(super) fn shared_reason(kept: impl IntoIterator<Item = NotLanded>) -> Option<SkipReason> {
    let mut kept = kept.into_iter();
    let first = kept.next()?;
    kept.all(|why| why == first).then(|| first.reason()).flatten()
}

/// What an engine did with ONE file it processed.
///
/// ❗ Every engine that resolves conflicts mid-flight owes this upward. A copy
/// decides per-file Skips inside `copy_single_item`, after the driver's
/// pre-flight skip pass has run, so returning "done" for both outcomes is what
/// let a refused item be counted as copied: the toast said "Copied 2 files."
/// having copied one, and `source_item_done` said `Done`.
///
/// ⚠️ It says what the POLICY decided, ❌ never what is on disk. A caller
/// authorizing a destructive act — a cross-FS move deciding whether to delete
/// an original — asks the LEDGER, which records what actually landed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum FileVerdict {
    /// The operation was carried out on it: bytes copied, entry unlinked.
    CarriedOut,
    /// Walked past untouched: a conflict resolved to Skip, a type-mismatch
    /// parent Skip, or a source that already IS its destination. Says why.
    Skipped(NotLanded),
}

/// A top-level source whose last file has just been processed, and the verdict
/// to report for it.
pub(super) struct FinishedSource {
    pub source_path: PathBuf,
    pub outcome: SourceItemOutcome,
    /// Why it landed nothing, when all of its files stayed for the same reason.
    pub reason: Option<SkipReason>,
}

/// Tracks per-source-item file counts and emits when all files for a source are done.
pub(super) struct SourceItemTracker {
    totals: HashMap<PathBuf, usize>,
    processed: HashMap<PathBuf, usize>,
    /// Sources at least one of whose files actually landed. A source missing
    /// here when its count completes had every file walked past.
    landed_something: HashSet<PathBuf>,
    /// Sources at least one of whose files failed, in an operation that went on.
    failed: HashSet<PathBuf>,
    /// Why the files so far of each source that landed nothing stayed: `Err` once two differ.
    reasons: HashMap<PathBuf, Result<NotLanded, ()>>,
    /// Running tally of the top-level sources that finished having landed
    /// nothing, for `WriteCompleteEvent::top_level_skipped`.
    skipped: TopLevelSkipped,
}

impl SourceItemTracker {
    pub(crate) fn new(files: &[FileInfo]) -> Self {
        Self {
            totals: build_source_file_counts(files),
            processed: HashMap::new(),
            landed_something: HashSet::new(),
            failed: HashSet::new(),
            reasons: HashMap::new(),
            skipped: TopLevelSkipped::default(),
        }
    }

    /// A folder in each of `sources` wouldn't open: the source it's in ends as failed, whatever becomes
    /// of its files.
    pub(crate) fn note_unreadable(&mut self, sources: &[PathBuf], unreadable: &[UnreadableFolder]) {
        for folder in unreadable {
            let holding = sources.iter().filter(|source| folder.path.starts_with(source));
            self.failed.extend(holding.cloned());
        }
    }

    /// The top-level sources that landed nothing, split by kind. Read after the
    /// per-file loop; a source only lands in it once its LAST file is in.
    ///
    /// ⚠️ Sources dropped before the tracker was built (a copy's bulk pre-known
    /// -conflict skip) are not in here — nothing ever calls `record` for them.
    /// Their caller adds them.
    pub(crate) fn skipped_top_level(&self) -> TopLevelSkipped {
        self.skipped
    }

    /// Records a processed file and what happened to it. Returns the source
    /// when all of its files are done.
    ///
    /// A source counts as `Done` if ANY of its files landed: the skip is
    /// per-file, so one refused child inside a folder doesn't make the whole
    /// folder a skip. Only a source that landed nothing reports `Skipped`. One failed child does make
    /// it `Failed`.
    pub(crate) fn record(&mut self, file_info: &FileInfo, verdict: FileVerdict) -> Option<FinishedSource> {
        let source_path = top_level_source_path(file_info);
        match verdict {
            FileVerdict::CarriedOut => {
                self.landed_something.insert(source_path.clone());
            }
            FileVerdict::Skipped(why) => {
                if why == NotLanded::FAILED {
                    self.failed.insert(source_path.clone());
                }
                let shared = self.reasons.entry(source_path.clone()).or_insert(Ok(why));
                if *shared != Ok(why) {
                    *shared = Err(());
                }
            }
        }
        let count = self.processed.entry(source_path.clone()).or_insert(0);
        *count += 1;
        if self.totals.get(&source_path) != Some(count) {
            return None;
        }
        let reason = self.reasons.remove(&source_path);
        let outcome = if self.landed_something.contains(&source_path) {
            SourceItemOutcome::Done
        } else {
            SourceItemOutcome::Skipped
        };
        if outcome == SourceItemOutcome::Skipped {
            // A source that IS the file it walked was a top-level FILE; one
            // whose path differs from the file's is the folder above it. No
            // stat needed, and it stays right for a source that has since
            // vanished.
            if source_path == file_info.path {
                self.skipped.files += 1;
            } else {
                self.skipped.folders += 1;
            }
        }
        let reason = match (outcome, reason) {
            (SourceItemOutcome::Skipped, Some(Ok(why))) => why.reason(),
            _ => None,
        };
        let outcome = match self.failed.contains(&source_path) {
            true => SourceItemOutcome::Failed,
            false => outcome,
        };
        Some(FinishedSource {
            source_path,
            outcome,
            reason,
        })
    }
}
