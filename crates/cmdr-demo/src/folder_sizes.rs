//! The demo's folder sizes: a fold over the in-memory volume
//! (`InMemoryVolume::subtree_totals`), answering every size question the app's
//! drive index answers, through the same seams. The listing engine asks it as
//! its `ListingIndex` (pane rows), the write engine as its `OperationIndex`
//! (dialog sizes and progress totals), and the `get_dir_stats*` commands read
//! it for the status bar and the `..` row.
//!
//! The volume holds every byte, so each answer is complete and never stale. Answers
//! are memoized per path; a change the volume reports drops only the changed
//! entry's subtree and its ancestors, so a copy recounts the folders it touched
//! and nothing else.

use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use cmdr_fs::app_path::{AppName, AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::entry::{FileEntry, ShownSizes};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::{DirectoryChange, HeldAt, InMemoryVolume, SubtreeTotals};
use cmdr_listing::host::ListingIndex;
use cmdr_listing::{IndexSizes, Listings};
use cmdr_operation_log::types::SearchCoverageReason;
use cmdr_operations::KnownSize;
use cmdr_operations::host::{BufferedLeaves, ExpectedTotals, OperationIndex};
use serde::Serialize;

use crate::events::EventSink;

/// The fold over one in-memory volume, memoized per path.
pub struct FolderSizes {
    volume: Arc<InMemoryVolume>,
    memo: Mutex<HashMap<AppPathBuf, Option<HeldAt>>>,
    /// How many changes the volume has reported: the search's rebuild trigger.
    changes: AtomicU64,
    /// The parents of the changes since the last `publish_moved`.
    moved: Mutex<BTreeSet<AppPathBuf>>,
}

impl FolderSizes {
    /// Sizes read off `volume`.
    pub fn new(volume: Arc<InMemoryVolume>) -> Self {
        Self {
            volume,
            memo: Mutex::new(HashMap::new()),
            changes: AtomicU64::new(0),
            moved: Mutex::new(BTreeSet::new()),
        }
    }

    /// How many changes the volume has reported so far. A host holding anything
    /// built from the tree (the search's arena) rebuilds when this moved.
    pub fn changes(&self) -> u64 {
        self.changes.load(Ordering::Acquire)
    }

    /// What the volume holds at each of `paths`, from the memo where it can,
    /// asking the volume once for the rest.
    pub fn held_at(&self, paths: &[AppPathBuf]) -> Vec<Option<HeldAt>> {
        let missing: Vec<AppPathBuf> = {
            let memo = self.memo.lock_ignore_poison();
            paths.iter().filter(|p| !memo.contains_key(*p)).cloned().collect()
        };
        // Asked with the memo unlocked: the fold reads the whole store.
        let answers = if missing.is_empty() {
            Vec::new()
        } else {
            self.volume.subtree_totals(&missing)
        };
        let mut memo = self.memo.lock_ignore_poison();
        memo.extend(missing.into_iter().zip(answers));
        paths.iter().map(|p| memo.get(p).copied().flatten()).collect()
    }

    /// [`Self::held_at`] for paths that arrive as text: `None` (held nowhere) for
    /// one that's no app path.
    fn held_at_each(&self, keys: &[Option<AppPathBuf>]) -> Vec<Option<HeldAt>> {
        let asked: Vec<AppPathBuf> = keys.iter().flatten().cloned().collect();
        let mut answers = self.held_at(&asked).into_iter();
        keys.iter()
            .map(|key| key.as_ref().and_then(|_| answers.next().flatten()))
            .collect()
    }

    /// The folder totals at `path`, or `None` when it's no folder.
    fn folder(&self, path: &AppPathBuf) -> Option<SubtreeTotals> {
        match self.held_at(std::slice::from_ref(path)).pop().flatten()? {
            HeldAt::Folder(totals) => Some(totals),
            HeldAt::Leaf { .. } => None,
        }
    }

    /// Forgets what `change` under `parent` can have moved: the changed entry's
    /// own subtree and every folder from `parent` up to the root. Called BEFORE
    /// the panes hear the change, so their enrich reads fresh totals (the app's
    /// composer feeds its index first for the same reason).
    ///
    /// The memo's keys are app paths, matched by the app path's own arithmetic.
    pub fn changed(&self, parent: &AppPath, change: &DirectoryChange) {
        self.changes.fetch_add(1, Ordering::AcqRel);
        let mut memo = self.memo.lock_ignore_poison();
        let mut forget_subtree = |root: &AppPath| memo.retain(|path, _| !path.starts_with(root));
        let child = |name: &str| {
            AppName::from_app_spelling(name)
                .ok()
                .and_then(|name| parent.join(name).ok())
        };
        let row = |text: &str| AppPath::from_listed_row(text).ok().map(Cow::into_owned);
        match change {
            DirectoryChange::Added(entry) | DirectoryChange::Modified(entry) => {
                if let Some(at) = row(&entry.path) {
                    forget_subtree(&at);
                }
            }
            DirectoryChange::Removed(name) => {
                if let Some(at) = child(name) {
                    forget_subtree(&at);
                }
            }
            DirectoryChange::Renamed { old_name, new_entry } => {
                if let Some(at) = child(old_name) {
                    forget_subtree(&at);
                }
                if let Some(at) = row(&new_entry.path) {
                    forget_subtree(&at);
                }
            }
            DirectoryChange::Replaced { .. } | DirectoryChange::FullRefresh => forget_subtree(parent),
        }
        // Every folder from `parent` up to the root.
        memo.retain(|path, _| !parent.starts_with(path));
    }

    /// The `get_dir_stats_batch` answer for `paths`: a folder's totals, `null`
    /// for anything else, as the app's index answers.
    pub fn dir_stats(&self, paths: &[String]) -> Vec<Option<DirStats>> {
        let keys: Vec<Option<AppPathBuf>> = paths.iter().map(|path| text_key(path)).collect();
        self.held_at_each(&keys)
            .into_iter()
            .zip(paths)
            .map(|(held, path)| match held? {
                HeldAt::Folder(totals) => Some(DirStats::of(path.clone(), totals)),
                HeldAt::Leaf { .. } => None,
            })
            .collect()
    }
}

impl FolderSizes {
    /// Notes that a change under `parent` moved sizes, for the next
    /// [`publish_moved`](Self::publish_moved). Answers `true` for the first
    /// note since the last publish: the caller schedules that publish then,
    /// so a burst of changes (a long delete's one per file) goes out as one
    /// event per pane, not one per change.
    pub fn note_moved(&self, parent: &AppPath) -> bool {
        let mut moved = self.moved.lock_ignore_poison();
        let first = moved.is_empty();
        moved.insert(parent.to_owned());
        first
    }

    /// Tells every pane at or above a noted change what the changes moved,
    /// the way the app's index-size worker does (`listing_index_sizes/`):
    /// each folder row on the way down to a change (none for the pane AT it,
    /// which heard the change itself) written into the listing cache first,
    /// then one `listing-index-sizes-changed` with them and the pane's own
    /// folder (the `..` row), so the rows, the status bar, and the `..` row
    /// move with no re-read. Call AFTER the panes heard the changes.
    pub fn publish_moved(&self, listings: &Listings, sink: &dyn EventSink, volume_id: &str) {
        let parents = std::mem::take(&mut *self.moved.lock_ignore_poison());
        if parents.is_empty() {
            return;
        }
        for open in listings.open_listing_paths(volume_id) {
            let mut touched = false;
            let mut rows = BTreeSet::new();
            for parent in &parents {
                let Some(below) = parent.strip_prefix(&open) else {
                    continue;
                };
                touched = true;
                if let Some(row) = below
                    .names()
                    .next()
                    .and_then(|first| AppName::from_app_spelling(first).ok())
                    .and_then(|first| open.join(first).ok())
                {
                    rows.insert(row);
                }
            }
            if !touched {
                continue;
            }
            let rows: Vec<AppPathBuf> = rows.into_iter().collect();
            let mut asked = vec![open.as_str().to_owned()];
            asked.extend(rows.iter().map(|row| row.as_str().to_owned()));
            let mut stats = self.dir_stats(&asked).into_iter();
            let current_dir = stats.next().flatten();
            // A row gone with the change (a deleted folder) reads `None`: the
            // pane dropped it already, so there's nothing to tell.
            let folders: Vec<FolderReading> = rows
                .iter()
                .zip(stats)
                .filter_map(|(path, stats)| {
                    Some(FolderReading {
                        path: path.as_str().to_owned(),
                        stats: Some(stats?),
                    })
                })
                .collect();
            let written: Vec<(String, IndexSizes)> = folders
                .iter()
                .filter_map(|f| Some((f.path.clone(), f.stats.as_ref()?.index_sizes())))
                .collect();
            // The panes at `open` on THIS volume.
            let on_volume = listings
                .listings_for_local_path(&open)
                .into_iter()
                .filter(|id| listings.location(id).is_some_and(|(at, _)| at == volume_id));
            for id in on_volume {
                // Into the cache BEFORE the event, so the status bar's re-read sees it.
                let _ = listings.update_index_sizes(&id, &written);
                let event = ListingIndexSizesChanged {
                    listing_id: id.as_str(),
                    full: false,
                    folders: &folders,
                    current_dir_changed: current_dir.is_some(),
                    current_dir: current_dir.as_ref(),
                };
                if let Ok(payload) = serde_json::to_value(&event) {
                    sink.emit(LISTING_INDEX_SIZES_CHANGED, payload);
                }
            }
        }
    }
}

/// The event the app's index-size worker sends (`listing_index_sizes/mod.rs`).
pub(crate) const LISTING_INDEX_SIZES_CHANGED: &str = "listing-index-sizes-changed";

/// `ListingIndexSizesChanged` as the app sends it; `folder_sizes_test.rs` pins
/// the keys against `bindings.ts`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ListingIndexSizesChanged<'a> {
    pub(crate) listing_id: &'a str,
    pub(crate) full: bool,
    pub(crate) folders: &'a [FolderReading],
    pub(crate) current_dir_changed: bool,
    pub(crate) current_dir: Option<&'a DirStats>,
}

