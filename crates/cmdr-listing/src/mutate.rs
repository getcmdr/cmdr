//! Patching one open listing in place: insert, remove, and update an entry at
//! its sorted position, apply what the deferred passes read (Finder tags,
//! packages macOS reports), and carry both across a re-stat.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use cmdr_fs::app_path::{AppNameBuf, AppPathBuf};
use cmdr_fs::ignore_poison::RwLockIgnorePoison;

use cmdr_collation::NameCollator;

use crate::Inner;
use crate::cached_listing::CachedListing;
use crate::diff::{DiffChange, PaneRows};
use crate::diff_emitter::Publish;
use crate::host::ScratchVisibility;
use crate::listing_id::ListingId;
use crate::look_alike::{Incoming, LookAlike};
use crate::patch_log::Observed;
use crate::read_generation::ReadGeneration;
use crate::sorting::{entry_comparator, sort_key_changed};
use cmdr_fs::entry::{FileEntry, TagRef};
use cmdr_fs::volume::UnicodeForms;

/// A watcher's native child path as the text a row carries for it: the OS path's text, each
/// name spelled losslessly (`AppPathBuf::from_native_row`, the local reader's own spelling), so
/// a name that isn't Unicode text matches its row, ❌ never by a lossy look-alike that names a
/// sibling's row. A path no row can spell (a `..`) keeps its lossy text, which matches none.
pub(crate) fn row_text_of(path: &Path) -> String {
    AppPathBuf::from_native_row(path)
        .map_or_else(|_| path.to_string_lossy().into_owned(), |row| row.wire().into_owned())
}

/// One listing under the cache write lock a batch patch holds, with what its row writes need
/// (resolved before the lock: each asks the host).
struct Locked<'l, 'p> {
    listing: &'l mut CachedListing,
    publish: &'l Publish<'p>,
    listing_id: &'l ListingId,
    collator: &'l Arc<NameCollator>,
    visibility: ScratchVisibility,
}

/// How one patch went.
enum Patched<T> {
    /// It changed a row.
    Row(T),
    /// Nothing to do: no such listing or row, or a newer patch already wrote the name.
    Nothing,
    /// A row looks like the patch's file and nothing proves it's the same one
    /// (`look_alike.rs`), so only the folder itself can say: read it again.
    Unsure,
}

/// `entry`, under the name `row` already has for the same file, with what the deferred passes
/// learned about the row (`carry_deferred`). The row keeps the folder read's spelling: it's the
/// one the volume lists.
fn as_spelled_by(row: &FileEntry, entry: FileEntry) -> FileEntry {
    let mut entry = FileEntry {
        name: row.name.clone(),
        path: row.path.clone(),
        ..entry
    };
    carry_deferred(row, &mut entry);
    entry
}

/// Restores onto `entry`, a re-stat of `cached`, what only the deferred passes read. The why:
/// `Inner::carry_forward_deferred`.
fn carry_deferred(cached: &FileEntry, entry: &mut FileEntry) {
    if entry.tags.is_empty() && !cached.tags.is_empty() {
        entry.tags = cached.tags.clone();
    }
    if cached.is_package && !entry.is_package && cached.listed_name() == entry.listed_name() {
        entry.set_package(true);
    }
}

/// Whether a check that started at `since` must leave `name` alone, since a newer patch wrote
/// it. One that wrote its other Unicode form is the same file on a volume with one name for
/// both, another file on one with two, and otherwise a question for the folder.
fn overtaken<T>(listing: &CachedListing, name: &str, since: Option<ReadGeneration>) -> Option<Patched<T>> {
    let since = since?;
    if listing.patch_log.patched_since(name, since) {
        return Some(Patched::Nothing);
    }
    if !listing.patch_log.look_alike_patched_since(name, since) {
        return None;
    }
    match listing.unicode_forms() {
        UnicodeForms::OneName => Some(Patched::Nothing),
        UnicodeForms::TwoNames => None,
        UnicodeForms::FoundByEither | UnicodeForms::CantTell => Some(Patched::Unsure),
    }
}

impl Inner {
    /// [`Self::insert_entry_sorted_since`] for a patch: never skipped.
    pub(crate) fn insert_entry_sorted(self: &Arc<Self>, listing_id: &ListingId, entry: FileEntry) -> Option<PaneRows> {
        self.insert_entry_sorted_since(listing_id, entry, None)
    }

