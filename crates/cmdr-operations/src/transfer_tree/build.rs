//! Building the arena, from whichever walk saw the selection.
//!
//! Three inputs, one builder:
//! - [`TreeRecorder`]: a volume scan's `ScanRecorder`, fed entry by entry in
//!   whatever order the backend walks (the caller's app paths).
//! - [`from_local_scan`]: the local walk's `dirs` and per-file list (native
//!   paths).
//! - [`from_archive_plan`]: a compress plan's root-relative entry names.
//!
//! All three end in [`TreeBuilder::finish`], which sorts every folder's
//! children into tree order and lays the arena out breadth-first.
//!
//! ❗ Every public way in runs under [`built`] and answers `None` for a tree
//! bug, so a caller can't build a tree that fails its transfer.

use std::borrow::{Borrow, Cow};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::{CopyScanResult, ScanRecorder};

use super::built;
use super::keys::TreePath;
use super::model::{NodeId, NodeKind, NodeSeed, TreeModel, clip_name};
use super::order::TreeOrder;
use cmdr_fs::ignore_poison::IgnorePoison;

/// A node's id while the tree is being built, before breadth-first renumbering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct BuilderId(u32);

impl BuilderId {
    pub(super) const ROOT: BuilderId = BuilderId(0);
}

#[derive(Debug, Clone, Copy)]
struct BuilderNode {
    parent: u32,
    name_offset: u32,
    name_len: u16,
    kind: NodeKind,
    size: u64,
}

/// Collects nodes in any order; [`finish`](Self::finish) puts them in tree order.
pub(super) struct TreeBuilder {
    nodes: Vec<BuilderNode>,
    names: String,
    /// What an opaque folder's scan counted: `(files, bytes)`.
    opaque_totals: HashMap<u32, (u32, u64)>,
    /// Files taken out again after they were added ([`Self::drop_file`]).
    dropped: HashSet<u32>,
}

impl TreeBuilder {
    pub(super) fn new() -> Self {
        Self {
            nodes: vec![BuilderNode {
                parent: 0,
                name_offset: 0,
                name_len: 0,
                kind: NodeKind::Folder,
                size: 0,
            }],
            names: String::new(),
            opaque_totals: HashMap::new(),
            dropped: HashSet::new(),
        }
    }

    /// Leaves a file's node out of the finished tree. ❌ Never a folder: its children would hang
    /// under nothing.
    fn drop_file(&mut self, id: BuilderId) {
        if self.kind(id) == NodeKind::File {
            self.dropped.insert(id.0);
        }
    }

    pub(super) fn child(&mut self, parent: BuilderId, name: &str, kind: NodeKind, size: u64) -> BuilderId {
        #[cfg(test)]
        assert_ne!(name, super::test_support::TREE_BUG_NAME, "an injected tree bug");
        let name = clip_name(name);
        let name_offset = self.names.len() as u32;
        self.names.push_str(name);
        self.nodes.push(BuilderNode {
            parent: parent.0,
            name_offset,
            name_len: name.len() as u16,
            kind,
            size,
        });
        BuilderId(self.nodes.len() as u32 - 1)
    }

    /// Settles what a node turned out to be: a source registered before the
    /// scan said whether it's a file or a folder, or a folder the scan only
    /// totalled.
    pub(super) fn set(&mut self, id: BuilderId, kind: NodeKind, size: u64) {
        let node = &mut self.nodes[id.0 as usize];
        node.kind = kind;
        node.size = size;
    }

    pub(super) fn set_opaque_totals(&mut self, id: BuilderId, files: u32, bytes: u64) {
        self.set(id, NodeKind::Opaque, 0);
        self.opaque_totals.insert(id.0, (files, bytes));
    }

    fn kind(&self, id: BuilderId) -> NodeKind {
        self.nodes[id.0 as usize].kind
    }

