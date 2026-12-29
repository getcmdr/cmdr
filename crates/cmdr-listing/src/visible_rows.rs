//! What a pane's row index MEANS, and the map that answers it in constant time.
//!
//! A pane numbers its rows over the entries it is SHOWING, so row 7 is the
//! seventh visible entry and not `entries[7]`. Three things can leave an entry out:
//! it's hidden (`FileEntry::is_hidden`: a dotfile, macOS's `UF_HIDDEN` flag, or
//! `/.hidden` membership at a volume root) and the user hasn't asked for hidden
//! files, its name or tags miss the pane's quick filter (`row_filter.rs`), or it's
//! scratch a running operation owns (`cmdr_fs::staging`).
//! Answering "which entry is row 7" by walking the entries and counting is what a listing accessor used to
//! do, and at the bottom of a 74,144-entry directory that walk, times the ~100
//! rows a visible range covers, times an index event every couple of seconds,
//! stopped the app answering IPC at all
//! (`docs/notes/listing-row-fetch-quadratic-2026-08-22.md`).
//!
//! So a listing materializes the answer once and every accessor indexes into it.
//!
//! ## Why the map splits settled rows from candidates
//!
//! Most of the predicate is stable: `is_hidden` is captured at stat time and
//! never changes for the lifetime of an entry in a listing (a mutation that
//! could change it — a rename across the dot boundary, a `chflags` — goes
//! through `entries_mut`, which invalidates this whole cache),
//! `include_hidden` is part of the cache key, and a quick-filter change drops
//! the cache (`CachedListing::set_row_filter`). The scratch half is NOT — a copy
//! finishing un-hides its leftover with no change to the listing at all, and
//! nothing calls us when that happens (the ownership signal is a `Weak` that just
//! stops upgrading, `cmdr_fs::staging`).
//!
//! Rather than hunt for every event that could flip it, the map keeps the names
//! that could EVER be hidden that way in a short side list. `CachedListing`
//! reconciles those decisions with a revisioned projection at read and mutation
//! boundaries; the map merges only its committed decisions, never live ownership.
//! `cmdr_fs::staging::could_be_hidden_from_listings`
//! is what makes that sound: `is_hidden_from_listings` is gated on it, so a name
//! it rejects is settled forever. In a real directory that side list is empty and
//! a row lookup is one array index.

use std::collections::HashMap;
use std::sync::{RwLock, RwLockReadGuard};

use cmdr_fs::ignore_poison::RwLockIgnorePoison;

use crate::host::ScratchVisibility;
use crate::row_filter::RowFilter;
use cmdr_fs::entry::FileEntry;

/// Whether `name` is scratch the pane leaves out under `visibility`, the
/// user's settings as the engine holds them now.
///
/// The cache holds what's on disk; its committed scratch projection records
/// this decision on admission and reconciles drift at read/mutation boundaries
/// before interpreting row indices (`DETAILS.md`). Filtering the WATCHER
/// instead would produce exactly that stuck entry: a listing shows the temp,
/// the watcher skips the removal that would clear it, and it stays in the pane
/// pointing at nothing. The `.sb-` filter lived there until 2026-08-01 and had
/// precisely that bug.
fn hidden_with(name: &str, visibility: ScratchVisibility) -> bool {
    cmdr_fs::staging::hidden_with_settings(name, visibility.show_staging_temps, visibility.show_safe_save_files)
}

/// Exact-path scratch decisions committed with the listing revision. Ordinary
/// directories have an empty map; checking drift visits only scratch candidates.
// DEFAULT-OK: an empty set of captured decisions is the seed for inspecting entries, not disk metadata.
#[derive(Default, PartialEq, Eq)]
pub(crate) struct ScratchProjection(HashMap<String, (String, bool)>);

impl ScratchProjection {
    pub(crate) fn for_entries(entries: &[FileEntry], previous: &Self, visibility: ScratchVisibility) -> Self {
        Self(
            entries
                .iter()
                .filter(|e| cmdr_fs::staging::could_be_hidden_from_listings(&e.name.wire()))
                .map(|e| {
                    let hidden = previous
                        .0
                        .get(&*e.path.wire())
                        .filter(|(name, _)| name == &e.name)
                        .map_or_else(|| hidden_with(&e.name.wire(), visibility), |(_, hidden)| *hidden);
                    (e.path.wire().into_owned(), (e.name.wire().into_owned(), hidden))
                })
                .collect(),
        )
    }