    /// [`Self::update_entry_sorted_since`] for a patch: never skipped.
    pub(crate) fn update_entry_sorted(
        self: &Arc<Self>,
        listing_id: &ListingId,
        new_entry: FileEntry,
    ) -> Option<PaneRows> {
        self.update_entry_sorted_since(listing_id, new_entry, None)
    }

    /// [`Self::remove_entry_by_name_since`] for a patch: never skipped.
    pub(crate) fn remove_entry_by_name(
        self: &Arc<Self>,
        listing_id: &ListingId,
        name: &str,
    ) -> Option<(PaneRows, FileEntry)> {
        self.remove_entry_by_name_since(listing_id, name, None)
    }

    /// What a patch changed, once its lock is gone: a folder that has to be read again to tell
    /// is on its way (`Self::reread_for_look_alike`).
    fn settled<T>(self: &Arc<Self>, listing_id: &ListingId, patched: Patched<T>) -> Option<T> {
        match patched {
            Patched::Row(row) => Some(row),
            Patched::Nothing => None,
            Patched::Unsure => {
                self.reread_for_look_alike(listing_id);
                None
            }
        }
    }

    /// Inserts a `FileEntry` into a cached listing at the correct sorted position.
    ///
    /// A row that holds the same file under another Unicode spelling takes the entry's facts
    /// instead, and keeps its own name (`look_alike.rs`).
    ///
    /// Uses `partition_point` with the listing's sort comparator to find the insertion index.
    /// Returns the row the pane shows it on (`after: None` when the pane doesn't show
    /// it), or `None` if the listing wasn't found or the entry already exists (checked
    /// by path).
    ///
    /// ❗ Every helper here reads the pane's rows off the map as it stood BEFORE its own
    /// patch, while that map is still standing: the patch drops it, and rebuilding it
    /// per patch would make a burst of adds rebuild it once per add.
    ///
    /// `since` is for a check after a re-read (`settle.rs`), which started at `since`:
    /// it skips the patch (`None`) when the name was patched at or after that, since
    /// that patch saw a newer disk. Every other caller goes through the plain name.
    pub(crate) fn insert_entry_sorted_since(
        self: &Arc<Self>,
        listing_id: &ListingId,
        entry: FileEntry,
        since: Option<ReadGeneration>,
    ) -> Option<PaneRows> {
        let patched = self.insert_entry(listing_id, entry, since);
        self.read_queued_tags(listing_id);
        self.settled(listing_id, patched)
    }

    fn insert_entry(
        &self,
        listing_id: &ListingId,
        entry: FileEntry,
        since: Option<ReadGeneration>,
    ) -> Patched<PaneRows> {
        // Both resolved before the lock: each asks the host.
        let visibility = self.scratch_visibility();
        let collator = self.collator();
        let mut cache = self.write_cache();
        let Some((listing, publish)) = cache.get_mut(listing_id) else {
            return Patched::Nothing;
        };
        if let Some(overtaken) = overtaken(listing, &entry.listed_name(), since) {
            return overtaken;
        }
        listing.reconcile_scratch(listing_id, visibility, &publish);
        listing.touch();

        // Don't insert if an entry with this path already exists. Asked BEFORE
        // `entries_mut` drops the path map, so the guard rides one when it's there.
        let is_held = listing.index_of_path(&entry.path.wire()).is_some();
        let look_alike = if is_held {
            LookAlike::None
        } else {
            listing.look_alike(&entry.listed_name(), Incoming::Present { node: entry.node_id })
        };
        if let LookAlike::SameFile(index) = look_alike {
            let entry = as_spelled_by(&listing.entries()[index], entry);
            listing.queue_row_tags(&entry.path.wire());
            let locked = Locked {
                listing,
                publish: &publish,
                listing_id,
                collator: &collator,
                visibility,
            };
            return Patched::Row(self.update_locked(locked, index, entry));
        }
        listing.note_patch(&entry.listed_name(), self.read_generation_now(), || {
            Observed::Present(Box::new(entry.clone()))
        });
        if is_held {
            return Patched::Nothing;
        }
        if look_alike == LookAlike::Unsure {
            return Patched::Unsure;
        }

        listing.queue_row_tags(&entry.path.wire());
        listing.admit_entry(&entry, visibility);
        let cmp = entry_comparator(Arc::clone(&collator), listing.effective());
        let pos = listing
            .entries()
            .partition_point(|existing| cmp(existing, &entry).is_lt());
        // The rows above `pos` are the same ones before and after the insert.
        let after = listing.shows(&entry).then(|| listing.pane_rows().rows_before(pos));
        listing.entries_mut().insert(pos, entry.clone());
        let rows = PaneRows { before: None, after };
        listing.publish_changes(
            &publish,
            listing_id,
            DiffChange::for_pane(entry, rows).into_iter().collect(),
        );
        Patched::Row(rows)
    }

