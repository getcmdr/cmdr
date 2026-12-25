//! What one operation met that no path reaches, for its completion to name
//! (`types/out_of_reach.rs`), and the question a landing asks before it takes a free name: does the
//! folder list it for such an item?
//!
//! The starts refuse such an item when it's picked itself (`twin_names.rs`). Deeper down it's one
//! item of many: it stays where it is, the rest goes on, and the person hears which one and why.
//! `DETAILS.md` § "Two files under one listed name".

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::{Volume, VolumeError};

use super::local_disk::ListedNames;
use super::types::{OutOfReach, OutOfReachItem, OutOfReachItems, SkipCause, WriteOperationError};

/// How many items the completion names per reason; the rest are counted.
const NAMED: usize = 3;
/// How many items one operation tells apart. Past it an item met twice counts twice.
const REMEMBERED: usize = 10_000;

/// The items one operation couldn't reach. Lives on the op state
/// (`WriteOperationState::out_of_reach`).
// DEFAULT-OK: a fresh operation has met none.
#[derive(Debug, Default)]
pub(crate) struct UnreachedItems {
    unreached: Mutex<Met>,
    names_taken: Mutex<Met>,
    /// How many of the operation's skipped files these are ([`OutOfReach::skipped_files`]).
    skipped_files: AtomicUsize,
    /// How many of `unreached` are among them already: a synchronize run's steps complete one by
    /// one over one of these.
    unreached_skipped: AtomicUsize,
    /// Per destination folder the operation landed a non-ASCII name in, what it listed when first
    /// asked: `None` where a listing can't mislead.
    listed: Mutex<HashMap<PathBuf, Option<Arc<ListedNames>>>>,
}

// DEFAULT-OK: nothing met yet.
#[derive(Debug, Default)]
struct Met {
    named: Vec<OutOfReachItem>,
    count: u32,
    /// How often each source path was met in ONE pass over its folder: a retry or a move's sweep
    /// lists the folder again, which is no second item.
    per_path: HashMap<String, u32>,
}

impl Met {
    /// Whether this told us of an item that hadn't been met before.
    fn note(&mut self, source: &str, items: u32, folder: &str) -> bool {
        let before = self.per_path.get(source).copied().unwrap_or(0);
        if items <= before {
            return false;
        }
        if before > 0 || self.per_path.len() < REMEMBERED {
            self.per_path.insert(source.to_string(), items);
        }
        self.count += items - before;
        if self.named.len() < NAMED {
            self.named.push(OutOfReachItem {
                name: last_name(source).to_string(),
                folder_name: last_name(folder).to_string(),
            });
        }
        true
    }

    fn report(&self) -> Option<OutOfReachItems> {
        (self.count > 0).then(|| OutOfReachItems {
            item_count: self.count,
            named: self.named.clone(),
        })
    }
}

/// The last name of an app-spelled path text, or the whole of a root's.
fn last_name(path: &str) -> &str {
    let path = path.trim_end_matches('/');
    path.rsplit('/').next().unwrap_or(path)
}

fn folder_text(path: &str) -> &str {
    path.trim_end_matches('/')
        .rsplit_once('/')
        .map_or(path, |(folder, _)| folder)
}