    pub(crate) fn live(&self, visibility: ScratchVisibility) -> Self {
        Self(
            self.0
                .iter()
                .map(|(path, (name, _))| (path.clone(), (name.clone(), hidden_with(name, visibility))))
                .collect(),
        )
    }

    pub(crate) fn has_drift(&self, visibility: ScratchVisibility) -> bool {
        self.0
            .values()
            .any(|(name, hidden)| *hidden != hidden_with(name, visibility))
    }

    pub(crate) fn admit(&mut self, entry: &FileEntry, visibility: ScratchVisibility) {
        if !cmdr_fs::staging::could_be_hidden_from_listings(&entry.name.wire()) {
            self.0.remove(&*entry.path.wire());
        } else if !self
            .0
            .get(&*entry.path.wire())
            .is_some_and(|(name, _)| name == &entry.name)
        {
            self.0.insert(
                entry.path.wire().into_owned(),
                (
                    entry.name.wire().into_owned(),
                    hidden_with(&entry.name.wire(), visibility),
                ),
            );
        }
    }

    pub(crate) fn remove(&mut self, path: &str) {
        self.0.remove(path);
    }

    pub(crate) fn shows(&self, entry: &FileEntry, include_hidden: bool) -> bool {
        shown_by_setting(entry, include_hidden, None)
            && !self.0.get(&*entry.path.wire()).is_some_and(|(_, hidden)| *hidden)
    }
}

/// The per-listing store: one map per `include_hidden` value, built on first ask.
///
/// Two slots rather than one keyed slot so a pane that toggles hidden files, or
/// two readers disagreeing about the flag mid-toggle, can never be handed the map
/// built for the other answer.
pub(crate) struct VisibleRowsCache {
    slots: [RwLock<Option<VisibleMap>>; 2],
}

impl VisibleRowsCache {
    pub(crate) fn new() -> Self {
        Self {
            slots: [RwLock::new(None), RwLock::new(None)],
        }
    }

    /// Drops both maps. Called whenever a listing's entries are handed out for
    /// mutation or its quick filter changes, the only things that can change the
    /// settled half.
    pub(crate) fn invalidate(&self) {
        for slot in &self.slots {
            *slot.write_ignore_poison() = None;
        }
    }

    /// The rows a pane with this `include_hidden` and `row_filter` is showing.
    /// The filter is the listing's own, so it is not part of the slot key: a
    /// filter change drops both slots instead.
    ///
    /// ⚠️ Callers must already hold the listing cache read lock (every accessor
    /// does). That's what makes the map stable for the lifetime of the returned
    /// value: mutation needs the cache WRITE lock, so `entries` cannot move under
    /// a reader and a map that validates here stays valid.
    pub(crate) fn rows<'a>(
        &'a self,
        entries: &'a [FileEntry],
        include_hidden: bool,
        row_filter: Option<&RowFilter>,
        projection: &ScratchProjection,
    ) -> VisibleRows<'a> {
        let slot = &self.slots[usize::from(include_hidden)];
        {
            let map = slot.read_ignore_poison();
            if map.is_some() {
                return VisibleRows::new(entries, map, projection);
            }
        }
        {
            let mut map = slot.write_ignore_poison();
            if map.is_none() {
                *map = Some(VisibleMap::build(entries, include_hidden, row_filter));
            }
        }
        VisibleRows::new(entries, slot.read_ignore_poison(), projection)
    }
}

impl Default for VisibleRowsCache {
    fn default() -> Self {
        Self::new()
    }
}

/// A row whose visibility can still flip while the listing sits unchanged.
#[derive(Debug, Clone, Copy)]
struct Candidate {
    /// Its position in the listing's `entries`.
    entry_index: u32,
    /// How many settled rows come before it. Its row number, once you add the
    /// live candidates that also come before it.
    rows_before: u32,
}

/// Row numbers for one `(listing, include_hidden, row_filter)` triple.
struct VisibleMap {
    /// Entry indices of the rows nothing can hide any more, in listing order.
    settled: Vec<u32>,
    /// The scratch-named entries, in listing order. Empty in a real directory.
    candidates: Vec<Candidate>,
}