    /// Removes every entry `paths` names, returning `(pane rows, entry)` for the ones
    /// the listing held, highest entry index first.
    ///
    /// **The batch form is the only by-path removal**, because its caller is always a
    /// batch: one coalesced watcher event carries up to 500 paths. Why that matters,
    /// and what removing them one at a time cost: `DETAILS.md` § "Entries by path".
    ///
    /// ❗ Rows are the PRE-removal pane's, which is the space a `directory-diff`
    /// removal speaks, and resolving plus removing under ONE write lock is what keeps
    /// them true — no other writer can move a row in between. Highest-first is the
    /// order that stops each removal shifting an entry a later one still points at.
    pub(crate) fn remove_entries_by_paths(
        self: &Arc<Self>,
        listing_id: &ListingId,
        paths: &[PathBuf],
    ) -> Vec<(PaneRows, FileEntry)> {
        let (removed, unsure) = self.remove_paths(listing_id, paths);
        if unsure {
            self.reread_for_look_alike(listing_id);
        }
        removed
    }

    /// [`Self::remove_entries_by_paths`]' body, plus whether a path named a file that only looks
    /// like a row's, which stays until the folder is read again.
    fn remove_paths(&self, listing_id: &ListingId, paths: &[PathBuf]) -> (Vec<(PaneRows, FileEntry)>, bool) {
        let visibility = self.scratch_visibility();
        let mut cache = self.write_cache();
        let Some((listing, publish)) = cache.get_mut(listing_id) else {
            return (Vec::new(), false);
        };
        listing.reconcile_scratch(listing_id, visibility, &publish);
        listing.touch();

        let path_strings: Vec<String> = paths.iter().map(|path| row_text_of(path)).collect();
        let mut found = listing.indices_of_paths(path_strings.iter().map(String::as_str));
        let mut unsure = false;
        for (path, found) in path_strings.iter().zip(&mut found).filter(|(_, found)| found.is_none()) {
            match last_name(path).map_or(LookAlike::None, |name| listing.look_alike(name, Incoming::Gone)) {
                LookAlike::SameFile(index) => *found = Some(index),
                LookAlike::Unsure => unsure = true,
                LookAlike::None => {}
            }
        }
        // Every path, held or not: a re-read in flight may have seen one this
        // listing never held, and its landing must check it again. A held one goes
        // by its row's own name and path. An unheld one goes by the watcher's, spelled
        // as a row spells it (a name that isn't Unicode text by its escape); one no row
        // can spell (a `..`) has its landing re-read instead.
        if listing.tracks_patches() {
            let noted: Vec<Option<(String, String)>> = paths
                .iter()
                .zip(&found)
                .map(|(path, index)| match index {
                    Some(index) => {
                        let row = &listing.entries()[*index];
                        Some((row.listed_name().into_owned(), row.path.wire().into_owned()))
                    }
                    None => {
                        let name = AppNameBuf::from_native_os(path.file_name()?).ok()?;
                        let row = AppPathBuf::from_native_row(path).ok()?;
                        Some((name.wire().into_owned(), row.wire().into_owned()))
                    }
                })
                .collect();
            let now = self.read_generation_now();
            for noted in noted {
                match noted {
                    Some((name, path)) => listing.note_patch(&name, now, || Observed::Gone { path: Some(path) }),
                    None => listing.patch_log.note_unnamed(now),
                }
            }
        }
        let mut doomed: Vec<usize> = found.into_iter().flatten().collect();
        // Highest first, and each row at most once: a repeated path in `paths` must
        // not take a second, innocent row down with it.
        doomed.sort_unstable_by(|a, b| b.cmp(a));
        doomed.dedup();
        // ❗ Return before `entries_mut`, which drops both maps. A watcher event whose
        // removals all landed in another listing must not cost this one its maps, and
        // an add-only event calls straight through here with an empty `paths`.
        if doomed.is_empty() {
            return (Vec::new(), unsure);
        }

        let rows: Vec<PaneRows> = {
            let pane = listing.pane_rows();
            doomed
                .iter()
                .map(|&index| PaneRows {
                    before: pane.row_of_entry(index),
                    after: None,
                })
                .collect()
        };
        let entries = listing.entries_mut();
        let removed: Vec<(PaneRows, FileEntry)> = rows
            .into_iter()
            .zip(doomed)
            .map(|(rows, index)| (rows, entries.remove(index)))
            .collect();
        for (_, entry) in &removed {
            listing.forget_entry(entry);
        }
        let changes = removed
            .iter()
            .filter_map(|(rows, entry)| DiffChange::for_pane(entry.clone(), *rows))
            .collect();
        listing.publish_changes(&publish, listing_id, changes);
        (removed, unsure)
    }

