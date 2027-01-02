//! Finishes the files a stopped local move left in both places: compares each with its copy, and takes
//! the original when they're the same. What has to hold, and why: `crate::both_places`.
//!
//! The copy phase asks [`InBothPlaces::note`] before it stages a file, so none of these is copied a second
//! time, and the source sweep finishes each with what it calls before a delete anyway (`source_sweep.rs`).

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cmdr_fs::cloud_files::{DeviceFile, SystemFiles, read_on_device};
use cmdr_fs::disk as fs;
use cmdr_fs::file_identity::{Follow, Sameness};
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::staging::StagingTemp;
use cmdr_fs::volume::NodeIdentity;
use cmdr_operation_log::types::{EntryType, ItemOutcome};

use crate::both_places::{InBoth, sync_copy, sync_link};
use crate::brought_before::is_there_already;
use crate::comparing_progress::ComparingProgress;
use crate::endings::NotLanded;
use crate::in_flight_temps::{self, ItemKind};
use crate::mounted_dates::Settled;
use crate::one_file::on_this_computer;
use crate::removal::{Stamp, StillThe};
use crate::state::WriteOperationState;
use crate::validation::is_real_directory;

/// The read's window for each side.
const CHUNK: usize = 1024 * 1024;

/// The files this move found in both places, for its sweep.
// DEFAULT-OK: none met yet.
#[derive(Default)]
pub(super) struct InBothPlaces(RefCell<Vec<InBoth<PathBuf>>>);

impl InBothPlaces {
    /// Whether the stopped move this one takes the rest of brought the file `original`, headed for
    /// `place`, over already. Noted then.
    pub(super) fn note(&self, state: &WriteOperationState, original: &Path, place: &Path) -> bool {
        let Some(before) = state.placed.before.get() else {
            return false;
        };
        if !is_there_already(before, original, place) {
            return false;
        }
        let (Some(copy), Ok(metadata)) = (before.place_of(original, place), fs::symlink_metadata(original)) else {
            return true;
        };
        let link_to = metadata.is_symlink().then(|| fs::read_link(original).ok()).flatten();
        if metadata.is_file() || link_to.is_some() {
            self.0.borrow_mut().push(InBoth {
                original: original.to_path_buf(),
                copy: copy.to_path_buf(),
                // A link has no bytes to compare.
                size: if link_to.is_some() { 0 } else { metadata.len() },
                link_to,
            });
        }
        true
    }

    /// Takes the ones that are `source` or in it.
    pub(super) fn take_in(&self, source: &Path) -> Vec<InBoth<PathBuf>> {
        let mut met = self.0.borrow_mut();
        if met.is_empty() {
            return Vec::new();
        }
        let (these, others) = met.drain(..).partition(|pair| pair.original.starts_with(source));
        *met = others;
        these
    }

    /// Drops the ones that a folder left out whole, by `skipped`, keeps anyway.
    pub(super) fn without_kept_folders(self, skipped: &HashMap<PathBuf, NotLanded>) -> Self {
        let is_kept = |pair: &InBoth<PathBuf>| {
            let mut folders = pair.original.ancestors().skip(1);
            folders.any(|folder| skipped.contains_key(folder))
        };
        self.0.borrow_mut().retain(|pair| !is_kept(pair));
        self
    }

    /// How many are left, and their bytes.
    pub(super) fn totals(&self) -> (usize, u64) {
        let met = self.0.borrow();
        (met.len(), met.iter().map(|pair| pair.size).sum())
    }
}

/// How comparing one pair ended.
pub(super) enum Compared {
    /// They're the same: ❗ the original goes right now, or not at all.
    Same,
    KeepBoth,
    Stopped,
}

/// Compares `pair`, which is `source` or in it, whole.
pub(super) fn compare(
    state: &Arc<WriteOperationState>,
    source: &Path,
    pair: &InBoth<PathBuf>,
    progress: &ComparingProgress<'_>,
) -> Compared {
    if progress.stop_or_park_sync() {
        return Compared::Stopped;
    }
    let name = pair
        .original
        .file_name()
        .map(|name| name.to_string_lossy().into_owned());
    progress.begin(name, pair.size);
    let kept = match &pair.link_to {
        Some(leads_to) => check_link(state, source, pair, leads_to),
        None => check(state, source, pair, progress),
    };
    // A stop cuts a look or a read short, so its answer says nothing then, and the bar stays put.
    if state.work_stopped() {
        return Compared::Stopped;
    }
    progress.end(pair.size);
    match kept {
        Ok(()) => Compared::Same,
        Err(why) => {
            log::info!(
                target: "move",
                "in both places: {} stays, {why}",
                LogPrivate::file_path(&pair.original)
            );
            Compared::KeepBoth
        }
    }
}