impl UnreachedItems {
    /// Whether `dir` lists an item that looks like `name` while a lookup of `name` finds nothing, so
    /// a write there would stand a second one beside it. Asked before landing in a folder that may
    /// hold more than this operation put there. Blocking: one `statfs`, and a listing where names
    /// can mislead, per folder; nothing at all for an ASCII name.
    ///
    /// # Errors
    ///
    /// The folder couldn't be read, or the name not looked up: ❌ never "it's free" then.
    pub(crate) fn holds_name(&self, dir: &Path, name: &OsStr) -> std::io::Result<bool> {
        let Some(name) = name.to_str().filter(|name| !name.is_ascii()) else {
            return Ok(false);
        };
        let known = self.listed.lock_ignore_poison().get(dir).cloned();
        let listed = match known {
            Some(listed) => listed,
            None => {
                let listed = super::local_disk::listed_names(dir)?.map(Arc::new);
                let mut folders = self.listed.lock_ignore_poison();
                folders.insert(dir.to_path_buf(), listed.clone());
                listed
            }
        };
        if !listed.is_some_and(|listed| listed.holds_look_alike(name)) {
            return Ok(false);
        }
        // allowed-std-join: the local disk's own folder and a name that lands in it
        match cmdr_fs::disk::symlink_metadata(dir.join(name)) {
            Ok(_) => return Ok(false),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        // The folder as it is now: the operation itself may have moved that item away.
        super::local_disk::holds_out_of_reach(dir, name)
    }
}

impl super::state::WriteOperationState {
    /// Notes the item (or `items` of them, under one name) at `source` that no path reaches, as one
    /// pass over its folder met it: it stays where it is.
    pub(crate) fn note_unreached(&self, source: String, items: u32) {
        let folder = folder_text(&source).to_string();
        if !self
            .out_of_reach
            .unreached
            .lock_ignore_poison()
            .note(&source, items, &folder)
        {
            return;
        }
        log::info!(
            target: "out_of_reach",
            "leaving {} where it is: its folder lists it, and no path reaches it",
            LogPrivate::path(&source)
        );
        self.skips.record(source, SkipCause::OutOfReach);
    }

    /// Notes that the item at `source` isn't brought into `folder`, which lists its name for an
    /// item no path reaches.
    pub(crate) fn note_name_taken_out_of_reach(&self, source: String, folder: &str) {
        if !self
            .out_of_reach
            .names_taken
            .lock_ignore_poison()
            .note(&source, 1, folder)
        {
            return;
        }
        log::info!(
            target: "out_of_reach",
            "not bringing {}: {} lists that name for an item no path reaches",
            LogPrivate::path(&source),
            LogPrivate::dir_path(folder)
        );
        self.skips.record(source, SkipCause::NameTakenOutOfReach);
    }

    /// Notes that `files` of what the operation counts as skipped are here, so no wording says they
    /// were at the destination already.
    pub(crate) fn note_out_of_reach_skips(&self, files: usize) {
        self.out_of_reach.skipped_files.fetch_add(files, Ordering::Relaxed);
    }

    /// Counts `source`, a file skipped with a folder, when that folder is one whose name an item no
    /// path reaches had taken.
    pub(crate) fn count_if_left_out(&self, source: &Path) {
        let left_out = {
            let names_taken = self.out_of_reach.names_taken.lock_ignore_poison();
            !names_taken.per_path.is_empty()
                && (source.ancestors().skip(1)).any(|folder| {
                    names_taken
                        .per_path
                        .contains_key(&super::wire_paths::engine_text(folder))
                })
        };
        if left_out {
            self.note_out_of_reach_skips(1);
        }
    }

    /// Counts what a move between drives left over a taken name, in the unit its completion counts
    /// skips by (`scan_source_tracker.rs::count_left_behind`): each of the scanned `files` in it,
    /// and one for a folder holding none.
    pub(crate) fn count_files_left_out<'f>(&self, files: impl Iterator<Item = &'f Path>) {
        let names_taken = self.out_of_reach.names_taken.lock_ignore_poison();
        if names_taken.per_path.is_empty() {
            return;
        }
        let mut holding_files = std::collections::HashSet::new();
        let mut left_out = 0;
        for file in files {
            let taken = (file.ancestors())
                .map(super::wire_paths::engine_text)
                .find(|above| names_taken.per_path.contains_key(above));
            if let Some(taken) = taken {
                holding_files.insert(taken);
                left_out += 1;
            }
        }
        let empty = names_taken.per_path.len() - holding_files.len();
        self.note_out_of_reach_skips(left_out + empty);
    }

    /// [`Self::note_out_of_reach_skips`] for `items` met as unreached.
    pub(crate) fn note_unreached_skips(&self, items: usize) {
        self.out_of_reach.unreached_skipped.fetch_add(items, Ordering::Relaxed);
        self.note_out_of_reach_skips(items);
    }

    /// The items met as unreached that no completion has counted yet, for one that adds them to its
    /// skipped files.
    pub(crate) fn unreached_as_skipped(&self) -> usize {
        let counted = self.out_of_reach.unreached_skipped.load(Ordering::Relaxed);
        let uncounted = self.unreached_count().saturating_sub(counted);
        self.note_unreached_skips(uncounted);
        uncounted
    }