    /// Removes the entry whose filename equals `name` from a listing, returning the
    /// row the pane showed it on and the entry.
    ///
    /// A cached listing is exactly one directory, so entry names are unique, and
    /// matching by name (not full path) keeps the `Removed` patch independent of how
    /// the notifier spelled the parent. That matters for MTP: its entries carry the
    /// inner path (`/Documents/notes.txt`) while `notify_mutation` reports the parent
    /// at the `mtp://…` URL, so a full-path match would drop the removal. Local and
    /// SMB entries share the notifier's spelling, where name matching is equivalent.
    /// A row that is the same file under another Unicode spelling goes too
    /// (`look_alike.rs`).
    ///
    /// `since`: as on [`Self::insert_entry_sorted_since`].
    pub(crate) fn remove_entry_by_name_since(
        self: &Arc<Self>,
        listing_id: &ListingId,
        name: &str,
        since: Option<ReadGeneration>,
    ) -> Option<(PaneRows, FileEntry)> {
        let patched = self.remove_named(listing_id, name, since);
        self.settled(listing_id, patched)
    }

    fn remove_named(
        &self,
        listing_id: &ListingId,
        name: &str,
        since: Option<ReadGeneration>,
    ) -> Patched<(PaneRows, FileEntry)> {
        let visibility = self.scratch_visibility();
        let mut cache = self.write_cache();
        let Some((listing, publish)) = cache.get_mut(listing_id) else {
            return Patched::Nothing;
        };
        if let Some(overtaken) = overtaken(listing, name, since) {
            return overtaken;
        }
        listing.reconcile_scratch(listing_id, visibility, &publish);
        listing.touch();
        let found = listing
            .entries()
            .iter()
            .position(|e| last_name(&e.path.wire()) == Some(name));
        let (found, unsure) = match found {
            Some(index) => (Some(index), false),
            None => match listing.look_alike(name, Incoming::Gone) {
                LookAlike::SameFile(index) => (Some(index), false),
                look_alike => (None, look_alike == LookAlike::Unsure),
            },
        };
        // A held row is checked through its own path; an unheld name only by
        // trusting this patch, since the notifier's parent may be spelled
        // differently from the listing's (MTP).
        let row_path = found.map(|idx| listing.entries()[idx].path.wire().into_owned());
        listing.note_patch(name, self.read_generation_now(), || Observed::Gone { path: row_path });
        let Some(idx) = found else {
            return if unsure { Patched::Unsure } else { Patched::Nothing };
        };
        let rows = PaneRows {
            before: listing.pane_rows().row_of_entry(idx),
            after: None,
        };
        let entry = listing.entries_mut().remove(idx);
        listing.forget_entry(&entry);
        listing.publish_changes(
            &publish,
            listing_id,
            DiffChange::for_pane(entry.clone(), rows).into_iter().collect(),
        );
        Patched::Row((rows, entry))
    }

    /// Checks whether a cached listing contains an entry with the given path.
    pub(crate) fn has_entry(&self, listing_id: &ListingId, path: &str) -> bool {
        let cache = self.cache.read_ignore_poison();
        cache
            .get(listing_id)
            .is_some_and(|listing| listing.index_of_path(path).is_some())
    }