/// Everything that has to hold, the slow parts first and the last look last. Says what doesn't.
fn check(
    state: &Arc<WriteOperationState>,
    source: &Path,
    pair: &InBoth<PathBuf>,
    progress: &ComparingProgress<'_>,
) -> Result<(), &'static str> {
    let InBoth {
        original, copy, size, ..
    } = pair;
    let look = |path: &Path| {
        if state.mounted_dates.settle(path) == Settled::Refused {
            return None;
        }
        let is_file = fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file());
        is_file.then(|| Stamp::of_local(path).ok()).flatten()
    };
    let (Some(before), Some(copy_before)) = (look(original), look(copy)) else {
        return Err("one of the two isn't a file that can be looked at");
    };
    if before.size() != Some(*size) || copy_before.size() != Some(*size) {
        return Err("one of the two changed");
    }
    if are_one_node(original, copy) {
        return Err("both names lead to one file");
    }
    // ❗ Only bytes that are on this device: a cloud provider would download the others.
    let same = read_on_device(&SystemFiles, original, |left| {
        read_on_device(&SystemFiles, copy, |right| {
            have_the_same_bytes(left, right, *size, &|| progress.stop_or_park_sync(), &|run| {
                progress.compared(run);
            })
        })
        .map_err(|_| io::Error::other("the copy"))
    });
    match same {
        Ok(true) => {}
        Ok(false) => return Err("the two differ"),
        Err(_) => return Err("one of the two couldn't be read on this device"),
    }
    if !crate::local_disk::wears_what_its_copy_does(original, copy, &|| state.work_stopped()) {
        return Err("the two wear different tags or attributes");
    }
    if let Err(e) = sync_copy(copy) {
        log::warn!(target: "write_durability", "in both places: couldn't sync a copy: {e}");
        return Err("its copy isn't proven durable");
    }
    if !are_two_files(state, original, copy) {
        return Err("nothing proves that the two aren't one file");
    }
    let (now, copy_now) = (look(original), look(copy));
    let is_still = |before: &Stamp, now: Option<Stamp>| now.is_some_and(|now| before.compare(&now) == StillThe::Same);
    if !is_still(&copy_before, copy_now) || !is_still(&before, now) || are_one_node(original, copy) {
        return Err("one of the two changed during the comparison");
    }
    is_where_it_was_picked(source, original)
}

/// Whether `copy` holds what `original` does. Anything that can't be read on this device says no.
pub(super) fn holds_the_bytes_of(copy: &Path, original: &Path) -> bool {
    let Ok(size) = fs::symlink_metadata(original).map(|metadata| metadata.len()) else {
        return false;
    };
    let same = read_on_device(&SystemFiles, original, |left| {
        read_on_device(&SystemFiles, copy, |right| {
            have_the_same_bytes(left, right, size, &|| false, &|_| {})
        })
        .map_err(|_| io::Error::other("the copy"))
    });
    same.unwrap_or(false)
}

/// [`check`] for two links, which lead to `leads_to`, both. ❌ Nothing here follows either of them: what's behind them
/// is no part of the move.
fn check_link(
    state: &Arc<WriteOperationState>,
    source: &Path,
    pair: &InBoth<PathBuf>,
    leads_to: &Path,
) -> Result<(), &'static str> {
    let InBoth { original, copy, .. } = pair;
    if let Err(e) = sync_link(copy) {
        log::warn!(target: "write_durability", "in both places: couldn't sync a link: {e}");
        return Err("its copy isn't proven durable");
    }
    let are_two = match on_this_computer(original, copy, Follow::NotLinks) {
        Sameness::Same => false,
        Sameness::Different => true,
        Sameness::Unknown => shows_a_scratch_file(state, original, copy) == Some(false),
    };
    if !are_two {
        return Err("nothing proves that the two aren't one link");
    }
    if !crate::local_disk::link_wears_what_its_copy_does(original, copy) {
        return Err("the two wear different tags or attributes");
    }
    is_where_it_was_picked(source, original)?;
    // The original's own look is the last one.
    match [copy, original].into_iter().all(|link| leads_there(link, leads_to)) {
        true => Ok(()),
        false => Err("one of the two leads elsewhere, or isn't a link any more"),
    }
}

/// Whether `link` is a link, and to `leads_to`.
pub(super) fn leads_there(link: &Path, leads_to: &Path) -> bool {
    fs::symlink_metadata(link).is_ok_and(|metadata| metadata.is_symlink())
        && fs::read_link(link).is_ok_and(|now| now == leads_to)
}

/// Whether `original` is still under `source` by folders alone. One of them may have turned into a link meanwhile, to
/// where the file was moved.
fn is_where_it_was_picked(source: &Path, original: &Path) -> Result<(), &'static str> {
    let mut folders = original
        .ancestors()
        .skip(1)
        .take_while(|folder| folder.starts_with(source));
    match folders.all(is_real_directory) {
        true => Ok(()),
        false => Err("it's behind a link to a folder"),
    }
}