/// One folder row's reading: the app's `FolderSizes` wire type.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FolderReading {
    pub(crate) path: String,
    pub(crate) stats: Option<DirStats>,
}

/// `DirStats` as the app's `get_dir_stats` sends it (`cmdr-index`'s type);
/// `folder_sizes_test.rs` pins the keys against `bindings.ts`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DirStats {
    path: String,
    recursive_size: u64,
    recursive_physical_size: u64,
    recursive_file_count: u64,
    recursive_dir_count: u64,
    recursive_has_symlinks: bool,
    /// Never: nothing indexes behind the store's back.
    recursive_size_pending: bool,
    /// Always: the store holds the whole subtree.
    recursive_size_complete: bool,
    /// Never: every change recounts its folders.
    recursive_size_stale: bool,
    /// What the folder's Size cell shows under each "Size display" setting; fixed
    /// at [`Self::of`], since a reading never changes after it.
    shown_size: ShownSizes,
}

impl DirStats {
    /// The same reading as a row's seven `recursive_*` fields.
    fn index_sizes(&self) -> IndexSizes {
        IndexSizes {
            recursive_size: Some(self.recursive_size),
            recursive_physical_size: Some(self.recursive_physical_size),
            recursive_file_count: Some(self.recursive_file_count),
            recursive_dir_count: Some(self.recursive_dir_count),
            recursive_has_symlinks: Some(self.recursive_has_symlinks),
            recursive_size_complete: Some(self.recursive_size_complete),
            recursive_size_stale: Some(self.recursive_size_stale),
        }
    }