    /// Whether a cached listing holds a row that looks like `path`'s name in another Unicode
    /// spelling, the same file or not: whether a removal of it has anything to settle.
    pub(crate) fn has_look_alike(&self, listing_id: &ListingId, path: &str) -> bool {
        let cache = self.cache.read_ignore_poison();
        cache.get(listing_id).is_some_and(|listing| {
            last_name(path).is_some_and(|name| listing.look_alike(name, Incoming::Gone) != LookAlike::None)
        })
    }

    /// Updates an existing entry in the cached listing.
    ///
    /// The row may hold the same file under another Unicode spelling, which it keeps
    /// (`look_alike.rs`).
    ///
    /// If the entry's key under the listing's effective sort changed
    /// (`sort_key_changed`), removes the old entry and re-inserts at the correct
    /// sorted position. Otherwise updates in place.
    /// Returns the rows the pane showed it on before and shows it on after, or `None` if
    /// the listing or entry wasn't found. `since`: as on [`Self::insert_entry_sorted_since`].
    pub(crate) fn update_entry_sorted_since(
        self: &Arc<Self>,
        listing_id: &ListingId,
        new_entry: FileEntry,
        since: Option<ReadGeneration>,
    ) -> Option<PaneRows> {
        let patched = self.update_entry(listing_id, new_entry, since);
        self.read_queued_tags(listing_id);
        self.settled(listing_id, patched)
    }

    fn update_entry(
        &self,
        listing_id: &ListingId,
        new_entry: FileEntry,
        since: Option<ReadGeneration>,
    ) -> Patched<PaneRows> {
        // Both resolved before the lock: each asks the host.
        let visibility = self.scratch_visibility();
        let collator = self.collator();
        let mut cache = self.write_cache();
        let Some((listing, publish)) = cache.get_mut(listing_id) else {
            return Patched::Nothing;
        };
        if let Some(overtaken) = overtaken(listing, &new_entry.listed_name(), since) {
            return overtaken;
        }
        listing.reconcile_scratch(listing_id, visibility, &publish);
        listing.touch();
        let incoming = Incoming::Present {
            node: new_entry.node_id,
        };
        let exact = listing.index_of_path(&new_entry.path.wire());
        let (index, new_entry) = match exact {
            Some(index) => (index, new_entry),
            None => match listing.look_alike(&new_entry.listed_name(), incoming) {
                LookAlike::SameFile(index) => (index, as_spelled_by(&listing.entries()[index], new_entry)),
                look_alike => {
                    listing.note_patch(&new_entry.listed_name(), self.read_generation_now(), || {
                        Observed::Present(Box::new(new_entry.clone()))
                    });
                    return if look_alike == LookAlike::Unsure {
                        Patched::Unsure
                    } else {
                        Patched::Nothing
                    };
                }
            },
        };
        listing.queue_row_tags(&new_entry.path.wire());
        let locked = Locked {
            listing,
            publish: &publish,
            listing_id,
            collator: &collator,
            visibility,
        };
        Patched::Row(self.update_locked(locked, index, new_entry))
    }

    /// Writes `new_entry` over the row at entry index `idx`, under a cache write lock the caller
    /// holds (and has reconciled the scratch rows under), so a batch patches every row in ONE
    /// acquisition and no other write can land between reading a row and writing it back.
    ///
    /// ❗ The caller resolves `idx` before `entries_mut`, which drops the path map: after it, a
    /// lookup could only walk. A modify that finds no row never gets here, so it leaves both maps
    /// standing.
    fn update_locked(&self, locked: Locked<'_, '_>, idx: usize, new_entry: FileEntry) -> PaneRows {
        let Locked {
            listing,
            publish,
            listing_id,
            collator,
            visibility,
        } = locked;
        listing.note_patch(&new_entry.listed_name(), self.read_generation_now(), || {
            Observed::Present(Box::new(new_entry.clone()))
        });

        let sort = listing.effective();
        let cmp = entry_comparator(Arc::clone(collator), sort);
        let old = &listing.entries()[idx];
        let sort_relevant_changed = sort_key_changed(old, &new_entry, &sort);

        // Where the entry goes, and the pane's rows around it, both read off the
        // listing as it stands. Everything the old entry sorted below (itself too,
        // when it did) sits above the new position once the old one is out.
        let (new_pos, before, rows_above) = {
            let pane = listing.pane_rows();
            let before = pane.row_of_entry(idx);
            let (new_pos, rows_above) = if sort_relevant_changed {
                let below_new = listing
                    .entries()
                    .partition_point(|existing| cmp(existing, &new_entry).is_lt());
                let old_was_below = idx < below_new;
                (
                    below_new - usize::from(old_was_below),
                    pane.rows_before(below_new) - usize::from(old_was_below && before.is_some()),
                )
            } else {
                (idx, pane.rows_before(idx))
            };
            (new_pos, before, rows_above)
        };

        listing.admit_entry(&new_entry, visibility);
        let after = listing.shows(&new_entry).then_some(rows_above);
        let rows = PaneRows { before, after };
        let entries = listing.entries_mut();
        if sort_relevant_changed {
            entries.remove(idx);
            entries.insert(new_pos, new_entry.clone());
        } else {
            entries[idx] = new_entry.clone();
        }
        listing.publish_changes(
            publish,
            listing_id,
            DiffChange::for_pane(new_entry, rows).into_iter().collect(),
        );
        rows
    }