/// Whether the two hold the same `size` bytes, asking `stops` before each window.
fn have_the_same_bytes(
    left: &mut dyn DeviceFile,
    right: &mut dyn DeviceFile,
    size: u64,
    stops: &dyn Fn() -> bool,
    on_bytes: &dyn Fn(u64),
) -> io::Result<bool> {
    if left.size()? != size || right.size()? != size {
        return Ok(false);
    }
    let (mut ours, mut theirs) = (Vec::with_capacity(CHUNK), Vec::with_capacity(CHUNK));
    let mut compared = 0;
    loop {
        if stops() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        ours.clear();
        theirs.clear();
        (&mut *left).take(CHUNK as u64).read_to_end(&mut ours)?;
        (&mut *right).take(CHUNK as u64).read_to_end(&mut theirs)?;
        if ours != theirs {
            return Ok(false);
        }
        if ours.is_empty() {
            return Ok(compared == size);
        }
        compared += ours.len() as u64;
        on_bytes(ours.len() as u64);
    }
}

/// Whether the two are known to be one node: one file, or two names of it (a hard link), where the copy
/// is no second copy either.
fn are_one_node(original: &Path, copy: &Path) -> bool {
    let node = |path: &Path| NodeIdentity::of_at(&fs::metadata(path).ok()?, path);
    matches!((node(original), node(copy)), (Some(a), Some(b)) if a == b)
}

/// Whether deleting the original leaves the copy: two files on this computer's own disks, or two folders,
/// asked right now by a scratch file where the disks can't say (a mounted share, a FUSE drive).
fn are_two_files(state: &Arc<WriteOperationState>, original: &Path, copy: &Path) -> bool {
    match on_this_computer(original, copy, Follow::Links) {
        Sameness::Same => false,
        Sameness::Different => true,
        Sameness::Unknown => shows_a_scratch_file(state, original, copy) == Some(false),
    }
}

/// Whether the original's folder shows a scratch file put beside the copy. `None` when nothing can tell.
fn shows_a_scratch_file(state: &Arc<WriteOperationState>, original: &Path, copy: &Path) -> Option<bool> {
    let scratch = StagingTemp::mint(copy, state.liveness_token());
    let record = in_flight_temps::track(state, ItemKind::Temp, scratch.path());
    let made = fs::create_new(scratch.path());
    let answer = made.is_ok().then(|| {
        // allowed-std-join: the local move's native paths
        let there = original.parent()?.join(scratch.path().file_name()?);
        match fs::symlink_metadata(there) {
            Ok(_) => Some(true),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Some(false),
            Err(_) => None,
        }
    });
    drop(made);
    if answer.is_none() || fs::remove_file(scratch.path()).is_ok() {
        in_flight_temps::retire(state, &record);
    }
    answer.flatten()
}

/// The row of a file whose original just went: moved to where its copy was already.
pub(super) fn journal_finished(state: &WriteOperationState, pair: &InBoth<PathBuf>) {
    let metadata = fs::symlink_metadata(&pair.copy).ok();
    let modified = metadata.as_ref().and_then(crate::journal::mtime_secs);
    crate::journal::record_local_leaf(
        state.scope(),
        EntryType::File,
        &pair.original,
        Some(&pair.copy),
        // A volume lists none for a link, and an undo asks it.
        i64::try_from(pair.size).ok().filter(|_| pair.link_to.is_none()),
        modified,
        modified,
        false,
        ItemOutcome::Done,
        crate::journal_landed::landed_node(state.scope(), &pair.copy, metadata.as_ref()),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use cmdr_fs::testing::TestDir;

    /// What tells two routes to one folder apart where file ids can't (a share mounted twice).
    #[test]
    fn a_scratch_file_shows_in_its_own_folder_alone() {
        let engine = crate::testing::TestOperations::new();
        let state = engine.new_state();
        let dir = TestDir::new("both-places-scratch");
        for folder in ["one", "two"] {
            fs::create_dir(dir.join(folder)).expect("mkdir");
        }
        let (one, two) = (dir.join("one/a.txt"), dir.join("two/a.txt"));

        assert_eq!(shows_a_scratch_file(&state, &one, &one), Some(true), "❗ one folder");
        assert_eq!(shows_a_scratch_file(&state, &one, &two), Some(false));
        assert_eq!(shows_a_scratch_file(&state, &one, &dir.join("gone/a.txt")), None);

        for folder in ["one", "two"] {
            let left = cmdr_fs::dir_read::read_dir(dir.join(folder)).expect("lists").count();
            assert_eq!(left, 0, "no scratch file stays");
        }
    }
}
