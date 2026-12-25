//! One read's entries, as an arena a search scans like the index's own.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use cmdr_index::GroundBatch;

use crate::search::NameRules;
use crate::search::index::{ArenaBuilder, SearchIndex};
use crate::search::live::walked::covered_name;
use crate::search::query::to_index_relative;
use cmdr_search::{ARENA_ROOT_ID, RowSet};

/// A path as the arena of a volume rooted at `mount_root` spells it: from the root down, `/`-led.
pub(super) fn index_path(path: &str, mount_root: Option<&str>) -> Option<String> {
    let path = to_index_relative(path, mount_root)?;
    Some(match path.strip_suffix('/') {
        Some("") | None => path,
        Some(path) => path.to_string(),
    })
}

/// Whether an index's arena has a row at `path`, absolute less the mount root.
pub(in crate::search) fn has_row(arena: &SearchIndex, path: &str) -> bool {
    row_at(arena, path).is_some()
}

/// The row at an index path, looked up name by name as the index does: the name itself first, then one
/// the volume calls the same.
pub(super) fn row_at(arena: &SearchIndex, index_path: &str) -> Option<usize> {
    let fold = NameRules::host().fold;
    let mut row = arena.index_of_id(ARENA_ROOT_ID)?;
    for name in index_path.split('/').filter(|name| !name.is_empty()) {
        let children = arena.children_of(arena.id(row));
        let exact = children.iter().find(|&&child| arena.name(child) == name);
        let folded = || {
            let wanted = fold.apply(name);
            children.iter().find(|&&child| fold.apply(arena.name(child)) == wanted)
        };
        row = *exact.or_else(folded)?;
    }
    Some(row)
}

/// The arena one read fills.
///
/// Its ids are the read's own numbers, moved up past the folders above the roots, which are here only so
/// that paths can be spelled: ❌ no search may answer with one, so every search names the roots it wants.
pub(super) struct GroundRows {
    /// The rows a search can scan, once one has asked.
    built: Option<Arc<SearchIndex>>,
    /// The rows since.
    fresh: ArenaBuilder,
    /// How far an id is from the read's number.
    shift: i64,
    /// The read's number for the volume's own root, whose row every arena starts with.
    volume_root: Option<i64>,
    /// The row each root goes in, by its folder's index path.
    folders_above: HashMap<String, i64>,
    /// The row of each root the read has got to, by its path as it was asked for.
    roots: HashMap<String, i64>,
    /// Folders whose listing has arrived, or never will.
    settled: RowSet,
    /// Rows that are another name for a file already counted.
    repeats: Vec<i64>,
    /// What each folder holds, for an arena of this many rows.
    sizes: Option<(usize, Arc<FolderSizes>)>,
}

impl GroundRows {
    /// The arena for a read of `roots`, holding only the folders above them.
    pub(super) fn under(roots: &[String], mount_root: Option<&str>) -> Self {
        let mut rows = ArenaBuilder::new();
        rows.push(ARENA_ROOT_ID, 0, "", true, None, None);
        let mut above = HashMap::from([("/".to_string(), ARENA_ROOT_ID)]);
        let mut last = ARENA_ROOT_ID;
        for root in roots {
            let Some(path) = index_path(root, mount_root) else {
                continue;
            };
            let (folder, _) = split(&path);
            let mut at = String::new();
            let mut parent = ARENA_ROOT_ID;
            for name in folder.split('/').filter(|name| !name.is_empty()) {
                at.push('/');
                at.push_str(name);
                parent = *above.entry(at.clone()).or_insert_with(|| {
                    last += 1;
                    rows.push(last, parent, name, true, None, None);
                    last
                });
            }
        }
        Self {
            built: None,
            fresh: rows,
            shift: last,
            volume_root: None,
            folders_above: above,
            roots: HashMap::new(),
            settled: RowSet::default(),
            repeats: Vec::new(),
            sizes: None,
        }
    }

    /// How many rows it holds.
    pub(super) fn len(&self) -> usize {
        self.built.as_ref().map_or(0, |built| built.len()) + self.fresh.len()
    }

    /// Take in one batch.
    pub(super) fn add(&mut self, batch: &GroundBatch, mount_root: Option<&str>) {
        // Roots and entries share one sequence, and an arena takes rows in id order.
        let mut roots = batch.roots.iter().peekable();
        for found in &batch.entries {
            while let Some(root) = roots.next_if(|root| root.id < found.id) {
                self.add_root(root, mount_root);
            }
            let entry = &found.entry;
            let id = found.id + self.shift;
            self.fresh.push(
                id,
                self.id_of(found.parent),
                &covered_name(&entry.path),
                entry.is_directory,
                entry.logical_size,
                entry.modified_at,
            );
            if found.repeats_a_hardlink {
                self.repeats.push(id);
            }
        }
        for root in roots {
            self.add_root(root, mount_root);
        }
        for id in batch.listed.iter().chain(batch.unread.iter().map(|(id, ..)| id)) {
            let id = self.id_of(*id);
            self.settled.insert(id as usize);
        }
    }

    fn add_root(&mut self, root: &cmdr_index::GroundRootSeen, mount_root: Option<&str>) {
        let Some(path) = index_path(&root.path, mount_root) else {
            return;
        };
        if path == "/" {
            self.volume_root = Some(root.id);
            self.roots.insert(root.path.clone(), ARENA_ROOT_ID);
            return;
        }
        let (folder, name) = split(&path);
        let parent = self.folders_above.get(folder).copied().unwrap_or(ARENA_ROOT_ID);
        self.roots.insert(root.path.clone(), root.id + self.shift);
        let modified_at = root.entry.as_ref().and_then(|entry| entry.modified_at);
        self.fresh
            .push(root.id + self.shift, parent, name, true, None, modified_at);
    }

