//! What a cross-volume move knows of one top-level source that landed: the record its sweep
//! (`held_sweeps.rs`) and the question about undated originals (`undated_originals.rs`) both go by.
//! Apart from both, since the sweep asks the second.

use std::collections::HashSet;

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};

use super::super::super::journal::LandedFrom;
use super::super::super::ledger::WrittenFile;
use super::super::transfer_driver::SourceVerdict;
use super::source_ledger::CarriedSource;

/// One top-level source whose copy landed, with everything its sweep and the
/// steps after it need.
pub(super) struct HeldSource {
    pub(super) source: AppPathBuf,
    pub(super) is_dir: bool,
    /// What the copy carried, which is all the sweep may remove.
    pub(super) carried: CarriedSource,
    /// The merge's Skips under it, which stay.
    pub(super) skipped: HashSet<AppPathBuf>,
    /// Where it landed: the original's own name after an overwrite, a folder's
    /// destination root otherwise.
    pub(super) landed: AppPathBuf,
    /// The verdict its first `source_item_done` already gave.
    pub(super) verdict: SourceVerdict,
    /// The files and folders the copy created, for the journal.
    pub(super) created_files: Vec<WrittenFile<AppPathBuf>>,
    pub(super) created_dirs: Vec<AppPathBuf>,
    /// The originals of the files that landed under another name, for the journal.
    pub(super) landed_from: LandedFrom,
    /// The bytes a FILE source's copy wrote, for its journal row.
    pub(super) bytes: u64,
    /// When a FILE source was last modified, for its journal row.
    pub(super) source_modified: Option<u64>,
    /// Whether it replaced anything at the destination (move eligibility).
    pub(super) overwrote: bool,
    /// How many of its files are gone, once a sweep stopped halfway through it.
    pub(super) files_gone: usize,
}

impl HeldSource {
    /// The folders the copy made and put nothing in.
    pub(super) fn empty_folders(&self) -> HashSet<AppPathBuf> {
        let holding: HashSet<&AppPath> = (self.created_files.iter())
            .map(|file| file.path.as_app_path())
            .chain(self.created_dirs.iter().map(|folder| folder.as_app_path()))
            .filter_map(|landed| landed.parent())
            .collect();
        let empty = self
            .created_dirs
            .iter()
            .filter(|folder| !holding.contains(folder.as_app_path()));
        empty.cloned().collect()
    }
}