    /// Sorts every folder's children into tree order and lays the arena out
    /// breadth-first. Returns the final id of every builder id (a dropped file's is meaningless).
    pub(super) fn finish(self, order: &TreeOrder) -> (TreeModel, Vec<NodeId>) {
        let count = self.nodes.len();
        // Children grouped by parent (CSR), the root's own parent link skipped.
        let mut starts = vec![0u32; count + 1];
        let kept = |index: usize| !self.dropped.contains(&(index as u32));
        for (_, node) in self.nodes.iter().enumerate().skip(1).filter(|(index, _)| kept(*index)) {
            starts[node.parent as usize + 1] += 1;
        }
        for index in 0..count {
            starts[index + 1] += starts[index];
        }
        let mut children = vec![0u32; count.saturating_sub(1 + self.dropped.len())];
        let mut fill = starts.clone();
        for (index, node) in self.nodes.iter().enumerate().skip(1).filter(|(index, _)| kept(*index)) {
            let slot = &mut fill[node.parent as usize];
            children[*slot as usize] = index as u32;
            *slot += 1;
        }
        let mut group_facts: Vec<(u32, bool, &str)> = Vec::new();
        for parent in 0..count {
            let group = &mut children[starts[parent] as usize..starts[parent + 1] as usize];
            if group.len() < 2 {
                continue;
            }
            group_facts.clear();
            group_facts.extend(group.iter().map(|&id| {
                let node = &self.nodes[id as usize];
                let start = node.name_offset as usize;
                (
                    id,
                    node.kind.is_folder(),
                    &self.names[start..start + node.name_len as usize],
                )
            }));
            order.sort(&mut group_facts, |(_, is_folder, name)| (*is_folder, (*name).into()));
            for (slot, (id, _, _)) in group.iter_mut().zip(&group_facts) {
                *slot = *id;
            }
        }
        drop(group_facts);

        // Breadth-first numbering: each folder's children become one range.
        let mut final_id = vec![0u32; count];
        let mut bfs: Vec<u32> = Vec::with_capacity(count);
        bfs.push(0);
        let mut cursor = 0;
        while cursor < bfs.len() {
            let parent = bfs[cursor] as usize;
            for &child in &children[starts[parent] as usize..starts[parent + 1] as usize] {
                final_id[child as usize] = bfs.len() as u32;
                bfs.push(child);
            }
            cursor += 1;
        }

        let seeds = bfs
            .iter()
            .map(|&old| {
                let node = self.nodes[old as usize];
                let own = &children[starts[old as usize] as usize..starts[old as usize + 1] as usize];
                NodeSeed {
                    parent: final_id[node.parent as usize],
                    name_offset: node.name_offset,
                    name_len: node.name_len,
                    kind: node.kind,
                    file_size: node.size,
                    first_child: own.first().map_or(0, |first| final_id[*first as usize]),
                    child_count: own.len() as u32,
                    opaque_totals: self.opaque_totals.get(&old).copied().unwrap_or((0, 0)),
                }
            })
            .collect();
        drop(children);
        let model = TreeModel::from_seeds(seeds, self.names);
        (model, final_id.into_iter().map(NodeId).collect())
    }
}

// ---- From paths ---------------------------------------------------------------

/// Places absolute paths under a selection's sources, in one path space
/// (`keys.rs`): the local engine's native paths or a volume scan's app paths.
///
/// The root is the sources' longest common ancestor (their shared parent in
/// the usual case). Each source is a top-level node labelled by its path
/// relative to the root, so a selection from search results reads
/// `photos/2024/IMG_1.jpg` with ❌ no synthesized `photos` row: it wasn't
/// selected.
struct PathTree<P: TreePath + ?Sized> {
    builder: TreeBuilder,
    /// Every folder by path, sources included: a child finds its parent here.
    /// Files are left out, which keeps the map to the folders of a 1M-file job.
    folders: HashMap<P::Key, BuilderId>,
    /// The sources, which are nodes before the scan says what they are.
    sources: HashMap<P::Key, BuilderId>,
}

impl<P: TreePath + ?Sized> PathTree<P> {
    fn new(sources: &[P::Key]) -> Self {
        let root = common_ancestor::<P>(sources);
        let mut builder = TreeBuilder::new();
        let mut by_path = HashMap::with_capacity(sources.len());
        for source in sources {
            if by_path.contains_key(source.borrow()) {
                continue;
            }
            // A file until the scan says otherwise: a source the scan never
            // reported still shows, as the one row it is.
            let label = source_label::<P>(root.as_ref().map(Borrow::borrow), source.borrow());
            let id = builder.child(BuilderId::ROOT, &label, NodeKind::File, 0);
            by_path.insert(source.clone(), id);
        }
        Self {
            builder,
            folders: by_path.clone(),
            sources: by_path,
        }
    }

    fn dir(&mut self, path: &P) -> Option<BuilderId> {
        if let Some(&id) = self.folders.get(path) {
            if self.builder.kind(id) == NodeKind::File {
                self.builder.set(id, NodeKind::Folder, 0);
            }
            return Some(id);
        }
        let parent = self.parent_of(path)?;
        let id = self.builder.child(parent, &path.name_text(), NodeKind::Folder, 0);
        self.folders.insert(path.to_key(), id);
        Some(id)
    }