    /// How many items the operation has met so far that no path reaches.
    pub(crate) fn unreached_count(&self) -> usize {
        self.out_of_reach.unreached.lock_ignore_poison().count as usize
    }

    /// Whether an item no path reaches stays somewhere under `folder`, so the folder stays too.
    pub(crate) fn stays_unreached_under(&self, folder: &str) -> bool {
        let under = format!("{}/", folder.trim_end_matches('/'));
        let unreached = self.out_of_reach.unreached.lock_ignore_poison();
        unreached.per_path.keys().any(|item| item.starts_with(&under))
    }

    /// How many items it has left behind so far, for either reason.
    pub(crate) fn out_of_reach_count(&self) -> usize {
        self.unreached_count() + self.out_of_reach.names_taken.lock_ignore_poison().count as usize
    }

    /// The completion event's field, `None` when everything was in reach. `moved_folders`: the
    /// folders a MOVE was asked for, as text ([`super::wire_paths::engine_text`]'s spelling),
    /// empty for every other operation.
    pub(crate) fn out_of_reach(&self, moved_folders: impl IntoIterator<Item = String>) -> Option<OutOfReach> {
        let unreached = self.out_of_reach.unreached.lock_ignore_poison();
        let names_taken = self.out_of_reach.names_taken.lock_ignore_poison();
        if unreached.count == 0 && names_taken.count == 0 {
            return None;
        }
        let kept = |folder: &String| {
            let under = format!("{}/", folder.trim_end_matches('/'));
            (unreached.per_path.keys())
                .chain(names_taken.per_path.keys())
                .any(|source| source.starts_with(&under))
        };
        let folders_kept = moved_folders.into_iter().filter(kept).count();
        Some(OutOfReach {
            unreached: unreached.report(),
            names_taken: names_taken.report(),
            folders_kept: u32::try_from(folders_kept).unwrap_or(u32::MAX),
            skipped_files: self.out_of_reach.skipped_files.load(Ordering::Relaxed),
        })
    }
}

/// [`WriteOperationState::note_unreached`](super::state::WriteOperationState::note_unreached) for
/// what a walk over native paths left out, a path per listed row.
pub(crate) fn note_unreached_paths(state: &super::state::WriteOperationState, rows: &[PathBuf]) {
    let mut items: HashMap<&PathBuf, u32> = HashMap::new();
    for path in rows {
        let under_one_name = items.entry(path).or_default();
        *under_one_name += 1;
        state.note_unreached(super::wire_paths::engine_text(path), *under_one_name);
    }
}

/// [`cmdr_fs::listed_once::out_of_reach`] for an item on `volume` whose lookup just found nothing,
/// off the runtime's workers. Only a volume over a local path can list what no lookup finds.
///
/// # Errors
///
/// The folder didn't answer, or the check didn't finish: nothing then says what the item is.
pub(crate) async fn out_of_reach_on(
    state: &super::state::WriteOperationState,
    volume: &dyn Volume,
    path: &AppPath,
) -> std::io::Result<bool> {
    if volume.local_path().is_none() || path.wire().is_ascii() {
        return Ok(false);
    }
    let Ok(native) = super::wire_paths::start_native_on(volume, path) else {
        return Ok(false);
    };
    let runtime = state.scope().host().runtime();
    let asked = runtime.spawn_blocking(move || cmdr_fs::listed_once::out_of_reach(&native));
    asked
        .await
        .unwrap_or_else(|error| Err(std::io::Error::other(error.to_string())))
}