    /// Restores what the deferred, visible-row passes learned about `entry`'s path
    /// and a re-stat can't see: its Finder tags (`enrich_tags`) and a package
    /// macOS reported (`enrich_packages`). A watcher re-stat builds entries via
    /// `get_single_entry`, which reads no xattr and only knows the package list;
    /// without this, any unrelated Modify event (a content edit, an mtime touch)
    /// would blank a file's tag dots, or turn a detected package back into a
    /// folder, until the next pass. Call this on a re-stat'd entry BEFORE it's
    /// stored and emitted, so the cache and the `directory-diff` payload stay
    /// consistent.
    ///
    /// Only ever restores: an entry that already has tags keeps them (the enrich
    /// path sets tags explicitly, including clearing to empty on an external
    /// removal, so it must never route through here), and a package is carried
    /// only onto a non-symlink folder of the same name. Revoking a package is
    /// `apply_packages_to_listing`'s job.
    pub(crate) fn carry_forward_deferred(&self, listing_id: &ListingId, entry: &mut FileEntry) {
        let cache = self.cache.read_ignore_poison();
        let Some(listing) = cache.get(listing_id) else {
            return;
        };
        let Some(index) = listing.index_of_path(&entry.path.wire()) else {
            return;
        };
        carry_deferred(&listing.entries()[index], entry);
    }

    /// Writes what macOS said about which of `listing_id`'s folders are packages,
    /// by path, and re-places each changed row (a package has an extension, so
    /// the Ext sort can move it). Drives the deferred `enrich_packages` pass.
    ///
    /// Touches only rows the package list can't answer
    /// (`file_extension::needs_package_lookup`), so a listed `.app` is never
    /// unmarked by a lookup that failed. A `false` revokes an earlier `true`
    /// (the folder lost its bundle bit, or was renamed while the row stayed). A
    /// path not in the listing is skipped, and an unchanged row emits nothing, so
    /// re-asking a visible range is silent. The rows are few (dotted folders on
    /// screen that macOS calls packages), so each goes through
    /// `update_entry_sorted` rather than a batch of its own.
    pub(crate) fn apply_packages_to_listing(&self, listing_id: &ListingId, updates: Vec<(String, bool)>) {
        // Both resolved before the lock: each asks the host.
        let visibility = self.scratch_visibility();
        let collator = self.collator();
        let mut cache = self.write_cache();
        let Some((listing, publish)) = cache.get_mut(listing_id) else {
            return;
        };
        listing.reconcile_scratch(listing_id, visibility, &publish);
        listing.touch();
        let locked = Locked {
            listing,
            publish: &publish,
            listing_id,
            collator: &collator,
            visibility,
        };
        self.patch_rows_sorted(locked, updates, |row, is_package| {
            let mut entry = row.clone();
            let needs_lookup = cmdr_fs::file_extension::needs_package_lookup(&entry.name.wire());
            (needs_lookup && entry.set_package(is_package)).then_some(entry)
        });
    }

