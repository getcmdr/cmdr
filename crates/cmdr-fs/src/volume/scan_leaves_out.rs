//! What a copy scan's walk leaves out below its sources, and how many files the person's own
//! filter accounts for.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use super::{BatchScanResult, ScannedFile};
use crate::app_path::{AppPath, AppPathBuf};
use crate::copy_filter::CopyFilter;
use crate::ignore_poison::IgnorePoison;
use crate::name_filter::NameFilter;
use crate::os_junk_files::OsJunkFiles;

/// Which files a transfer leaves out of its walk: OS junk ([`OsJunkFiles`]) and, for a copy
/// alone, what "Only some files" doesn't take ([`CopyFilter`]). Two are equal when a walk under
/// either finds the same files, which is what lets an operation reuse its dialog's scan.
// DEFAULT-OK: nothing left out, which is what a walk does until somebody asks otherwise.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LeftOutFiles {
    /// What happens to OS junk files.
    pub os_junk: OsJunkFiles,
    /// Which files the copy takes.
    pub filter: CopyFilter,
}

impl From<OsJunkFiles> for LeftOutFiles {
    fn from(os_junk: OsJunkFiles) -> Self {
        Self {
            os_junk,
            filter: CopyFilter::default(),
        }
    }
}

impl LeftOutFiles {
    /// What a COPY leaves out. ❌ Never for a move, whose sweep takes the source's junk away.
    pub fn of_copy(os_junk: OsJunkFiles, only_files: &NameFilter) -> Self {
        Self {
            os_junk,
            filter: CopyFilter::of(only_files),
        }
    }

    /// Whether the transfer leaves out the LISTED entry `name`, for a walk that counts nothing.
    pub fn leaves_out_str(&self, name: &str, is_directory: bool) -> bool {
        self.os_junk.leaves_out_str(name, is_directory) || self.filter.leaves_out_str(name, is_directory)
    }

    /// [`Self::leaves_out_str`] for a name straight off this computer's disk.
    pub fn leaves_out(&self, name: &OsStr, is_directory: bool) -> bool {
        self.os_junk.leaves_out(name, is_directory) || self.filter.leaves_out(name, is_directory)
    }
}

/// [`LeftOutFiles`] as one scan's walk asks it, with how many files the filter left out, so the
/// scan's totals are what the transfer writes. A clone counts into the same tally, so a walk can
/// carry one into `spawn_blocking`.
// DEFAULT-OK: leaving nothing out is what a scan does until a transfer asks otherwise.
#[derive(Debug, Clone, Default)]
pub struct ScanLeavesOut {
    choice: LeftOutFiles,
    tally: Arc<FilterTally>,
}

/// What the person's filter left out so far.
// DEFAULT-OK: nothing yet, before the walk starts.
#[derive(Debug, Default)]
struct FilterTally {
    /// Every file, the `selected` ones included.
    files: AtomicUsize,
    selected: Mutex<Vec<AppPathBuf>>,
}

impl<C: Into<LeftOutFiles>> From<C> for ScanLeavesOut {
    fn from(choice: C) -> Self {
        Self {
            choice: choice.into(),
            tally: Arc::default(),
        }
    }
}

impl ScanLeavesOut {
    /// The choice behind the tally.
    pub fn choice(&self) -> &LeftOutFiles {
        &self.choice
    }

    /// Whether the walk leaves out the LISTED child `name`, tallying a file the filter leaves out.
    ///
    /// ❗ Ask once per child: the tally is what the dialog and the finished copy say. Junk is
    /// asked first, so a `.DS_Store` never counts as one of the person's files.
    pub fn leaves_out_str(&self, name: &str, is_directory: bool) -> bool {
        self.choice.os_junk.leaves_out_str(name, is_directory)
            || self.tallied(self.choice.filter.leaves_out_str(name, is_directory))
    }

    /// [`Self::leaves_out_str`] for a name straight off this computer's disk.
    pub fn leaves_out(&self, name: &OsStr, is_directory: bool) -> bool {
        self.choice.os_junk.leaves_out(name, is_directory)
            || self.tallied(self.choice.filter.leaves_out(name, is_directory))
    }

    /// The same choices with a tally of its own, for a second pass over entries the first one
    /// has tallied.
    pub fn untallied(&self) -> Self {
        self.choice.clone().into()
    }

    /// Whether the filter leaves out `source`, one of the scan's own top-level items that isn't a
    /// folder (a symlink isn't one, wherever it leads), tallying it. Unlike OS junk, which only
    /// goes missing below a source. ❗ Once per source, as for a listed child.
    pub fn leaves_out_selected(&self, source: &AppPath) -> bool {
        let leaves_out = self.choice.filter.leaves_out_item(source);
        if self.tallied(leaves_out) {
            self.tally.selected.lock_ignore_poison().push(source.to_owned());
        }
        leaves_out
    }

    /// Takes the files the filter leaves out of a backend's finished batch: it walks every source
    /// it's given, and only its answer says which of them are files.
    pub fn take_out_selected(&self, batch: &mut BatchScanResult) {
        if self.choice.filter.takes_everything() {
            return;
        }
        let aggregate = &mut batch.aggregate;
        let mut taken_out: HashMap<ScannedFile, usize> = HashMap::new();
        batch.per_path.retain(|(source, scan)| {
            if scan.top_level_is_directory || !self.leaves_out_selected(source) {
                return true;
            }
            aggregate.file_count = aggregate.file_count.saturating_sub(scan.file_count);
            aggregate.dir_count = aggregate.dir_count.saturating_sub(scan.dir_count);
            aggregate.total_bytes = aggregate.total_bytes.saturating_sub(scan.total_bytes);
            aggregate.dedup_bytes = aggregate.dedup_bytes.saturating_sub(scan.dedup_bytes);
            let file = ScannedFile {
                size: scan.total_bytes,
                modified_at: scan.top_level_modified_at,
            };
            *taken_out.entry(file).or_default() += 1;
            false
        });
        let Some(files) = &mut batch.files else { return };
        files.retain(|file| match taken_out.get_mut(file) {
            Some(left) if *left > 0 => {
                *left -= 1;
                false
            }
            _ => true,
        });
        // One the list spells differently: a list that names too much is no list.
        if taken_out.values().any(|left| *left > 0) {
            batch.files = None;
        }
    }

    /// How many files the filter left out so far, selected ones included.
    pub fn left_out_by_filter(&self) -> usize {
        self.tally.files.load(Ordering::Relaxed)
    }

    /// The selected files the filter left out so far.
    pub fn selected_left_out(&self) -> Vec<AppPathBuf> {
        self.tally.selected.lock_ignore_poison().clone()
    }

    fn tallied(&self, left_out: bool) -> bool {
        if left_out {
            self.tally.files.fetch_add(1, Ordering::Relaxed);
        }
        left_out
    }
}