/// [`cmdr_fs::listed_once::still_repeated`] for `rows`, one folder's on `volume`, off the runtime's
/// workers. A check that couldn't run leaves them all.
pub(crate) async fn still_repeated_on(
    state: &super::state::WriteOperationState,
    volume: &dyn Volume,
    rows: Vec<AppPathBuf>,
) -> Vec<AppPathBuf> {
    let natives: Option<Vec<PathBuf>> = (rows.iter())
        .map(|row| super::wire_paths::start_native_on(volume, row).ok())
        .collect();
    let (Some(natives), false) = (natives, rows.is_empty()) else {
        return rows;
    };
    let again = move || {
        let names: Vec<OsString> = (natives.iter())
            .filter_map(|native| native.file_name().map(OsStr::to_os_string))
            .collect();
        match natives[0].parent() {
            Some(folder) => cmdr_fs::listed_once::still_repeated(folder, names),
            None => names,
        }
    };
    let Ok(mut confirmed) = state.scope().host().runtime().spawn_blocking(again).await else {
        return rows;
    };
    let mut rows = rows;
    rows.retain(|row| {
        let native = super::wire_paths::start_native_on(volume, row).ok();
        let name = native.as_deref().and_then(Path::file_name);
        let at = confirmed.iter().position(|left| Some(left.as_os_str()) == name);
        at.map(|at| confirmed.swap_remove(at)).is_some()
    });
    rows
}

/// What a start that couldn't read its picked `sources` on `volume` reports: the first of them that's
/// out of reach, by name, else `failure`. For a stop before anything was touched, which is what the
/// person reads.
pub(crate) async fn or_picked_out_of_reach(
    state: &super::state::WriteOperationState,
    volume: &dyn Volume,
    sources: &[AppPathBuf],
    failure: WriteOperationError,
) -> WriteOperationError {
    for source in sources.iter().filter(|source| !source.wire().is_ascii()) {
        if volume.local_path().is_some()
            && matches!(volume.entry_kind(source).await, Err(VolumeError::NotFound(_)))
            && matches!(out_of_reach_on(state, volume, source).await, Ok(true))
        {
            return WriteOperationError::ItemOutOfReach {
                path: super::transfer::volume::failed_path_text(source),
            };
        }
    }
    failure
}

/// The same for a preview's `failure`, which names the picked item its walk didn't find.
pub(crate) async fn or_missing_out_of_reach(
    host: &super::host::EngineHost,
    failure: WriteOperationError,
) -> WriteOperationError {
    let WriteOperationError::SourceNotFound { path } = failure else {
        return failure;
    };
    let missing = cmdr_fs::native_text::os_path(&path).to_path_buf();
    let asked = (host.runtime()).spawn_blocking(move || cmdr_fs::listed_once::out_of_reach(&missing));
    match asked.await {
        Ok(Ok(true)) => WriteOperationError::ItemOutOfReach { path },
        _ => WriteOperationError::SourceNotFound { path },
    }
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use crate::testing::TestOperations;

    #[test]
    fn it_names_the_first_few_and_counts_each_item_once() {
        let engine = TestOperations::new();
        let state = engine.new_state();
        assert_eq!(state.out_of_reach([]), None);
        for name in ["\u{e1}", "\u{e9}", "\u{ed}", "\u{f3}"] {
            state.note_unreached(format!("/share/old/{name}"), 1);
        }
        state.note_unreached("/share/old/\u{e1}".into(), 1);
        assert_eq!(state.unreached_count(), 4, "a second pass meets the same item");
        state.note_unreached("/share/old/\u{e1}".into(), 2);
        assert_eq!(state.unreached_count(), 5, "three rows under one name are two of them");

        let report = state.out_of_reach([]).expect("something stayed");
        let items = report.unreached.expect("of this kind");
        assert_eq!((items.item_count, items.named.len()), (5, 3));
        assert_eq!(
            (items.named[0].name.as_str(), items.named[0].folder_name.as_str()),
            ("\u{e1}", "old")
        );
        assert_eq!((report.names_taken, report.folders_kept), (None, 0));
        assert_eq!(state.skips.snapshot().total, 5);
    }

    #[test]
    fn it_counts_the_moved_folders_something_stayed_in() {
        let engine = TestOperations::new();
        let state = engine.new_state();
        state.note_unreached("/share/letters/old/\u{e1}".into(), 1);
        state.note_name_taken_out_of_reach("/share/photos/\u{e9}".into(), "/out/photos");
        let folders = ["/share/letters", "/share/photos", "/share/photo", "/share/else"];
        let report = state.out_of_reach(folders.map(String::from)).expect("something stayed");
        assert_eq!(report.folders_kept, 2);
        assert_eq!(report.names_taken.expect("one").named[0].folder_name, "photos");
    }
}