    /// The id of the row the read calls `number`.
    fn id_of(&self, number: i64) -> i64 {
        if self.volume_root == Some(number) {
            ARENA_ROOT_ID
        } else {
            number + self.shift
        }
    }

    /// Everything so far, as one arena.
    pub(super) fn arena(&mut self) -> Arc<SearchIndex> {
        let fresh = std::mem::take(&mut self.fresh);
        let built = match self.built.take() {
            None => Arc::new(fresh.finish(0)),
            Some(mut built) => {
                SearchIndex::append_created(&mut built, fresh);
                built
            }
        };
        self.built = Some(Arc::clone(&built));
        built
    }

    /// The folders in `id`, itself included, whose listing hasn't arrived and still could: what a read
    /// that was stopped didn't get to.
    pub(super) fn missing_under(&self, arena: &SearchIndex, id: i64) -> Vec<i64> {
        arena
            .subtree_rows(&HashSet::from([id]))
            .into_iter()
            .filter(|&row| arena.is_directory(row))
            .map(|row| arena.id(row))
            .filter(|&id| !self.settled.contains(id as usize))
            .collect()
    }

    /// Whether every folder that was found has settled.
    pub(super) fn is_whole(&self, arena: &SearchIndex) -> bool {
        let is_found = |id: i64| match id {
            ARENA_ROOT_ID => self.volume_root.is_some(),
            id => !self.is_above_the_roots(id),
        };
        (0..arena.len())
            .filter(|&row| arena.is_directory(row))
            .map(|row| arena.id(row))
            .all(|id| !is_found(id) || self.settled.contains(id as usize))
    }

    /// The row in `arena` of the root asked for as `path`, once the read has got to it.
    pub(super) fn root_row(&self, arena: &SearchIndex, path: &str) -> Option<usize> {
        arena.index_of_id(*self.roots.get(path)?)
    }

    /// The rows in `arena` of every root the read has got to.
    pub(super) fn root_rows(&self, arena: &SearchIndex) -> impl Iterator<Item = usize> {
        self.roots.values().filter_map(|&id| arena.index_of_id(id))
    }

    /// Whether the row `id` is only here to spell a path: a folder above the roots.
    pub(super) fn is_above_the_roots(&self, id: i64) -> bool {
        id != ARENA_ROOT_ID && id <= self.shift
    }

    pub(super) fn repeats(&self) -> Arc<[i64]> {
        self.repeats.as_slice().into()
    }

    pub(super) fn sizes_of(&self, arena: &SearchIndex) -> Option<Arc<FolderSizes>> {
        let (rows, sizes) = self.sizes.as_ref()?;
        (*rows == arena.len()).then(|| Arc::clone(sizes))
    }

    pub(super) fn keep_sizes(&mut self, arena: &SearchIndex, sizes: Arc<FolderSizes>) {
        self.sizes = Some((arena.len(), sizes));
    }
}

/// An index path's folder and name: `/a/b` is `b` in `/a`, and `/a` is `a` in `/`.
fn split(path: &str) -> (&str, &str) {
    match path.rsplit_once('/') {
        Some(("", name)) => ("/", name),
        Some(split) => split,
        None => ("/", path),
    }
}

/// How much every folder of an arena holds, all the way down, as the index would add it up: a file with
/// several names counts once.
#[derive(Clone)]
pub(super) struct FolderSizes(Vec<u64>);

impl FolderSizes {
    pub(super) fn sum(arena: &SearchIndex, repeats: &[i64]) -> Self {
        let mut held = vec![0u64; arena.len()];
        let mut repeats = repeats.iter().rev().peekable();
        // One folder's entries sit together, so its row is looked up once for all of them.
        let mut last_parent = (ARENA_ROOT_ID, arena.index_of_id(ARENA_ROOT_ID));
        // Backwards: a folder's id is below everything in it, so its own sum is done when its turn comes.
        for row in (0..arena.len()).rev() {
            let id = arena.id(row);
            while repeats.next_if(|repeat| **repeat > id).is_some() {}
            let own = if arena.is_directory(row) {
                held[row]
            } else if repeats.next_if(|repeat| **repeat == id).is_some() {
                0
            } else {
                arena.size(row).unwrap_or(0)
            };
            let parent = arena.parent_id(row);
            if parent != last_parent.0 {
                last_parent = (parent, arena.index_of_id(parent));
            }
            if let Some(parent) = last_parent.1.filter(|&parent| parent != row) {
                held[parent] = held[parent].saturating_add(own);
            }
        }
        Self(held)
    }

    pub(super) fn of(&self, row: usize) -> u64 {
        self.0.get(row).copied().unwrap_or(0)
    }

    /// Give a folder, and every one above it, `more` than was found in it.
    pub(super) fn add(&mut self, arena: &SearchIndex, row: usize, more: u64) {
        for row in with_ancestors(arena, row) {
            self.0[row] = self.0[row].saturating_add(more);
        }
    }
}

/// `row`, the folder it's in, and so on up to the root.
pub(super) fn with_ancestors(arena: &SearchIndex, row: usize) -> impl Iterator<Item = usize> + '_ {
    std::iter::successors(Some(row), |&row| {
        // The root is in no folder, and nothing else may lead back to it twice.
        (arena.id(row) != ARENA_ROOT_ID)
            .then(|| arena.index_of_id(arena.parent_id(row)))
            .flatten()
    })
}