impl VisibleMap {
    fn build(entries: &[FileEntry], include_hidden: bool, row_filter: Option<&RowFilter>) -> Self {
        let mut settled: Vec<u32> = Vec::with_capacity(entries.len());
        let mut candidates: Vec<Candidate> = Vec::new();

        for (index, entry) in entries.iter().enumerate() {
            #[cfg(test)]
            scan_probe::record();
            if !shown_by_setting(entry, include_hidden, row_filter) {
                continue;
            }
            if cmdr_fs::staging::could_be_hidden_from_listings(&entry.name.wire()) {
                candidates.push(Candidate {
                    entry_index: index as u32,
                    rows_before: settled.len() as u32,
                });
            } else {
                settled.push(index as u32);
            }
        }

        settled.shrink_to_fit();
        Self { settled, candidates }
    }
}

/// Whether a pane with this `include_hidden` and quick filter shows `entry`
/// right now: THE visibility predicate, the one the row map is built from.
/// Hidden means `FileEntry::is_hidden` (a dotfile, macOS's `UF_HIDDEN` flag,
/// `/.hidden` at a volume root), never a name test; scratch hides whatever the
/// setting.
#[cfg(test)]
pub(crate) fn shows(
    entry: &FileEntry,
    include_hidden: bool,
    row_filter: Option<&RowFilter>,
    visibility: ScratchVisibility,
) -> bool {
    shown_by_setting(entry, include_hidden, row_filter) && !hidden_with(&entry.name.wire(), visibility)
}

/// The hidden-file and quick-filter predicates, independent of scratch ownership.
fn shown_by_setting(entry: &FileEntry, include_hidden: bool, row_filter: Option<&RowFilter>) -> bool {
    (include_hidden || !entry.is_hidden) && row_filter.is_none_or(|filter| filter.matches(entry))
}

/// One reader's view of a listing's rows: the settled map, plus the candidates
/// visible in its committed projection.
///
/// Holds the map's read lock, so keep it only as long as the read takes. Every
/// answer it gives comes from one committed scratch projection, which is
/// why a count and a row read through the same value can never disagree.
pub struct VisibleRows<'a> {
    entries: &'a [FileEntry],
    map: RwLockReadGuard<'a, Option<VisibleMap>>,
    /// The candidates a reader can see right now, in listing order.
    live: Vec<Candidate>,
}

impl<'a> VisibleRows<'a> {
    fn new(
        entries: &'a [FileEntry],
        map: RwLockReadGuard<'a, Option<VisibleMap>>,
        projection: &ScratchProjection,
    ) -> Self {
        let live = map
            .as_ref()
            .expect("the map is filled before the read guard is taken")
            .candidates
            .iter()
            .copied()
            .filter(|candidate| {
                entries
                    .get(candidate.entry_index as usize)
                    .is_some_and(|entry| projection.shows(entry, true))
            })
            .collect();
        Self { entries, map, live }
    }

    fn map(&self) -> &VisibleMap {
        self.map
            .as_ref()
            .expect("the map is filled before the read guard is taken")
    }

    /// How many rows the pane is showing.
    pub fn len(&self) -> usize {
        self.map().settled.len() + self.live.len()
    }

    /// Whether the pane shows no rows at all.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// How many live candidates sit at a row number below `row`.
    ///
    /// The `k`-th live candidate's row number is `rows_before + k` (the settled
    /// rows ahead of it, plus the candidates ahead of it), which increases with
    /// `k`, so this binary-searches. The list is empty in a real directory, so
    /// this is normally a single length check.
    fn live_before(&self, row: usize) -> usize {
        let (mut low, mut high) = (0usize, self.live.len());
        while low < high {
            let mid = low + (high - low) / 2;
            if self.live[mid].rows_before as usize + mid < row {
                low = mid + 1;
            } else {
                high = mid;
            }
        }
        low
    }