    fn of(path: String, totals: SubtreeTotals) -> Self {
        Self {
            path,
            recursive_size: totals.size,
            recursive_physical_size: totals.physical_size,
            recursive_file_count: totals.files,
            recursive_dir_count: totals.dirs,
            recursive_has_symlinks: totals.has_symlinks,
            recursive_size_pending: false,
            recursive_size_complete: true,
            recursive_size_stale: false,
            shown_size: ShownSizes::of(Some(totals.size), Some(totals.physical_size)),
        }
    }
}

impl ListingIndex for FolderSizes {
    /// Writes the seven `recursive_*` fields on folders that aren't symlinks,
    /// and nothing else: the seam's contract.
    fn enrich(&self, _volume_id: &str, entries: &mut [FileEntry]) {
        let folders: Vec<usize> = (0..entries.len())
            .filter(|&i| entries[i].is_directory && !entries[i].is_symlink)
            .collect();
        if folders.is_empty() {
            return;
        }
        let keys: Vec<Option<AppPathBuf>> = folders.iter().map(|&i| text_key(&entries[i].path)).collect();
        for (i, held) in folders.into_iter().zip(self.held_at_each(&keys)) {
            let Some(HeldAt::Folder(totals)) = held else {
                continue;
            };
            let entry = &mut entries[i];
            entry.recursive_size = Some(totals.size);
            entry.recursive_physical_size = Some(totals.physical_size);
            entry.recursive_file_count = Some(totals.files);
            entry.recursive_dir_count = Some(totals.dirs);
            entry.recursive_has_symlinks = Some(totals.has_symlinks);
            entry.recursive_size_complete = Some(true);
            entry.recursive_size_stale = Some(false);
        }
    }

