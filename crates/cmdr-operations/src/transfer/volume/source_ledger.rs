//! What a move carried out of one top-level source: which files, how each looked, and which folders
//! its walk listed. The source sweep (`source_sweep.rs`) deletes exactly that, ❌ never the tree. A
//! copy's merge walk records it as it lists (`merge.rs`); a move into a zip stamps its sources up
//! front ([`stamp_source`]).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::listed_name::listed_path;
use super::transfer_error::{AtPath, PathedVolumeError};
use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::os_junk_files::OsJunkFiles;
use cmdr_fs::volume::{EntryKind, Volume};

/// What a source entry looked like to the move: its size, its mtime, and its
/// inode where the backend has one. Compared field by field, so a field a backend
/// never reports (an MTP device with no mtime, every non-local inode) drops out
/// of the comparison rather than failing it.
///
/// An mtime is sound here though the in-flight ledgers refuse one
/// (`../DETAILS.md` § "What the in-flight ledgers record"): both reads ask the
/// SAME backend about the SAME file the same way, so a coarse clock truncates
/// both alike and can't invent a change. What it can hide is a same-size save
/// inside one tick (the listing's clock is whole seconds); a local source's
/// inode covers the save-by-rename case.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SourceStamp {
    size: Option<u64>,
    modified_at: Option<u64>,
    inode: Option<u64>,
}

impl SourceStamp {
    pub(super) fn of(entry: &FileEntry) -> Self {
        Self {
            size: entry.size,
            modified_at: entry.modified_at,
            inode: entry.inode,
        }
    }
}

/// What one top-level source's copy walk carried: the source files it copied
/// (with their stamps) and the source folders it listed.
// DEFAULT-OK: an empty ledger is a walk that has carried nothing yet, and a sweep
// over it removes nothing.
#[derive(Default)]
pub(crate) struct SourceLedger {
    /// Keyed by app path, compared as text: on Windows a `std::path` key reads
    /// a POSIX server's `a\b` as the file `b` in a folder `a`, and would vouch
    /// for that other file.
    pub(super) files: HashMap<AppPathBuf, SourceStamp>,
    pub(super) walked_dirs: HashSet<AppPathBuf>,
    /// What the walk left out (`WriteOperationState::os_junk`): a folder that
    /// holds nothing else once its carried files are gone goes WITH them.
    pub(super) os_junk: OsJunkFiles,
}

impl SourceLedger {
    /// An empty ledger for a walk that leaves out `os_junk`.
    pub(crate) fn leaving_out(os_junk: OsJunkFiles) -> Self {
        Self {
            os_junk,
            ..Self::default()
        }
    }

    pub(super) fn record_walked_dir(&mut self, dir: AppPathBuf) {
        self.walked_dirs.insert(dir);
    }

    pub(super) fn record_carried_file(&mut self, file: AppPathBuf, stamp: SourceStamp) {
        self.files.insert(file, stamp);
    }

    /// Takes back a file the walk recorded as carried but never landed.
    pub(super) fn forget_carried_file(&mut self, file: &AppPath) {
        self.files.remove(file);
    }

    /// Whether the move carried this path, as a file or as a folder it walked.
    pub(super) fn carried(&self, path: &AppPath) -> bool {
        self.files.contains_key(path) || self.walked_dirs.contains(path)
    }
}

/// What a move carried out of one top-level source, for the sweep that removes
/// it once the destination is safe.
pub(crate) enum CarriedSource {
    /// A file, with its stamp from before its bytes were read. `None` when that
    /// stat failed, which proves nothing, so the sweep keeps the file.
    File(Option<SourceStamp>),
    /// A folder, with the ledger of what its walk listed and carried.
    Folder(SourceLedger),
}

/// Stamps one top-level source BEFORE a move reads it, for a caller whose copy
/// doesn't run through the merge walk (which records its own ledger as it
/// lists): an into-zip move reads its sources straight off the disk or through a
/// scratch pull. A folder is walked the way the sweep will list it, one
/// `list_directory` per folder.
///
/// Anything that turns up between this walk and the read goes into the move but
/// not into the ledger, so it stays in the source too: a duplicate, never a
/// loss.
pub(crate) async fn stamp_source(
    volume: &Arc<dyn Volume>,
    source: &AppPath,
) -> Result<CarriedSource, PathedVolumeError> {
    // Every folder below it is walked typed, each child as its own listing row names it.
    if volume.entry_kind(source).await.at_source(source)? != EntryKind::Directory {
        return Ok(CarriedSource::File(stamp_file(volume, source).await));
    }
    let mut ledger = SourceLedger::default();
    let mut pending: Vec<AppPathBuf> = vec![source.to_owned()];
    while let Some(dir) = pending.pop() {
        for entry in volume.list_directory_as_source(&dir).await.at_source(&*dir)? {
            let path = listed_path(&entry).at_source(&*dir)?.into_owned();
            match kind_of(volume, &entry, &path).await? {
                EntryKind::Directory => pending.push(path),
                EntryKind::File => ledger.record_carried_file(path, SourceStamp::of(&entry)),
                // A link is never walked through (it could loop, and a move
                // carries a link as itself); unrecorded, it stays in the source.
                EntryKind::Symlink => {}
            }
        }
        ledger.record_walked_dir(dir);
    }
    Ok(CarriedSource::Folder(ledger))
}

/// The stamp of one top-level source FILE, read right before its copy so a save
/// during the copy counts as a change too. `None` when the stat fails.
pub(super) async fn stamp_file(volume: &Arc<dyn Volume>, file: &AppPath) -> Option<SourceStamp> {
    volume
        .get_metadata(file)
        .await
        .ok()
        .map(|entry| SourceStamp::of(&entry))
}

/// What a listed entry is. A plain file is taken at the listing's word; anything
/// that might be a directory or a link asks `Volume::entry_kind`, because on some
/// backends a listing's `is_directory` is true for a link to a folder
/// (`../DETAILS.md` § "Symlinks are opaque to a move").
pub(super) async fn kind_of(
    volume: &Arc<dyn Volume>,
    entry: &FileEntry,
    path: &AppPath,
) -> Result<EntryKind, PathedVolumeError> {
    if entry.is_directory || entry.is_symlink {
        volume.entry_kind(path).await.at_source(path)
    } else {
        Ok(EntryKind::File)
    }
}