    /// The entry shown at `row`, or `None` when the pane isn't showing that many.
    ///
    /// `None` is a legitimate answer, not a bug: the frontend iterates over a row
    /// count it cached before a `directory-diff` shrank the listing, and asks for
    /// rows that briefly no longer exist.
    pub fn get(&self, row: usize) -> Option<&'a FileEntry> {
        self.entries.get(self.entry_index_at(row)?)
    }

    /// The position in the listing's entries of the entry shown at `row`: an identity two
    /// views of the same entries (hidden files shown and not) agree on.
    pub(crate) fn entry_index_at(&self, row: usize) -> Option<usize> {
        let ahead = self.live_before(row);
        if let Some(candidate) = self.live.get(ahead)
            && candidate.rows_before as usize + ahead == row
        {
            return Some(candidate.entry_index as usize);
        }
        let entry_index = *self.map().settled.get(row.checked_sub(ahead)?)?;
        Some(entry_index as usize)
    }

    /// How many rows the pane shows above `entries[entry_index]`, whether or not
    /// it shows that entry itself. Also where an entry inserted at `entry_index`
    /// lands, if the pane shows it. Two binary searches.
    pub(crate) fn rows_before(&self, entry_index: usize) -> usize {
        let settled = self
            .map()
            .settled
            .partition_point(|&index| (index as usize) < entry_index);
        let live = self
            .live
            .partition_point(|candidate| (candidate.entry_index as usize) < entry_index);
        settled + live
    }

    /// The row showing `entries[entry_index]`, or `None` when the pane leaves it out.
    pub(crate) fn row_of_entry(&self, entry_index: usize) -> Option<usize> {
        let entry = self.entries.get(entry_index)?;
        let shown = if cmdr_fs::staging::could_be_hidden_from_listings(&entry.name.wire()) {
            self.live
                .binary_search_by_key(&entry_index, |candidate| candidate.entry_index as usize)
                .is_ok()
        } else {
            self.map().settled.binary_search(&(entry_index as u32)).is_ok()
        };
        shown.then(|| self.rows_before(entry_index))
    }

    /// Every shown entry, in row order.
    pub fn iter(&self) -> impl Iterator<Item = &'a FileEntry> + '_ {
        (0..self.len()).map(|row| self.get(row).expect("row is within len"))
    }

    /// The row number of the entry named `name`, or `None` when the pane isn't
    /// showing it. A directory has no duplicate names, so this is unambiguous.
    pub fn row_of(&self, name: &str) -> Option<usize> {
        self.iter().position(|entry| entry.listed_name() == name)
    }

    /// Where the entry named `name` stands among the rows when the pane leaves it out (its quick
    /// filter, or hidden files off): the number of rows above it, which is the row right after it.
    /// `None` when the listing holds no such entry.
    pub(crate) fn place_of_left_out(&self, name: &str) -> Option<usize> {
        let entry_index = self.entries.iter().position(|entry| entry.listed_name() == name)?;
        Some(self.rows_before(entry_index))
    }

    /// [`row_of`](Self::row_of) for a name that may be spelled another way than
    /// this listing holds it (another Unicode form, another case): a cursor name
    /// carried from the macOS kernel mount, an MCP call, or a reveal from Finder.
    ///
    /// The exact spelling wins. Otherwise the ONE row whose name folds to the same
    /// key (`cmdr_fs::name_fold`) answers; two or more look-alikes answer `None`,
    /// so a cursor never lands on a guessed twin. Placement only: ❌ never use it to
    /// pick a row to act on.
    pub fn row_of_any_spelling(&self, name: &str) -> Option<usize> {
        if let Some(row) = self.row_of(name) {
            return Some(row);
        }
        let key = cmdr_fs::name_fold::fold_name(name);
        let mut look_alikes = self
            .iter()
            .enumerate()
            .filter(|(_, entry)| cmdr_fs::name_fold::fold_name(&entry.listed_name()) == key)
            .map(|(row, _)| row);
        let row = look_alikes.next()?;
        look_alikes.next().is_none().then_some(row)
    }

    /// The file row of the first part of the multi-volume RAR set the row named
    /// `name` is a later part of: what Enter on a dimmed later part opens. `None`
    /// when `name` is no later part
    /// (`cmdr_fs::archive_format::archive_set_first_part_name`) or the pane shows
    /// no FILE of that exact name.
    ///
    /// Asked of the rows, ❌ never a stat: "in the same folder" means what the
    /// pane shows, which costs no I/O on a slow share. Exact spelling only, since
    /// a set's parts share one and this picks a row to ACT on
    /// ([`row_of_any_spelling`](Self::row_of_any_spelling) is placement-only).
    pub fn archive_set_first_part(&self, name: &str) -> Option<&'a FileEntry> {
        let first_part = cmdr_fs::archive_format::archive_set_first_part_name(name)?;
        self.iter()
            .find(|entry| entry.name == first_part)
            .filter(|entry| !entry.is_directory)
    }
}

#[cfg(test)]
pub(crate) use super::probe_test_support::scan_probe;