    fn file(&mut self, path: &P, size: u64) -> Option<BuilderId> {
        if let Some(&id) = self.sources.get(path) {
            self.builder.set(id, NodeKind::File, size);
            return Some(id);
        }
        let parent = self.parent_of(path)?;
        Some(self.builder.child(parent, &path.name_text(), NodeKind::File, size))
    }

    /// Takes a source that is a file out of the tree.
    fn leave_out(&mut self, source: &P) {
        if let Some(id) = self.sources.remove(source) {
            self.folders.remove(source);
            self.builder.drop_file(id);
        }
    }

    fn subtree(&mut self, path: &P, scan: &CopyScanResult) {
        if !scan.top_level_is_directory {
            self.file(path, scan.total_bytes);
            return;
        }
        if let Some(id) = self.dir(path) {
            let files = u32::try_from(scan.file_count).unwrap_or(u32::MAX);
            self.builder.set_opaque_totals(id, files, scan.total_bytes);
        }
    }

    /// The folder `path` sits in, creating any folder between it and the
    /// nearest known one: a backend may report an entry before its folder.
    /// `None` for a path under no source.
    fn parent_of(&mut self, path: &P) -> Option<BuilderId> {
        let parent = path.up()?;
        if let Some(&id) = self.folders.get(parent) {
            return self.as_folder(id);
        }
        let mut missing = vec![parent];
        let mut at = parent.up();
        let known = loop {
            let ancestor = at?;
            if let Some(&id) = self.folders.get(ancestor) {
                break self.as_folder(id)?;
            }
            missing.push(ancestor);
            at = ancestor.up();
        };
        let mut parent_id = known;
        for folder in missing.into_iter().rev() {
            parent_id = self.builder.child(parent_id, &folder.name_text(), NodeKind::Folder, 0);
            self.folders.insert(folder.to_key(), parent_id);
        }
        Some(parent_id)
    }

    /// Lays the arena out and hands it each source's row. Returns the final id
    /// of every builder id, as [`TreeBuilder::finish`] does.
    fn finish(self, order: &TreeOrder) -> (TreeModel, Vec<NodeId>) {
        let (mut model, final_ids) = self.builder.finish(order);
        model.set_sources(P::index(
            self.sources
                .into_iter()
                .map(|(path, id)| (path, final_ids[id.0 as usize]))
                .collect(),
        ));
        (model, final_ids)
    }

    /// A known path made a folder: something turned up inside it.
    fn as_folder(&mut self, id: BuilderId) -> Option<BuilderId> {
        match self.builder.kind(id) {
            NodeKind::File => self.builder.set(id, NodeKind::Folder, 0),
            NodeKind::Folder => {}
            // Its children were never walked, and the totals it carries already
            // count them. Nothing may land beside that count.
            NodeKind::Opaque => return None,
        }
        Some(id)
    }
}

/// A source's top-level row label: its path relative to the selection's root,
/// as a person reads it (a twin's pick taken out, `cmdr_fs::twin_path::shown`).
fn source_label<'a, P: TreePath + ?Sized>(root: Option<&P>, source: &'a P) -> Cow<'a, str> {
    let label = root
        .and_then(|root| source.label_under(root))
        .unwrap_or_else(|| source.whole_text());
    match label {
        Cow::Borrowed(text) => cmdr_fs::twin_path::shown(text),
        Cow::Owned(text) => Cow::Owned(cmdr_fs::twin_path::shown(&text).into_owned()),
    }
}

/// Puts a selection's sources in tree order, the order its top-level rows list
/// in: ranked by the same labels, folders first. `is_folder` says what the scan
/// found each one to be; a source it knows nothing about ranks as the file row
/// it shows as. Sources with one label keep their given order, and all of them
/// do if ranking them panics.
///
/// `path_of` reads a source as the tree's rows key it, in the engine's space.
pub(crate) fn sort_sources<S: Clone, P: TreePath + ?Sized>(
    sources: &mut [S],
    path_of: impl Fn(&S) -> &P,
    is_folder: impl Fn(&S) -> bool,
    order: &TreeOrder,
) {
    let ranked = built(order, "ranking the selection", || {
        let paths: Vec<P::Key> = sources.iter().map(|source| path_of(source).to_key()).collect();
        let root = common_ancestor::<P>(&paths);
        let mut ranked: Vec<(bool, String, S)> = sources
            .iter()
            .zip(&paths)
            .map(|(source, path)| {
                (
                    is_folder(source),
                    source_label::<P>(root.as_ref().map(Borrow::borrow), path.borrow()).into_owned(),
                    source.clone(),
                )
            })
            .collect();
        order.sort(&mut ranked, |(is_folder, label, _)| (*is_folder, label.as_str().into()));
        ranked
    });
    let Some(ranked) = ranked else { return };
    for (slot, (_, _, source)) in sources.iter_mut().zip(ranked) {
        *slot = source;
    }
}