    /// Writes `patch`'s answer for each `(path, fact)` row back at its sorted place, under the
    /// cache write lock the caller holds for the whole batch: read and write-back are one step, so
    /// a watcher's modify can't land between them and be overwritten by a stale copy. `patch`
    /// answers `None` for a row it leaves alone; a path not in the listing is skipped.
    fn patch_rows_sorted<T>(
        &self,
        locked: Locked<'_, '_>,
        updates: Vec<(String, T)>,
        patch: impl Fn(&FileEntry, T) -> Option<FileEntry>,
    ) {
        let Locked {
            listing,
            publish,
            listing_id,
            collator,
            visibility,
        } = locked;
        // Which rows change, found as one batch: a chunk that changes none costs a look per path,
        // ❌ never a walk of the listing each. A changed row moves others, so it's found again.
        let found = listing.indices_of_paths(updates.iter().map(|(path, _)| path.as_str()));
        let changed: Vec<(String, FileEntry)> = found
            .into_iter()
            .zip(updates)
            .filter_map(|(index, (path, fact))| Some((path, patch(&listing.entries()[index?], fact)?)))
            .collect();
        for (path, entry) in changed {
            let Some(index) = listing.index_of_path(&path) else {
                continue;
            };
            let row = Locked {
                listing: &mut *listing,
                publish,
                listing_id,
                collator,
                visibility,
            };
            let _ = self.update_locked(row, index, entry);
        }
    }

    /// Applies freshly-read Finder tags to cached entries by path and enqueues ONE
    /// coalesced `modify` diff for the rows that actually changed. Drives the deferred
    /// `enrich_tags` pass.
    ///
    /// Replaces tags **unconditionally** (including to empty), so an external removal
    /// (a user clearing all tags in Finder) propagates and clears the dots — this is
    /// the deliberate counterpart to `carry_forward_deferred`, which only ever restores.
    /// Under any sort but Tags a tag moves no row, so entries are mutated in place (a cheap bulk
    /// write, no search per row); with a tag in the quick filter, rows also come and go
    /// (`CachedListing::set_filtering_tags_by_path`). Under a Tags sort each changed row goes through
    /// [`Self::patch_rows_sorted`], re-placed when its tag names changed. The sort is read, and every row read
    /// and written, under ONE write lock, so neither a re-sort nor a watcher's modify can slip
    /// between a row's read and its write-back. Paths
    /// not present in the listing are skipped (scrolled away, or already removed).
    /// Emits a diff only for rows whose tags genuinely changed, so re-enriching an
    /// unchanged visible range is silent (no diff storm on every scroll).
    ///
    /// **The whole batch is one pass.** Rows are found through the listing's path map
    /// (`path_index.rs`), so a 500-path enrichment chunk holds the write lock for the
    /// length of the chunk rather than 500 walks of the listing.
    pub(crate) fn apply_tags_to_listing(&self, listing_id: &ListingId, updates: Vec<(String, Vec<TagRef>)>) {
        // Both resolved before the lock: each asks the host.
        let visibility = self.scratch_visibility();
        let collator = self.collator();
        {
            let mut cache = self.write_cache();
            let Some((listing, publish)) = cache.get_mut(listing_id) else {
                return;
            };
            listing.reconcile_scratch(listing_id, visibility, &publish);
            listing.touch();
            if listing.effective().column() == cmdr_sort::SortColumn::Tags {
                let locked = Locked {
                    listing,
                    publish: &publish,
                    listing_id,
                    collator: &collator,
                    visibility,
                };
                self.patch_rows_sorted(locked, updates, |row, tags| {
                    (row.tags != tags).then(|| FileEntry { tags, ..row.clone() })
                });
                return;
            }
            if listing.filters_by_tag() {
                let changes = listing.set_filtering_tags_by_path(updates);
                listing.publish_changes(&publish, listing_id, changes);
                return;
            }
            let changed = listing.set_tags_by_path(updates);
            // Here a tag moves no row and hides none, so a row answers both sides.
            let pane = listing.pane_rows();
            let changes = changed
                .into_iter()
                .filter_map(|index| {
                    let row = pane.row_of_entry(index)?;
                    Some(DiffChange::modified(listing.entries()[index].clone(), row))
                })
                .collect();
            drop(pane);
            listing.publish_changes(&publish, listing_id, changes);
        }
    }
}

/// The last name of an entry's path text, by `Path::file_name`'s rule over `/` alone (empty and
/// `.` names skipped, none after a `..`), so on Windows a remote name holding `\` stays one
/// name, where `Path::file_name` split it there. On macOS and Linux it answers `file_name`'s
/// exact text.
pub(crate) fn last_name(path: &str) -> Option<&str> {
    path.split('/')
        .rfind(|name| !name.is_empty() && *name != ".")
        .filter(|name| *name != "..")
}