    /// Nothing to verify: the fold is the store.
    fn verify_directory(&self, _volume_id: &str, _path: &AppPath) {}
}

impl OperationIndex for FolderSizes {
    fn expected_totals(&self, sources: &[PathBuf]) -> Option<ExpectedTotals> {
        let mut sum = ExpectedTotals { files: 0, bytes: 0 };
        let keys: Vec<Option<AppPathBuf>> = sources.iter().map(|source| engine_key(source)).collect();
        for held in self.held_at_each(&keys) {
            match held? {
                HeldAt::Folder(totals) => {
                    sum.files += totals.files;
                    sum.bytes += totals.size;
                }
                HeldAt::Leaf { size } => {
                    sum.files += 1;
                    sum.bytes += size;
                }
            }
        }
        Some(sum)
    }

    fn recursive_size(&self, path: &Path) -> Option<KnownSize> {
        self.folder(&engine_key(path)?)
            .map(|totals| KnownSize::Exact { bytes: totals.size })
    }

    /// Downgraded: the fold counts, it keeps no leaf list a journal could
    /// search, and no drive index stands behind it.
    fn search_leaves(&self, _volume_id: &str, _abs_source: &Path, _cap: usize) -> BufferedLeaves {
        BufferedLeaves::downgraded(SearchCoverageReason::IndexAbsent)
    }
}

/// The memo key of a row's path, or of a path a command sent: app text, through
/// the listed-row door (the bridge's value for it, byte for byte; an empty or
/// climbing path is held nowhere).
fn text_key(text: &str) -> Option<AppPathBuf> {
    AppPath::from_listed_row(text).ok().map(Cow::into_owned)
}

/// The memo key of a path the write engine hands over in a `std::path` value
/// (`OperationIndex` still speaks `std::path`), which carries app text: the
/// demo's tree comes from JSON, so every name is UTF-8 and `to_str` loses nothing.
fn engine_key(path: &Path) -> Option<AppPathBuf> {
    text_key(path.to_str()?)
}