/// The deepest folder every source sits in, `None` when they share none. A
/// twin's row path sits in the folder past its pick
/// (`cmdr_fs::twin_path::folder_of`).
fn common_ancestor<P: TreePath + ?Sized>(sources: &[P::Key]) -> Option<P::Key> {
    let mut parents = sources.iter().map(|source| {
        let source: &P = source.borrow();
        source.twin_folder().unwrap_or(source)
    });
    let mut common: &P = parents.next()?;
    for parent in parents {
        while !parent.is_under(common) {
            common = common.up()?;
        }
    }
    Some(common.to_key())
}

/// A volume scan's recorder: hang it on the scan's `ScanBoundary`
/// (`recording_to`), then [`finish`](Self::finish) it once the scan is done.
/// Its paths are the caller's app paths (`ScanRecorder`'s contract).
///
/// An entry the recorder can't place under one of the sources is dropped with
/// a debug line: that's a backend reporting a path form the caller doesn't
/// use, and a tree with a hole beats a tree that lies.
///
/// ❗ The scan calls in from its own walk, so an entry that panics is caught
/// here ([`built`]): the recorder goes quiet, the scan walks on, and
/// [`finish`](Self::finish) builds no tree.
pub(crate) struct TreeRecorder {
    tree: Mutex<PathTree<AppPath>>,
    /// The order the finished tree ranks in, and where a tree bug is reported.
    order: TreeOrder,
    /// An entry panicked: record nothing more, build nothing.
    broken: AtomicBool,
}

impl TreeRecorder {
    pub(crate) fn new(sources: &[AppPathBuf], order: TreeOrder) -> Self {
        let tree = built(&order, "placing the selection", || PathTree::new(sources));
        Self {
            order,
            broken: AtomicBool::new(tree.is_none()),
            // An empty tree places nothing, so it can't panic.
            tree: Mutex::new(tree.unwrap_or_else(|| PathTree::new(&[]))),
        }
    }

    /// Takes the row of each of `sources` out again: files the person's filter leaves out of the
    /// copy, which the scan only knew for files once it had recorded them.
    pub(crate) fn leaving_out(&self, sources: &[AppPathBuf]) -> &Self {
        self.record(|tree| sources.iter().for_each(|source| tree.leave_out(source)));
        self
    }

    /// The tree of everything recorded so far, or `None` after a tree bug.
    /// Takes it: the recorder is empty afterwards, so call it once the scan
    /// has returned.
    pub(crate) fn finish(&self) -> Option<TreeModel> {
        if self.broken.load(Ordering::Relaxed) {
            return None;
        }
        let tree = std::mem::replace(&mut *self.tree.lock_ignore_poison(), PathTree::new(&[]));
        built(&self.order, "finishing a scan's tree", || tree.finish(&self.order).0)
    }

    /// Records one entry, unless an earlier one broke the recorder.
    fn record(&self, entry: impl FnOnce(&mut PathTree<AppPath>)) {
        if self.broken.load(Ordering::Relaxed) {
            return;
        }
        if built(&self.order, "recording a scanned entry", || {
            entry(&mut self.tree.lock_ignore_poison())
        })
        .is_none()
        {
            self.broken.store(true, Ordering::Relaxed);
        }
    }
}

impl ScanRecorder for TreeRecorder {
    fn file(&self, path: &AppPath, size: u64) {
        self.record(|tree| {
            if tree.file(path, size).is_none() {
                log_unplaced(path);
            }
        });
    }

    fn file_of_unknown_size(&self, path: &AppPath) {
        self.file(path, super::model::UNKNOWN_FILE_SIZE);
    }

    fn dir(&self, path: &AppPath) {
        self.record(|tree| {
            if tree.dir(path).is_none() {
                log_unplaced(path);
            }
        });
    }

    fn subtree(&self, path: &AppPath, scan: &CopyScanResult) {
        self.record(|tree| tree.subtree(path, scan));
    }
}

fn log_unplaced(path: &AppPath) {
    log::debug!(
        target: "cmdr_operations",
        "transfer tree: dropped a scanned entry under no selected source: {}",
        LogPrivate::path(path)
    );
}

/// A tree of the sources alone, each a file or an opaque folder with its
/// scanned totals: what a cached preview's per-source results say when the
/// preview built no tree of its own.
pub(crate) fn from_per_path(
    sources: &[AppPathBuf],
    per_path: &[(AppPathBuf, CopyScanResult)],
    order: &TreeOrder,
) -> Option<TreeModel> {
    let recorder = TreeRecorder::new(sources, order.clone());
    for (path, scan) in per_path {
        recorder.subtree(path, scan);
    }
    recorder.finish()
}

/// A rename move's tree: one row per selected item, and nothing below a
/// folder. A rename takes a whole item in one call and walks nothing, so the
/// item IS the unit of work, the same unit its progress counts; a folder row
/// is done the moment its rename lands (`TreeModel::complete_subtree`). In the
/// engine's own space: the local engine's native paths, the volume engine's
/// app paths.
pub(crate) fn from_sources<P: TreePath + ?Sized>(
    sources: &[P::Key],
    is_folder: impl Fn(&P) -> bool,
    order: &TreeOrder,
) -> Option<TreeModel> {
    built(order, "a rename move's items", || {
        let mut tree = PathTree::<P>::new(sources);
        for source in sources.iter().filter(|source| is_folder((*source).borrow())) {
            tree.dir(source.borrow());
        }
        tree.finish(order).0
    })
}

/// The local walk's tree: `dirs` (every folder it entered, the sources among
/// them) and `files` (every file, link, and special entry it counted), native
/// paths all. Returns each file's node, in `files` order, for
/// `FileInfo::tree_node`: `None` for one under no source, which the walk never
/// produces.
pub(crate) fn from_local_scan<'a>(
    sources: &[PathBuf],
    dirs: &[PathBuf],
    files: impl IntoIterator<Item = (&'a Path, u64)>,
    order: &TreeOrder,
) -> Option<(TreeModel, Vec<Option<NodeId>>)> {
    built(order, "a local walk", || {
        let mut tree = PathTree::<Path>::new(sources);
        for dir in dirs {
            tree.dir(dir);
        }
        let file_ids: Vec<Option<BuilderId>> = files.into_iter().map(|(path, size)| tree.file(path, size)).collect();
        let (model, final_ids) = tree.finish(order);
        let nodes = file_ids
            .into_iter()
            .map(|id| id.map(|id| final_ids[id.0 as usize]))
            .collect();
        (model, nodes)
    })
}

/// A compress plan's tree, from its entries' root-relative names (`top/a.txt`,
/// and `top/sub/` for a folder). Returns each entry's node, in order.
pub(crate) fn from_archive_plan<'a>(
    entries: impl IntoIterator<Item = (&'a str, bool, u64)>,
    order: &TreeOrder,
) -> Option<(TreeModel, Vec<NodeId>)> {
    built(order, "a compress plan", || {
        let mut builder = TreeBuilder::new();
        let mut folders: HashMap<&'a str, BuilderId> = HashMap::new();
        let mut entry_ids = Vec::new();
        for (name, is_directory, size) in entries {
            let trimmed = name.trim_end_matches('/');
            let (parent, leaf) = match trimmed.rsplit_once('/') {
                Some((parent, leaf)) => (folder_for(&mut builder, &mut folders, parent), leaf),
                None => (BuilderId::ROOT, trimmed),
            };
            let id = if is_directory {
                *folders
                    .entry(trimmed)
                    .or_insert_with(|| builder.child(parent, leaf, NodeKind::Folder, 0))
            } else {
                builder.child(parent, leaf, NodeKind::File, size)
            };
            entry_ids.push(id);
        }
        let (model, final_ids) = builder.finish(order);
        let nodes = entry_ids.into_iter().map(|id| final_ids[id.0 as usize]).collect();
        (model, nodes)
    })
}

/// The folder at `path` in a compress plan, created with its ancestors when the
/// plan hasn't listed it yet.
fn folder_for<'a>(builder: &mut TreeBuilder, folders: &mut HashMap<&'a str, BuilderId>, path: &'a str) -> BuilderId {
    if let Some(&id) = folders.get(path) {
        return id;
    }
    let (parent, leaf) = match path.rsplit_once('/') {
        Some((parent, leaf)) => (folder_for(builder, folders, parent), leaf),
        None => (BuilderId::ROOT, path),
    };
    let id = builder.child(parent, leaf, NodeKind::Folder, 0);
    folders.insert(path, id);
    id
}

#[cfg(test)]
#[path = "build_tests.rs"]
mod tests;
